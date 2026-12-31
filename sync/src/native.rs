//! Desktop driver: one thread owning a [`Store`] handle and a
//! `Net<Msg>`, running the [`Machine`]. The app talks to it through [`Node`].
//!
//! The thread drains transport events promptly (the transport holds back a
//! peer whose application falls behind), carries out actions at once (file
//! reads and writes are synchronous here), ticks every 20 ms, and never blocks
//! on the network: a blob chunk the transport does not take goes back to the
//! machine (`BlobRefused`) before any other input, as do the later chunks
//! for that peer in the same batch, so their order is kept.

use crate::*;
use gleanash_net::{random_peer_id, Config as NetConfig, Event as NetEvent, Net, NetError, Path as NetPath, RelayInfo, RoomSecrets, Timeouts};
use gleanash_store::{Event as StoreEvent, Incoming, PartPub, Store};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A poisoned lock (a panic elsewhere while it was held) is used anyway: the
/// data behind these locks is replaced whole, never left half-written.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A blob given to the [`Verifier`]: read it streaming (sealed files are
/// segmented, docs/FILE_FORMAT.md), never whole.
pub enum BlobSrc<'a> {
    /// No bytes: "could you check this item at all?" (asked before a held
    /// file is read; `Unknown` then means it is not read).
    Probe,
    /// A preview's bytes (small).
    Mem(&'a [u8]),
    /// An original on disk (fsynced), read at positions, and its length.
    File(&'a std::fs::File, u64),
}

/// Checks a blob with the item's file key (the desktop session): `Good` if
/// it opens, with the identity (`gleanash_core::file_key_id`) of the key
/// it opened with; `Bad` if not; `Unknown` if the item cannot be opened here.
pub type Verifier = Arc<dyn for<'a> Fn(&str, BlobKind, BlobSrc<'a>) -> (Verdict, String) + Send + Sync>;

/// Checks the segments of a download as they arrive (docs/FILE_FORMAT.md
/// §5): fed the sealed bytes in order from offset 0, says how long a prefix
/// is authentic (`Some`), that there is no segment rule for this file
/// (`None`: legacy format), or `Err` at the first segment that does not open.
pub trait SegFeed: Send {
    fn feed(&mut self, data: &[u8]) -> Result<Option<u64>, ()>;
    /// What was fed is not the end of the file: check a complete segment at its end.
    fn more_follows(&mut self) -> Result<Option<u64>, ()>;
}

/// A [`SegFeed`] for a download of this blob when its key is known here.
pub type SegChecker = Arc<dyn Fn(&str, BlobKind) -> Option<Box<dyn SegFeed>> + Send + Sync>;

/// A finished download not to keep, whatever its key (the host knows the
/// file formats; the driver does not): its verdict is `Bad`.
pub type Refuser = Arc<dyn Fn(&std::fs::File) -> bool + Send + Sync>;

/// A download in progress and its segment check.
struct Part {
    inc: Incoming,
    seg: Option<Box<dyn SegFeed>>,
    /// A segment did not open: the durable prefix stays before it, and the
    /// final verification will say `Bad`.
    bad: bool,
    /// What may be read of this download while it grows (originals only;
    /// [`Store::part_reader`]), published as it advances.
    share: Option<Arc<PartPub>>,
}

/// [`Host`] over the desktop store. Keeps the partial downloads open.
pub struct StoreHost {
    store: Arc<Store>,
    incoming: HashMap<(String, bool), Part>,
    /// Does this item have such a blob at all (from its decrypted record)?
    /// Leaves address-only items and items without preview out of back-fill.
    pub has_kind: Option<Arc<dyn Fn(&str, BlobKind) -> bool + Send + Sync>>,
    /// [`Host::readable`]: is the item's record readable here? None: all alike.
    pub readable: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
    /// May this blob cross the relay tunnel (from its decrypted record)?
    /// None: the holder's sealed-length check is the only rule here.
    pub relay_rule: Option<Arc<dyn Fn(&str, BlobKind) -> bool + Send + Sync>>,
    /// [`Host::archive_whos`]: the archives of the device records (None: not told).
    pub archive_whos: Option<Arc<dyn Fn() -> BTreeSet<String> + Send + Sync>>,
    /// Segment checks of downloads (None: bytes count as they are written).
    pub seg_check: Option<SegChecker>,
    /// Finished downloads to drop unopened (None: none).
    pub refuse: Option<Refuser>,
}

fn herr(e: gleanash_store::Error) -> HostError {
    match e {
        gleanash_store::Error::Core(c) => HostError::Core(c),
        e => HostError::Other(e.to_string()),
    }
}

fn ko(kind: BlobKind) -> bool {
    kind == BlobKind::Original
}

/// Feed the first `n` bytes of a part to `s` (and, when `n > 0`, that more
/// follows): the last verified prefix, and whether everything opened.
fn feed_part(inc: &Incoming, s: &mut dyn SegFeed, n: u64) -> std::io::Result<(Option<u64>, bool)> {
    let mut good = Some(0);
    let mut buf = vec![0u8; (64usize << 10).min(n as usize)];
    let mut at = 0;
    while at < n {
        let k = (n - at).min(buf.len() as u64) as usize;
        inc.read_at(&mut buf[..k], at)?;
        match s.feed(&buf[..k]) {
            Ok(v) => good = v,
            Err(()) => return Ok((good, false)),
        }
        at += k as u64;
    }
    if n > 0 {
        match s.more_follows() {
            Ok(v) => good = v,
            Err(()) => return Ok((good, false)),
        }
    }
    Ok((good, true))
}

/// A download (re)starts with its key known: check the part kept so far (it
/// may predate the check, or have been damaged at rest) and cut it back to
/// its verified prefix; the returned check continues from its end.
fn resume_check(inc: &mut Incoming, mut s: Box<dyn SegFeed>, fresh: &dyn Fn() -> Option<Box<dyn SegFeed>>) -> std::io::Result<Box<dyn SegFeed>> {
    let n = inc.offset();
    let (good, ok) = feed_part(inc, &mut *s, n)?;
    let Some(good) = good else {
        // Legacy format: no segment rule, every byte counts (as before).
        inc.set_verified(None);
        return Ok(s);
    };
    if ok && good == n {
        inc.set_verified(Some(good));
        return Ok(s);
    }
    eprintln!("sync: a partial download verifies to {good} of {n} bytes; resuming from there");
    inc.truncate(good)?;
    let gone = || std::io::Error::other("the file key is gone");
    let mut s = fresh().ok_or_else(gone)?;
    let (again, ok) = feed_part(inc, &mut *s, good)?;
    if !ok || again != Some(good) {
        inc.truncate(0)?;
        s = fresh().ok_or_else(gone)?;
    }
    inc.set_verified(Some(inc.offset()));
    Ok(s)
}

impl StoreHost {
    pub fn new(store: Arc<Store>) -> StoreHost {
        StoreHost { store, incoming: HashMap::new(), has_kind: None, readable: None, relay_rule: None, archive_whos: None, seg_check: None, refuse: None }
    }
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }
    fn open(&mut self, id: &str, kind: BlobKind) -> std::io::Result<&mut Part> {
        let k = (id.to_string(), ko(kind));
        if !self.incoming.contains_key(&k) {
            let mut inc = self.store.incoming(id, kind)?;
            let seg = match &self.seg_check {
                Some(f) => match f(id, kind) {
                    Some(s) => Some(resume_check(&mut inc, s, &|| f(id, kind))?),
                    None => None,
                },
                None => None,
            };
            // An original in progress can be read as it arrives: publish what is
            // readable (what the segment checks vouched for; nothing without them).
            let share = (kind == BlobKind::Original).then(|| {
                let p = self.store.publish_part(id);
                p.set_readable(Self::readable(&inc, seg.is_some()));
                p
            });
            self.incoming.insert(k.clone(), Part { inc, seg, bad: false, share });
        }
        Ok(self.incoming.get_mut(&k).unwrap())
    }
    /// How much of a part may be read by others: the verified prefix of what
    /// is on disk. Without a segment check (key unknown, legacy file): nothing.
    fn readable(inc: &Incoming, checked: bool) -> u64 {
        match inc.verified() {
            Some(v) if checked => v.min(inc.offset()),
            _ => 0,
        }
    }
    /// Append at `offset` (must be the current length); `total` is the sealed
    /// length the finished file will have. With a segment check, only whole
    /// segments that opened become durable progress, and only they are
    /// published as readable.
    pub fn write(&mut self, id: &str, kind: BlobKind, offset: u64, total: u64, data: &[u8]) -> Result<(), String> {
        let p = self.open(id, kind).map_err(|e| e.to_string())?;
        if p.inc.offset() != offset {
            return Err(format!("partial file has {} bytes, chunk is at {offset}", p.inc.offset()));
        }
        if let (Some(s), false) = (p.seg.as_mut(), p.bad) {
            match s.feed(data) {
                Ok(v) => p.inc.set_verified(v),
                Err(()) => p.bad = true,
            }
        }
        p.inc.write(data).map_err(|e| e.to_string())?;
        if let Some(share) = &p.share {
            // After the write: what is published is on disk.
            share.set_total(total);
            share.set_readable(Self::readable(&p.inc, p.seg.is_some()));
        }
        Ok(())
    }
    /// All bytes are in: make them durable, check them (`verify`; without a
    /// verifier the verdict is `Unknown`), and put the file in place unless
    /// the check failed (then it is dropped).
    pub fn finish(&mut self, id: &str, kind: BlobKind, total: u64, verify: Option<&Verifier>) -> Result<(Verdict, String), String> {
        let k = (id.to_string(), ko(kind));
        let inc = match self.incoming.remove(&k) {
            Some(p) => p.inc,
            None => self.store.incoming(id, kind).map_err(|e| e.to_string())?,
        };
        if inc.offset() != total {
            let n = inc.offset();
            inc.abort();
            self.retire(id, kind);
            return Err(format!("{n} of {total} bytes"));
        }
        let mut verdict = (Verdict::Unknown, String::new());
        let res = inc.finish_if(|f, n| {
            if self.refuse.as_ref().is_some_and(|r| r(f)) {
                verdict = (Verdict::Bad, String::new());
            } else if let Some(v) = verify {
                // The whole file as it is on disk, streaming (the authority;
                // the segment checks on arrival only bound the resume point).
                verdict = v(id, kind, BlobSrc::File(f, n));
            }
            verdict.0 != Verdict::Bad
        })
        .map_err(|e| e.to_string());
        // Readers of the part move on (to the placed file, or an error): the
        // generation changes after the file is in place, not before.
        self.retire(id, kind);
        res?;
        Ok(verdict)
    }
    /// A download ended: readers of its part get a new generation.
    fn retire(&self, id: &str, kind: BlobKind) {
        if kind == BlobKind::Original {
            self.store.retire_part(id);
        }
    }
    /// Put the downloads down (the driver stops): they are no longer published.
    pub fn release(&mut self) {
        let ids: Vec<String> = self.incoming.iter().filter(|(k, _)| k.1).map(|(k, _)| k.0.clone()).collect();
        self.incoming.clear();
        for id in ids {
            self.store.retire_part(&id);
        }
    }
    pub fn abort(&mut self, id: &str, kind: BlobKind) {
        let k = (id.to_string(), ko(kind));
        self.retire(id, kind);
        match self.incoming.remove(&k) {
            Some(p) => p.inc.abort(),
            None => {
                if let Ok(i) = self.store.incoming(id, kind) {
                    i.abort();
                }
            }
        }
    }
}

impl Host for StoreHost {
    fn hello(&self) -> HelloInfo {
        self.store.with(|r| HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() })
    }
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError> {
        self.store.delta_for(peer).map_err(herr)
    }
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
        self.store.apply_delta(d).map_err(herr)
    }
    fn apply_delta_owned(&mut self, d: Delta) -> Result<Applied, HostError> {
        self.store.apply_delta_owned(d).map_err(herr)
    }
    fn listing(&self) -> Result<Listing, HostError> {
        self.store.listing().map_err(herr)
    }
    fn full_wants(&self, l: &Listing) -> Vec<Dot> {
        self.store.full_wants(l)
    }
    fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, HostError> {
        self.store.fetch(dots).map_err(herr)
    }
    fn apply_full(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        self.store.apply_full(l, fetched).map_err(herr)
    }
    fn lost_wants(&self, l: &Listing) -> Vec<Dot> {
        self.store.lost_wants(l)
    }
    fn vector(&self) -> VClock {
        self.store.with(|r| r.vector().clone())
    }
    fn restore_lost(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        self.store.restore_lost(l, fetched).map_err(herr)
    }
    fn space_ok(&self) -> bool {
        self.store.space_ok()
    }
    fn wall_ms(&self) -> Option<u64> {
        Some(self.store.clock_ms())
    }
    fn screen_sender(&self, from: &str, vs: &VClock, recs: &[Record], l: Option<&Listing>) -> Result<(), HostError> {
        self.store.with(|r| r.screen_sender(from, vs, recs, l)).map_err(HostError::from)
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        self.store.rotate().map_err(herr)
    }
    fn items(&self, f: &mut dyn FnMut(&Record)) {
        // Under the store lock; `f` may only ask for blobs (other locks).
        self.store.with(|r| {
            for x in r.records().filter(|x| x.kind == gleanash_store::ITEM && x.is_live()) {
                f(x);
            }
        });
    }
    fn has_blob(&self, id: &str, kind: BlobKind) -> bool {
        self.store.has_blob(id, kind)
    }
    fn held_originals(&self) -> Vec<String> {
        self.store.original_ids()
    }
    fn blob_len(&self, id: &str, kind: BlobKind) -> Option<u64> {
        self.store.blob_len(id, kind)
    }
    fn blob_partial(&self, id: &str, kind: BlobKind) -> u64 {
        if let Some(p) = self.incoming.get(&(id.to_string(), ko(kind))) {
            return p.inc.offset();
        }
        match self.store.incoming(id, kind) {
            Ok(i) => {
                let n = i.offset();
                if n == 0 {
                    i.abort(); // do not leave empty part files behind
                }
                n
            }
            Err(_) => 0,
        }
    }
    fn missing_blobs(&self, kind: BlobKind) -> Vec<String> {
        let mut v = self.store.missing_blobs(kind);
        if let Some(f) = &self.has_kind {
            v.retain(|id| f(id, kind));
        }
        v
    }
    fn readable(&self, id: &str) -> bool {
        self.readable.as_ref().is_none_or(|f| f(id))
    }
    fn relay_rule(&self, id: &str, kind: BlobKind) -> RelayRule {
        match &self.relay_rule {
            Some(f) if !f(id, kind) => RelayRule::DirectOnly,
            _ => RelayRule::Allowed,
        }
    }
    fn archive_whos(&self) -> Option<BTreeSet<String>> {
        self.archive_whos.as_ref().map(|f| f())
    }
}

/// Everything the driver needs.
pub struct NodeConfig {
    /// Relay origin (`wss://…`, `ws://127.0.0.1:port` in tests).
    pub relay: String,
    pub secrets: RoomSecrets,
    /// "desktop", or the platform of a mobile app ("ios").
    pub kind: String,
    /// Stable per library folder per machine (docs/PROTOCOL.md §1.4).
    pub instance: Option<String>,
    pub stun: Option<String>,
    /// Try direct paths.
    pub direct: bool,
    pub timeouts: Option<Timeouts>,
    pub window: Option<usize>,
    pub sync: Config,
    /// Where [`SyncState`] is kept (app data, next to the device marker).
    pub state_path: Option<PathBuf>,
    /// Fetch a web address as item `id` (write blobs, commit the record);
    /// runs on its own thread. None: this device does not fetch.
    pub fetcher: Option<Arc<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>>,
    /// Called on the sync thread for every [`Note`]; keep it short.
    pub notify: Option<Arc<dyn Fn(&Note) + Send + Sync>>,
    pub has_kind: Option<Arc<dyn Fn(&str, BlobKind) -> bool + Send + Sync>>,
    /// [`Host::readable`] (None: every item alike).
    pub readable: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
    /// May this blob cross the relay tunnel (from its decrypted record)?
    /// None: only the sealed-length rule applies.
    pub relay_rule: Option<Arc<dyn Fn(&str, BlobKind) -> bool + Send + Sync>>,
    /// The devices that are archives in the device records, as acknowledgements
    /// name them (`m:<member>` or `d:<device>`): hearsay about other devices
    /// counts only for these ([`Host::archive_whos`]). None: not told.
    pub archive_whos: Option<Arc<dyn Fn() -> BTreeSet<String> + Send + Sync>>,
    /// Checks received and held blobs with the item's file key. None: this
    /// device cannot check (verdict `Unknown`: it never acknowledges a copy
    /// as verified, so no device drops its own on its word).
    pub verify: Option<Verifier>,
    /// Checks the segments of downloads as they arrive, when the item's key
    /// is known (docs/FILE_FORMAT.md §5). None: bytes count as written.
    pub seg_check: Option<SegChecker>,
    /// Finished downloads not to keep ([`Refuser`]).
    pub refuse: Option<Refuser>,
    /// Older key epochs' rooms to linger in (§13.5: the last 3, for 180
    /// days): one more relay connection each, documents only.
    pub linger: Vec<(EpochId, RoomSecrets)>,
    /// Replicas frozen in epochs this device left (§13.4), by epoch id: the
    /// lingering room of such an epoch hands its base out (send only).
    pub frozen: BTreeMap<String, Replica>,
    /// Old relays of the library to stay on besides `relay` (docs/PROTOCOL.md §13):
    /// the same room, one session per peer. Not for the
    /// lingering rooms above, which stay on `relay` only. Changed while running
    /// with [`Node::set_linger_relays`].
    pub relay_linger: Vec<String>,
    /// [`Input::Identity`] and [`Input::Docs`] at start (also given to the
    /// lingering rooms).
    pub identity: Option<(MemberId, Chain, EpochId)>,
    pub docs: Option<(Vec<Rekey>, Vec<Admit>, Vec<SigCheck>)>,
    /// [`Input::Answers`] at start.
    pub answers: Answers,
    /// Following: [`Input::BaseCut`] at start.
    pub base_cut: Option<VClock>,
    /// Following: [`Input::PendingEdits`] at start (own-edit log entries
    /// not replayed yet).
    pub pending_edits: u64,
}

impl NodeConfig {
    pub fn new(relay: &str, secrets: RoomSecrets) -> NodeConfig {
        NodeConfig {
            relay: relay.into(),
            secrets,
            kind: "desktop".into(),
            instance: None,
            stun: Some("stun.cloudflare.com:3478".into()),
            direct: true,
            timeouts: None,
            window: None,
            sync: Config { role: Role::Archive, can_fetch: false, ..Config::default() },
            state_path: None,
            fetcher: None,
            notify: None,
            has_kind: None,
            readable: None,
            relay_rule: None,
            archive_whos: None,
            verify: None,
            seg_check: None,
            refuse: None,
            linger: vec![],
            frozen: BTreeMap::new(),
            relay_linger: vec![],
            identity: None,
            docs: None,
            answers: Default::default(),
            base_cut: None,
            pending_edits: 0,
        }
    }
}

/// Counters for tests and the "about" screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub msgs_out: u64,
    pub msgs_in: u64,
    pub blob_bytes_out: u64,
    pub blob_bytes_in: u64,
    /// Of `blob_bytes_in`: sealed bytes that came for ranges asked ahead into memory
    /// ([`Node::want_range`]), which the main download brings again.
    pub range_bytes_in: u64,
    /// Original bytes this device sent while its path to the peer was the tunnel.
    pub tunnel_original_bytes_out: u64,
    pub refused: u64,
    pub reconnects: u64,
    /// Message bytes (JSON) sent and received through the transport.
    pub msg_bytes_out: u64,
    pub msg_bytes_in: u64,
}

enum Cmd {
    Input(Input),
    /// To the main engine and every lingering one.
    All(Input),
    SetDirect(bool),
    LingerRelays(Vec<String>),
    Query(Box<dyn FnOnce(&Machine, &StoreHost) + Send>),
    Stop,
}

/// The running sync engine of one library.
pub struct Node {
    tx: Sender<Cmd>,
    status: Arc<Mutex<(Status, Counters)>>,
    lingers: Arc<Mutex<Vec<(EpochId, usize)>>>,
    relays: Arc<Mutex<Vec<RelayInfo>>>,
    thread: Option<JoinHandle<()>>,
    next_req: std::sync::atomic::AtomicU64,
}

impl Node {
    /// Start the sync thread (connecting happens in the background).
    pub fn start(store: Arc<Store>, cfg: NodeConfig) -> Result<Node, String> {
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new((Status::default(), Counters::default())));
        let lingers = Arc::new(Mutex::new(vec![]));
        let relays = Arc::new(Mutex::new(vec![]));
        let (st, ls, rl) = (status.clone(), lingers.clone(), relays.clone());
        let thread = std::thread::Builder::new().name("gleanash-sync".into()).spawn(move || Driver::new(store, cfg, st, ls, rl).run(rx)).map_err(|e| e.to_string())?;
        Ok(Node { tx, status, lingers, relays, thread: Some(thread), next_req: std::sync::atomic::AtomicU64::new(1) })
    }

    /// Per peer: device, role, path, sync state, transfers; local-only ids;
    /// last error. Refreshed every 200 ms and on changes.
    pub fn status(&self) -> Status {
        lock(&self.status).0.clone()
    }
    pub fn counters(&self) -> Counters {
        lock(&self.status).1.clone()
    }
    /// More can be opened than before (a folder password was entered,
    /// records arrived): check again what could not be checked.
    pub fn recheck(&self) {
        let _ = self.tx.send(Cmd::Input(Input::Recheck));
    }
    /// The user opened an original: fetch it before any back-fill.
    pub fn want_original(&self, id: &str) {
        let _ = self.tx.send(Cmd::Input(Input::WantOriginal { id: id.into() }));
    }
    /// The viewer shows the original of `id` (a video) now, or nothing that
    /// needs one (`None`: it was closed, or shows something else). The engine
    /// serves that original first and moves the other user requests to the
    /// background. Sending the same
    /// value again does nothing; the order against `want_original` is free.
    pub fn focus_original(&self, id: Option<String>) {
        let _ = self.tx.send(Cmd::Input(Input::FocusOriginal { id }));
    }
    /// A player asks beyond the verified front of the original of `id` that is
    /// arriving: fetch `len` sealed bytes from `offset` (a segment start, at most
    /// `MAX_RANGE_LEN`) into the store's memory ranges ([`PartPub::range_put`]),
    /// apart from the main download. Answered by `range_put` or `range_failed`.
    pub fn want_range(&self, id: &str, offset: u64, len: u64) {
        let _ = self.tx.send(Cmd::Input(Input::WantRange { id: id.into(), kind: BlobKind::Original, offset, len }));
    }
    pub fn want_previews(&self, ids: Vec<String>) {
        let _ = self.tx.send(Cmd::Input(Input::WantPreviews { ids }));
    }
    /// Ask a connected desktop to fetch `url` as item `id`; the answer is a
    /// [`Note::FetchDone`] with the returned request number.
    pub fn fetch_url(&self, url: &str, id: &str) -> u64 {
        let req = self.next_req.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = self.tx.send(Cmd::Input(Input::FetchUrl { req, url: url.into(), id: id.into() }));
        req
    }
    pub fn set_role(&self, role: Role) {
        let _ = self.tx.send(Cmd::Input(Input::SetRole { role }));
    }
    /// Every membership document held, with the signatures that verified (§13).
    pub fn set_docs(&self, rekeys: Vec<Rekey>, admits: Vec<Admit>, ok: Vec<SigCheck>) {
        let _ = self.tx.send(Cmd::All(Input::Docs { rekeys, admits, ok }));
    }
    /// The user's answers at contested epochs (§13.6).
    pub fn set_answers(&self, answers: Answers) {
        let _ = self.tx.send(Cmd::All(Input::Answers { answers }));
    }
    pub fn set_identity(&self, member: MemberId, chain: Chain, epoch: EpochId) {
        let _ = self.tx.send(Cmd::All(Input::Identity { member, chain, epoch }));
    }
    pub fn set_base_cut(&self, cut: Option<VClock>) {
        let _ = self.tx.send(Cmd::Input(Input::BaseCut { cut }));
    }
    /// Own-edit log entries not replayed yet after a follow (0: none), G6.
    pub fn set_pending_edits(&self, n: u64) {
        let _ = self.tx.send(Cmd::Input(Input::PendingEdits { n }));
    }
    /// Status of the lingering rooms: (room, peers there).
    pub fn linger_status(&self) -> Vec<(EpochId, usize)> {
        lock(&self.lingers).clone()
    }
    /// The old relays to stay on besides the main one, from now on (the others
    /// are left): the library's `relay_old` while it lasts.
    pub fn set_linger_relays(&self, urls: Vec<String>) {
        let _ = self.tx.send(Cmd::LingerRelays(urls));
    }
    /// The relay connections of the main room, the main one first (refreshed
    /// every 200 ms and on changes).
    pub fn relay_info(&self) -> Vec<RelayInfo> {
        lock(&self.relays).clone()
    }
    /// Allow or forbid direct paths (tests: force the tunnel).
    pub fn set_direct(&self, on: bool) {
        let _ = self.tx.send(Cmd::SetDirect(on));
    }
    /// A `cache` device may drop this original (an archive acknowledged it,
    /// and was seen alive recently or a second one did: `Machine::may_evict`).
    pub fn may_evict(&self, id: &str, fk: &str) -> bool {
        let fk = fk.to_string();
        let id = id.to_string();
        self.query(move |m, h| m.may_evict_at(&id, &fk, h.store().clock_ms())).unwrap_or(false)
    }
    /// Run `f` on the sync thread with the machine (and the store host).
    pub fn query<R: Send + 'static>(&self, f: impl FnOnce(&Machine, &StoreHost) -> R + Send + 'static) -> Option<R> {
        self.ask(f).recv_timeout(Duration::from_secs(10)).ok()
    }
    /// [`Node::query`] without the wait, for a caller that holds a lock around the node: the answer comes on the channel (none
    /// when the engine stops first).
    pub fn ask<R: Send + 'static>(&self, f: impl FnOnce(&Machine, &StoreHost) -> R + Send + 'static) -> Receiver<R> {
        let (rtx, rrx) = channel();
        let _ = self.tx.send(Cmd::Query(Box::new(move |m, h| {
            let _ = rtx.send(f(m, h));
        })));
        rrx
    }
    /// Stop: say bye to peers, close the transport, join the thread.
    pub fn stop(mut self) {
        self.halt();
    }
    fn halt(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.halt();
    }
}

struct Driver {
    store: Arc<Store>,
    cfg: NodeConfig,
    host: StoreHost,
    m: Machine,
    net: Option<Net<Msg>>,
    shared: Arc<Mutex<(Status, Counters)>>,
    counters: Counters,
    t0: Instant,
    fetch_tx: Sender<(String, u64, Option<String>)>,
    fetch_rx: Receiver<(String, u64, Option<String>)>,
    /// Checks of held blobs run on their own thread (a large original takes
    /// a while to read and decrypt).
    verify_tx: Option<Sender<(String, BlobKind)>>,
    verified_rx: Receiver<(String, BlobKind, (Verdict, String))>,
    paths: HashMap<String, Path>,
    status_dirty: bool,
    /// Message bytes of transports already replaced.
    bytes_base: (u64, u64),
    /// Older epochs' rooms (§13.5).
    lingers: Vec<Linger>,
    linger_status: Arc<Mutex<Vec<(EpochId, usize)>>>,
    relay_status: Arc<Mutex<Vec<RelayInfo>>>,
}

/// One older epoch's room: its own transport and engine: documents only, or
/// handing out the replica frozen there.
struct Linger {
    room: EpochId,
    net: Option<Net<Msg>>,
    m: Machine,
    host: Box<dyn Host>,
    /// The peers of the current connection.
    up: BTreeSet<String>,
    /// Times in a row the relay turned a connection away (4001, 4000).
    refused: u32,
    /// When the current transport was made.
    since: Instant,
    /// Connect again at this time (after a refusal).
    retry_at: Option<Instant>,
}

fn map_path(p: NetPath) -> Path {
    match p {
        NetPath::Tunnel => Path::Tunnel,
        NetPath::Direct => Path::Direct,
    }
}

impl Driver {
    fn new(store: Arc<Store>, mut cfg: NodeConfig, shared: Arc<Mutex<(Status, Counters)>>, linger_status: Arc<Mutex<Vec<(EpochId, usize)>>>, relay_status: Arc<Mutex<Vec<RelayInfo>>>) -> Driver {
        let mut host = StoreHost::new(store.clone());
        host.has_kind = cfg.has_kind.clone();
        host.readable = cfg.readable.clone();
        host.relay_rule = cfg.relay_rule.clone();
        host.archive_whos = cfg.archive_whos.clone();
        host.seg_check = cfg.seg_check.clone();
        host.refuse = cfg.refuse.clone();
        let state = cfg.state_path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
        let mut sc = cfg.sync.clone();
        sc.can_fetch = cfg.fetcher.is_some();
        let m = Machine::new(sc, &host, state.as_deref());
        let (fetch_tx, fetch_rx) = channel();
        let (vtx, verified_rx) = channel();
        let verify_tx = cfg.verify.clone().and_then(|v| {
            let (tx, rx) = channel::<(String, BlobKind)>();
            let st = store.clone();
            std::thread::Builder::new()
                .name("gleanash-verify".into())
                .spawn(move || {
                    for (id, kind) in rx {
                        let unknown = (Verdict::Unknown, String::new());
                        let verdict = match st.blob_len(&id, kind) {
                            _ if v(&id, kind, BlobSrc::Probe).0 == Verdict::Unknown => unknown, // not readable here: do not read the file
                            // Streaming: an original is read at positions, a segment at a time.
                            Some(_) => match st.open_blob(&id, kind) {
                                Ok(gleanash_store::BlobData::File(f)) => match f.metadata() {
                                    Ok(m) => v(&id, kind, BlobSrc::File(&f, m.len())),
                                    Err(_) => unknown,
                                },
                                Ok(gleanash_store::BlobData::Mem(b)) => v(&id, kind, BlobSrc::Mem(&b)),
                                Err(_) => unknown, // gone meanwhile
                            },
                            None => unknown,
                        };
                        if vtx.send((id, kind, verdict)).is_err() {
                            return;
                        }
                    }
                })
                .ok()
                .map(|_| tx)
        });
        let device = store.device();
        let mut frozen = std::mem::take(&mut cfg.frozen);
        let lingers = cfg
            .linger
            .iter()
            .map(|(room, _)| {
                let rep = frozen.remove(&room.id);
                let serve_frozen = rep.is_some();
                let host: Box<dyn Host> = match rep {
                    Some(rep) => Box::new(FrozenHost { rep }),
                    None => Box::new(NullHost { lib: store.lib_id(), device: device.clone() }),
                };
                let m = Machine::new(Config { room: room.clone(), serve_frozen, ..cfg.sync.clone() }, host.as_ref(), None);
                Linger { room: room.clone(), net: None, m, host, up: BTreeSet::new(), refused: 0, since: Instant::now(), retry_at: None }
            })
            .collect();
        Driver { store, cfg, host, m, net: None, shared, counters: Counters::default(), t0: Instant::now(), fetch_tx, fetch_rx, verify_tx, verified_rx, paths: HashMap::new(), status_dirty: true, bytes_base: (0, 0), lingers, linger_status, relay_status }
    }

    fn now(&self) -> u64 {
        self.t0.elapsed().as_millis() as u64
    }

    /// `rooms`: for a lingering older room (stays on the main relay only).
    fn net_config(&self, secrets: RoomSecrets, rooms: bool) -> NetConfig {
        let device = self.store.device();
        let mut nc = NetConfig::new(&self.cfg.relay, secrets, &device, &self.cfg.kind);
        if !rooms {
            nc.relay_linger = self.cfg.relay_linger.clone();
        }
        if let Some(i) = &self.cfg.instance {
            nc.instance = i.clone();
        }
        nc.stun = self.cfg.stun.clone();
        nc.direct = self.cfg.direct;
        if let Some(t) = &self.cfg.timeouts {
            nc.timeouts = t.clone();
        }
        if let Some(w) = self.cfg.window {
            nc.window = w;
        }
        nc
    }

    fn connect(&mut self) {
        let nc = self.net_config(self.cfg.secrets.clone(), false);
        match Net::connect(nc) {
            Ok(n) => self.net = Some(n),
            Err(e) => self.note(&Note::Error { text: format!("transport: {e}") }),
        }
    }

    /// The lingering rooms: a transport each, no direct paths (documents only).
    fn connect_lingers(&mut self) {
        for k in 0..self.lingers.len() {
            self.connect_linger(k);
        }
    }

    fn connect_linger(&mut self, k: usize) {
        let mut nc = self.net_config(self.cfg.linger[k].1.clone(), true);
        nc.direct = false;
        if self.lingers[k].refused > 0 {
            nc.peer_id = Some(random_peer_id());
            nc.instance = random_peer_id();
        }
        self.lingers[k].since = Instant::now();
        match Net::connect(nc) {
            Ok(n) => self.lingers[k].net = Some(n),
            Err(e) => self.note(&Note::Error { text: format!("transport (old room): {e}") }),
        }
    }

    /// The relay refused an old room's connection (4001) or gave its id to
    /// another (4000): that transport stops, or waits minutes before it comes
    /// back (docs/PROTOCOL.md §1.5).
    /// In an old room the id means nothing (no replica, nothing to rotate):
    /// come back under a random id and instance. Otherwise whoever still holds
    /// the old key (a removed device) could keep this device out of the room,
    /// and one that was offline would not get the new key from it.
    fn linger_refused(&mut self, k: usize) {
        if let Some(n) = self.lingers[k].net.take() {
            n.shutdown();
        }
        for peer in std::mem::take(&mut self.lingers[k].up) {
            self.feed_linger(k, Input::PeerDown { peer });
        }
        let t = self.cfg.timeouts.clone().unwrap_or_default();
        let l = &mut self.lingers[k];
        if l.since.elapsed() > Duration::from_secs(10) {
            l.refused = 0;
        }
        let wait = t.reconnect_min.saturating_mul(1 << l.refused.min(16)).min(t.reconnect_max);
        l.refused += 1;
        l.retry_at = Some(Instant::now() + wait);
    }

    /// Feed every engine (the main one and the lingering ones).
    fn feed_all(&mut self, input: Input) {
        for k in 0..self.lingers.len() {
            self.feed_linger(k, input.clone());
        }
        self.feed(input);
    }

    fn feed_linger(&mut self, k: usize, input: Input) {
        let now = self.now();
        let l = &mut self.lingers[k];
        let acts = l.m.handle(l.host.as_mut(), now, input);
        for a in acts {
            match a {
                Action::Send { peer, msg } => {
                    if let Some(n) = &self.lingers[k].net {
                        let _ = n.send(&peer, &msg);
                    }
                }
                Action::Note { note } => self.note(&note),
                _ => {} // no replica, no files here
            }
        }
    }

    fn linger_events(&mut self) {
        for k in 0..self.lingers.len() {
            if self.lingers[k].retry_at.is_some_and(|at| Instant::now() >= at) {
                self.lingers[k].retry_at = None;
                self.connect_linger(k);
            }
            for _ in 0..256 {
                let Some(ev) = self.lingers[k].net.as_ref().and_then(|n| n.try_recv()) else { break };
                let input = match ev {
                    NetEvent::PeerUp { peer, device, kind, path } => {
                        self.lingers[k].up.insert(peer.clone());
                        Input::PeerUp { peer, device, kind, path: map_path(path) }
                    }
                    NetEvent::PeerDown { peer, .. } => {
                        self.lingers[k].up.remove(&peer);
                        Input::PeerDown { peer }
                    }
                    NetEvent::Message { peer, msg } => Input::Message { peer, msg },
                    NetEvent::Duplicate | NetEvent::Replaced => {
                        self.linger_refused(k);
                        break;
                    }
                    _ => continue,
                };
                self.feed_linger(k, input);
            }
        }
    }

    fn count_bytes(&mut self) {
        let (o, i) = self.net.as_ref().map(|n| n.msg_bytes()).unwrap_or((0, 0));
        (self.counters.msg_bytes_out, self.counters.msg_bytes_in) = (self.bytes_base.0 + o, self.bytes_base.1 + i);
    }

    fn note(&mut self, n: &Note) {
        if let Some(f) = &self.cfg.notify {
            f(n);
        }
        self.status_dirty = true;
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        self.connect();
        self.connect_lingers();
        // The answers first: the first decision is made with them.
        self.feed_all(Input::Answers { answers: self.cfg.answers.clone() });
        if let Some((member, chain, epoch)) = self.cfg.identity.clone() {
            self.feed_all(Input::Identity { member, chain, epoch });
        }
        if let Some((rekeys, admits, ok)) = self.cfg.docs.clone() {
            self.feed_all(Input::Docs { rekeys, admits, ok });
        }
        if let Some(cut) = self.cfg.base_cut.clone() {
            self.feed(Input::BaseCut { cut: Some(cut) });
        }
        if self.cfg.pending_edits > 0 {
            self.feed(Input::PendingEdits { n: self.cfg.pending_edits });
        }
        let store_rx = self.store.subscribe();
        let mut last_tick = 0u64;
        let mut last_status = 0u64;
        'outer: loop {
            loop {
                match rx.try_recv() {
                    Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => break 'outer,
                    Ok(Cmd::Input(i)) => self.feed(i),
                    Ok(Cmd::All(i)) => self.feed_all(i),
                    Ok(Cmd::LingerRelays(urls)) => {
                        self.cfg.relay_linger = urls.clone();
                        if let Some(n) = &self.net {
                            n.set_linger_relays(urls);
                        }
                        self.status_dirty = true;
                    }
                    Ok(Cmd::SetDirect(on)) => {
                        self.cfg.direct = on;
                        if let Some(n) = &self.net {
                            n.set_direct(on);
                        }
                    }
                    Ok(Cmd::Query(f)) => f(&self.m, &self.host),
                    Err(TryRecvError::Empty) => break,
                }
            }
            while let Ok(ev) = store_rx.try_recv() {
                match ev {
                    StoreEvent::Committed { .. } => self.feed(Input::Changed),
                    StoreEvent::Durable { .. } => self.feed(Input::Durable),
                    StoreEvent::Rotated { .. } => self.feed(Input::Rotated),
                    StoreEvent::Applied { .. } => {}
                }
            }
            while let Ok((peer, req, error)) = self.fetch_rx.try_recv() {
                self.feed(Input::FetchDone { peer, req, error });
            }
            while let Ok((id, kind, (verdict, fk))) = self.verified_rx.try_recv() {
                self.feed(Input::BlobChecked { id, kind, verdict, fk });
            }
            // Transport events: wait a little, then drain.
            let wait = Duration::from_millis(10);
            let first = self.net.as_ref().and_then(|n| n.recv(wait));
            if self.net.is_none() {
                std::thread::sleep(wait);
            }
            if let Some(ev) = first {
                self.net_event(ev);
                for _ in 0..1024 {
                    let Some(ev) = self.net.as_ref().and_then(|n| n.try_recv()) else { break };
                    self.net_event(ev);
                }
            }
            self.linger_events();
            let now = self.now();
            if now >= last_tick + 20 {
                last_tick = now;
                self.feed(Input::Tick);
                for k in 0..self.lingers.len() {
                    self.feed_linger(k, Input::Tick);
                }
            }
            if self.status_dirty || now >= last_status + 200 {
                last_status = now;
                self.status_dirty = false;
                let st = self.m.status(&self.host);
                if st.caught_up {
                    // The sweep may delete dead records' files from now on.
                    self.store.caught_up();
                }
                self.count_bytes();
                *lock(&self.shared) = (st, self.counters.clone());
                *lock(&self.relay_status) = self.net.as_ref().map(|n| n.relay_info()).unwrap_or_default();
                *lock(&self.linger_status) = self.lingers.iter().map(|l| (l.room.clone(), l.up.len())).collect();
            }
        }
        if let Some(n) = self.net.take() {
            n.shutdown();
        }
        for l in &mut self.lingers {
            if let Some(n) = l.net.take() {
                n.shutdown();
            }
        }
        self.host.release();
        self.verify_tx = None; // ends the check thread
        let st = self.m.status(&self.host);
        *lock(&self.shared) = (st, self.counters.clone());
    }

    fn net_event(&mut self, ev: NetEvent<Msg>) {
        match ev {
            NetEvent::PeerUp { peer, device, kind, path } => {
                self.paths.insert(peer.clone(), map_path(path));
                self.feed(Input::PeerUp { peer, device, kind, path: map_path(path) });
            }
            NetEvent::PeerDown { peer, .. } => {
                self.paths.remove(&peer);
                self.feed(Input::PeerDown { peer });
            }
            NetEvent::Path { peer, path } => {
                self.paths.insert(peer.clone(), map_path(path));
                self.feed(Input::Path { peer, path: map_path(path) });
            }
            NetEvent::Message { peer, msg } => {
                self.counters.msgs_in += 1;
                self.feed(Input::Message { peer, msg });
            }
            NetEvent::Blob { peer, stream, offset, data } => {
                self.counters.blob_bytes_in += data.len() as u64;
                self.feed(Input::Blob { peer, stream, offset, data });
            }
            NetEvent::Duplicate => self.feed(Input::Duplicate),
            NetEvent::Undecodable { peer, error, .. } => self.note(&Note::Error { text: format!("undecodable message from {peer}: {error}") }),
            NetEvent::AuthFailed { detail, .. } => self.note(&Note::Error { text: format!("a device failed authentication: {detail}") }),
            NetEvent::Relay { .. } | NetEvent::Replaced | NetEvent::Notice(_) => self.status_dirty = true,
        }
    }

    fn feed(&mut self, input: Input) {
        let mut q = VecDeque::from([input]);
        while let Some(i) = q.pop_front() {
            let now = self.now();
            let acts = self.m.handle(&mut self.host, now, i);
            let mut refused: BTreeSet<String> = BTreeSet::new();
            let before = q.len();
            for a in acts {
                self.act(a, &mut q, &mut refused);
            }
            // Refusals first, before any other input (no later chunk of that peer
            // may go out while the machine does not know).
            let added: Vec<Input> = q.drain(before..).collect();
            let (refusals, rest): (Vec<Input>, Vec<Input>) = added.into_iter().partition(|x| matches!(x, Input::BlobRefused { .. }));
            for x in refusals.into_iter().rev() {
                q.push_front(x);
            }
            q.extend(rest);
        }
    }

    fn act(&mut self, a: Action, q: &mut VecDeque<Input>, refused: &mut BTreeSet<String>) {
        match a {
            Action::Send { peer, msg } => {
                // A `blob_have` is a statement about the copy held now. The
                // store may have evicted it after the machine queued this
                // action: never let a peer drop its copy on a stale word.
                if let Msg::BlobHave { id, kind, .. } = &msg {
                    if !self.host.has_blob(id, *kind) {
                        return;
                    }
                }
                if let Some(n) = &self.net {
                    if n.send(&peer, &msg).is_ok() {
                        self.counters.msgs_out += 1;
                    }
                }
            }
            Action::SendBlob { peer, stream, offset, data } => {
                if refused.contains(&peer) {
                    self.counters.refused += 1;
                    q.push_back(Input::BlobRefused { peer, stream, offset, data });
                    return;
                }
                let Some(n) = &self.net else { return };
                match n.try_send_blob(&peer, stream, offset, &data) {
                    Ok(()) => {
                        self.counters.blob_bytes_out += data.len() as u64;
                        if self.paths.get(&peer) == Some(&Path::Tunnel) && self.m.serving_original(&peer, stream) {
                            self.counters.tunnel_original_bytes_out += data.len() as u64;
                        }
                    }
                    Err(NetError::WouldBlock) => {
                        self.counters.refused += 1;
                        refused.insert(peer.clone());
                        q.push_back(Input::BlobRefused { peer, stream, offset, data });
                    }
                    Err(_) => {} // the peer is going down; PeerDown follows
                }
            }
            Action::ReadBlob { peer, stream, id, kind, offset, len } => {
                let data = self.store.read_blob(&id, kind, offset, len).map_err(|e| e.to_string());
                q.push_back(Input::BlobRead { peer, stream, offset, data });
            }
            Action::WriteBlob { id, kind, offset, total, data } => {
                if let Err(error) = self.host.write(&id, kind, offset, total, &data) {
                    q.push_back(Input::BlobWriteFailed { id, kind, error });
                }
            }
            Action::FinishBlob { id, kind, total } => {
                let (result, verdict) = match self.host.finish(&id, kind, total, self.cfg.verify.as_ref()) {
                    Ok(v) => (Ok(()), v),
                    Err(e) => (Err(e), (Verdict::Unknown, String::new())),
                };
                q.push_back(Input::BlobStored { id, kind, result, verdict: verdict.0, fk: verdict.1 });
            }
            Action::VerifyBlob { id, kind } => match &self.verify_tx {
                Some(tx) => {
                    let _ = tx.send((id, kind));
                }
                None => q.push_back(Input::BlobChecked { id, kind, verdict: Verdict::Unknown, fk: String::new() }),
            },
            Action::DropBlob { id, kind } => {
                // Put aside until a replacement is stored (A3).
                if let Err(e) = self.store.quarantine_blob(&id, kind) {
                    self.note(&Note::Error { text: format!("deleting the damaged copy of {id}: {e}") });
                }
            }
            Action::AbortBlob { id, kind } => self.host.abort(&id, kind),
            // Range previews (B'1): into the download's memory ranges.
            // Nothing is written to disk and nothing is advertised.
            Action::RangeData { id, offset, data, .. } => {
                self.counters.range_bytes_in += data.len() as u64;
                if let Some(p) = self.store.part_pub(&id) {
                    p.range_put(offset, &data);
                }
            }
            Action::RangeFailed { id, offset, reason, .. } => {
                if let Some(p) = self.store.part_pub(&id) {
                    p.range_failed(offset, &reason);
                }
            }
            Action::Flush => {
                // ~1 ms; the store reports Durable only when the mark moved,
                // so answer here.
                if let Err(e) = self.store.flush_now() {
                    self.note(&Note::Error { text: format!("flush: {e}") });
                }
                q.push_back(Input::Durable);
            }
            Action::Reconnect { .. } => {
                self.count_bytes();
                self.bytes_base = (self.counters.msg_bytes_out, self.counters.msg_bytes_in);
                if let Some(n) = self.net.take() {
                    n.shutdown();
                }
                self.paths.clear();
                self.counters.reconnects += 1;
                self.connect();
            }
            Action::Fetch { peer, req, url, id } => match self.cfg.fetcher.clone() {
                Some(f) => {
                    let tx = self.fetch_tx.clone();
                    let _ = std::thread::Builder::new().name("gleanash-fetch".into()).spawn(move || {
                        let r = f(&url, &id);
                        let _ = tx.send((peer, req, r.err()));
                    });
                }
                None => q.push_back(Input::FetchDone { peer, req, error: Some("this device cannot fetch".into()) }),
            },
            Action::SaveState { json } => {
                if let Some(p) = &self.cfg.state_path {
                    let tmp = p.with_extension("tmp");
                    let ok = std::fs::File::create(&tmp).and_then(|mut f| {
                        use std::io::Write;
                        f.write_all(json.as_bytes())?;
                        f.sync_all()
                    });
                    let ok = ok.and_then(|_| std::fs::rename(&tmp, p));
                    if let Err(e) = ok {
                        self.note(&Note::Error { text: format!("saving sync state: {e}") });
                    }
                }
            }
            Action::Note { note } => self.note(&note),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gleanash_net::peer_id_for;
    use gleanash_store::{KeyBundle, Options};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tungstenite::handshake::server::{Request, Response};
    use tungstenite::protocol::frame::coding::CloseCode;
    use tungstenite::protocol::CloseFrame;
    use tungstenite::Message;

    /// What the mock relay does with one connection.
    #[derive(Clone, Copy)]
    enum Say {
        Welcome,
        /// `dup`, close 4001 (§1.4: the id is live from another instance).
        Dup,
        /// `welcome`, then close 4000 (another connection with our id and instance).
        Replaced,
    }

    /// One connection the mock relay saw: (room, id, inst).
    type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

    /// A relay that answers the n-th connection of a room as `plan(room, n)` says.
    fn relay(plan: impl Fn(&str, usize) -> Say + Send + 'static) -> (String, Seen, Arc<AtomicBool>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let url = format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port());
        let (seen, stop) = (Seen::default(), Arc::new(AtomicBool::new(false)));
        let (s, st) = (seen.clone(), stop.clone());
        std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                let Ok((sock, _)) = l.accept() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                sock.set_nonblocking(false).unwrap();
                let mut path = String::new();
                let Ok(mut ws) = tungstenite::accept_hdr(sock, |req: &Request, resp: Response| {
                    path = req.uri().to_string();
                    Ok(resp)
                }) else {
                    continue;
                };
                let (p, q) = path.split_once('?').unwrap_or((&path, ""));
                let room = p.rsplit('/').next().unwrap_or("").to_string();
                let get = |k: &str| q.split('&').find_map(|kv| kv.strip_prefix(k)).unwrap_or("").to_string();
                let n = {
                    let mut seen = lock(&s);
                    let n = seen.iter().filter(|x| x.0 == room).count();
                    seen.push((room.clone(), get("id="), get("inst=")));
                    n
                };
                let say = plan(&room, n);
                let st = st.clone();
                std::thread::spawn(move || {
                    let close = |code: u16| Some(CloseFrame { code: CloseCode::Library(code), reason: "".into() });
                    match say {
                        Say::Dup => {
                            let _ = ws.send(Message::text(r#"{"t":"dup"}"#));
                            let _ = ws.close(close(4001));
                        }
                        Say::Welcome | Say::Replaced => {
                            let _ = ws.send(Message::text(r#"{"t":"welcome","you":"x","peers":[]}"#));
                            if matches!(say, Say::Replaced) {
                                let _ = ws.close(close(4000));
                            }
                        }
                    }
                    ws.get_ref().set_read_timeout(Some(Duration::from_millis(20))).unwrap();
                    while !st.load(Ordering::Relaxed) {
                        match ws.read() {
                            Ok(_) => {}
                            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                            Err(_) => break,
                        }
                    }
                });
            }
        });
        (url, seen, stop)
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(Instant::now() < end, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Someone who holds an older epoch's key (a removed device) can
    /// take this device's relay id in that room. A refusal (4001) or a
    /// takeover (4000) must not keep the device out of the old room, where a
    /// device that was offline gets the new key from it. The current room still
    /// takes a refusal as a second copy of this device and rotates (§2.6-3).
    #[test]
    fn a_refused_relay_id_does_not_keep_a_device_out_of_a_room() {
        let (main, old) = (RoomSecrets::from_dk(&[1; 32]), RoomSecrets::from_dk(&[2; 32]));
        let base = std::env::temp_dir().join("gleanash-old-room-tests").join(gleanash_store::new_id());
        let keys = KeyBundle { salt: "cw==".into(), iter: 1, wrapped_dk: "dw==".into(), ..Default::default() };
        let store = Arc::new(Store::create(&base.join("lib"), &base.join("app"), "lib-old-room", &keys, Options::default()).unwrap());
        let device = store.device();
        let (old_room, main_room) = (old.room.clone(), main.room.clone());
        let (url, seen, stop) = relay({
            let old_room = old_room.clone();
            move |room, n| match n {
                0 if room == old_room => Say::Dup,
                1 if room == old_room => Say::Replaced,
                _ => Say::Welcome,
            }
        });
        let config = |url: &str| {
            let mut c = NodeConfig::new(url, main.clone());
            c.instance = Some("stable-inst".into());
            c.direct = false;
            c.stun = None;
            c.timeouts = Some(Timeouts { reconnect_min: Duration::from_millis(20), reconnect_max: Duration::from_millis(200), ..Timeouts::default() });
            c
        };
        let mut cfg = config(&url);
        cfg.linger = vec![(EpochId::genesis(), old.clone())];
        let of = |room: &str| lock(&seen).iter().filter(|x| x.0 == room).map(|x| (x.1.clone(), x.2.clone())).collect::<Vec<_>>();

        // The old room: refused, then taken over, then left alone.
        let node = Node::start(store.clone(), cfg).unwrap();
        until("three connections to the old room", || of(&old_room).len() >= 3);
        std::thread::sleep(Duration::from_millis(500));
        node.stop();
        let c = of(&old_room);
        assert_eq!(c.len(), 3, "and it stays on the third: {c:?}");
        assert_eq!(c[0], (peer_id_for(&old.psk, &device), "stable-inst".to_string()), "first its own relay id");
        for x in &c[1..] {
            assert!(x.0 != c[0].0 && x.1 != "stable-inst", "then ids nobody has seen: {c:?}");
        }
        assert_ne!(c[1].0, c[2].0, "a new one each time");
        assert_eq!(store.device(), device, "an old room does not rotate the device id");
        assert_eq!(of(&main_room).len(), 1, "the current room is not touched");
        stop.store(true, Ordering::Relaxed);

        // The current room: refused once, the device takes a new id and connects with it.
        let main_room2 = main_room.clone();
        let (url, seen, stop) = relay(move |room, n| if room == main_room2 && n == 0 { Say::Dup } else { Say::Welcome });
        let node = Node::start(store.clone(), config(&url)).unwrap();
        until("a second connection to the current room", || lock(&seen).len() >= 2);
        node.stop();
        let c: Vec<String> = lock(&seen).iter().map(|x| x.1.clone()).collect();
        assert_ne!(store.device(), device, "rotated");
        assert_eq!(c, [peer_id_for(&main.psk, &device), peer_id_for(&main.psk, &store.device())]);
        stop.store(true, Ordering::Relaxed);

        // The current room, its id and instance taken over (4000): the
        // device is not stopped for good. It waits, then comes back as itself.
        let device = store.device();
        let main_room3 = main_room.clone();
        let (url, seen, stop) = relay(move |room, n| if room == main_room3 && n == 0 { Say::Replaced } else { Say::Welcome });
        let mut cfg = config(&url);
        cfg.timeouts.as_mut().unwrap().replaced_wait = Duration::from_millis(400);
        let t0 = Instant::now();
        let node = Node::start(store.clone(), cfg).unwrap();
        until("a second connection after a 4000", || lock(&seen).len() >= 2);
        assert!(t0.elapsed() >= Duration::from_millis(300), "only after the wait (400 ms, ±25%): {:?}", t0.elapsed());
        std::thread::sleep(Duration::from_millis(800));
        node.stop();
        let own = (main_room.clone(), peer_id_for(&main.psk, &device), "stable-inst".to_string());
        assert_eq!(*lock(&seen), [own.clone(), own], "the same id and instance, and it stays");
        assert_eq!(store.device(), device, "a takeover does not rotate the device id");
        stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&base);
    }
}
