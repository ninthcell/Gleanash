//! Live sync of the open library: one sync engine
//! (`gleanash_sync::native::Node`) per open library, on the session's own
//! [`Store`](gleanash_store::Store).
//!
//! How remote changes reach the window: the engine applies deltas and full
//! reconciles to the store itself; the store emits `Event::Applied`; the
//! session's watcher re-merges once per burst and sends the window only the
//! items that changed (`session.rs`). Local commits go through the store as
//! before; its `Committed` event makes the engine send them.
//!
//! Blobs: the grid asks for missing previews in batches, opening or exporting
//! an item waits for its original (with progress, or "원본은 ○○에 있음 ·
//! 오프라인"), an `archive` back-fills by itself. A blob that does not open
//! with the item's current file key is deleted and fetched again: a damaged
//! file, or two devices that filled the same address-only item at once.
//!
//! "Only on this device" (local-only) rule: the engine counts an item as
//! local-only until an `archive` peer acknowledged its record and original.
//! The count is kept when that can change, i.e. this device is a `cache`, or
//! the library has another `archive` device; it feeds the erase warning. When
//! this computer is the only archive, everything would count; instead
//! `PeerStatus::sole_archive` says so. The desktop shows no per-item sign:
//! that one warns about the browser's best-effort storage (the web app's),
//! and on an archive the set also holds records it rewrote itself (the
//! back-fills) that another archive has not seen yet.

use crate::backend::Reply;
use crate::i18n::tr;
use crate::member::ContestView;
use crate::session::{DeviceRow, Res, Session};
use gleanash_core::wire::Role;
use gleanash_net::pairing::Bundle;
use gleanash_net::{RoomSecrets, Timeouts};
use gleanash_shared::Item;
use gleanash_store::BlobKind;
use crate::session::session_files::{refuse_download, seg_feed, verify_src};
use gleanash_sync::native::{BlobSrc, Node, NodeConfig};
use gleanash_sync::{Note, Path as NetPath, PeerSync, Verdict};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- settings

/// Placeholder until the relay is deployed: an empty relay means this
/// computer works offline (and says so). Set `GLEANASH_RELAY` when building.
pub const RELAY_PLACEHOLDER: &str = "";
/// Placeholder origin of the web app, for pairing links and their QR code.
/// Set `GLEANASH_WEB_ORIGIN` when building.
pub const WEB_ORIGIN_PLACEHOLDER: &str = "https://gleanash.pages.dev";
/// Legacy `tunnel_mb` value written by the settings dialog. The policy itself
/// is fixed (`gleanash_sync::RELAY_ORIGINAL_LIMIT`), so this no longer changes
/// what may cross the relay.
pub const DEFAULT_TUNNEL_MB: u64 = 10;

/// The relay built in (`GLEANASH_RELAY` at compile time).
pub fn default_relay() -> String {
    option_env!("GLEANASH_RELAY").unwrap_or(RELAY_PLACEHOLDER).trim().to_string()
}

/// The web app origin built in (`GLEANASH_WEB_ORIGIN` at compile time).
pub fn default_web_origin() -> String {
    option_env!("GLEANASH_WEB_ORIGIN").unwrap_or(WEB_ORIGIN_PLACEHOLDER).trim().trim_end_matches('/').to_string()
}

/// A relay address the transport can use (`ws://` / `wss://`, or empty).
pub fn relay_ok(r: &str) -> bool {
    let r = r.trim();
    r.is_empty() || ((r.starts_with("wss://") || r.starts_with("ws://")) && r.len() > 8)
}

/// The pairing link the QR code shows (the web app reads `#j=`).
pub fn pairing_link(web_origin: &str, code: &str) -> String {
    format!("{}/#j={}", web_origin.trim().trim_end_matches('/'), code.replace('-', ""))
}

/// What a pairing link adds when the library does not live on the build relay
/// `&r=<relay>&m=<tag>`, else empty.
pub use gleanash_net::keys::pairing_link_extra;

/// Per library folder on this computer, in app data: the transport instance
/// id (stable per folder per machine) and the library's relay (from pairing,
/// or the setting), so a later build's default does not move a library.
///
/// `relay` is a cache: the
/// library record's `relay` wins and is copied here, so the next start finds
/// its address before the record is opened.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibSync {
    pub instance: String,
    pub relay: Option<String>,
    /// The last relay change this device told about, `<relay>|<stamp of the record's relay field>`:
    /// one notice per move (§4).
    pub relay_noticed: String,
    /// The same for "all devices have moved".
    pub moved_noticed: String,
    /// The relay this device last wrote into the library record itself (§3.7:
    /// told apart from a change that came in).
    pub mine: Option<String>,
    /// Relays this device left because another device's change beat its own at the
    /// same time (§3.7), with the deadline: it stays reachable there for that long.
    pub prev: Vec<crate::relaymove::OldRelay>,
    /// The role the person chose for this device, where the app asks (iOS). The device record says the same to the
    /// others; this copy is there when the record is not (the start of a library, the start of a follow).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
}

fn lib_file(app: &Path, lib_dir: &Path, suffix: &str) -> PathBuf {
    app.join("sync").join(format!("{}{suffix}", crate::dpapi::path_hash(lib_dir)))
}

impl LibSync {
    pub fn load(app: &Path, lib_dir: &Path) -> LibSync {
        let mut l: LibSync = std::fs::read(lib_file(app, lib_dir, ".json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if l.instance.is_empty() {
            let r: [u8; 8] = crate::crypto::random();
            l.instance = r.iter().map(|b| format!("{b:02x}")).collect();
            let _ = l.save(app, lib_dir);
        }
        l
    }
    /// The role chosen for this device, without making the file.
    pub fn role_of(app: &Path, lib_dir: &Path) -> Option<Role> {
        let b = std::fs::read(lib_file(app, lib_dir, ".json")).ok()?;
        serde_json::from_slice::<LibSync>(&b).ok()?.role
    }
    /// Keep the role the person chose (`None`: nothing was asked, nothing is written).
    pub fn set_role(app: &Path, lib_dir: &Path, role: Option<Role>) {
        if role.is_some() {
            LibSync::update(app, lib_dir, |l| l.role = role);
        }
    }
    pub fn save(&self, app: &Path, lib_dir: &Path) -> Result<(), String> {
        let p = lib_file(app, lib_dir, ".json");
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(p, serde_json::to_vec_pretty(self).unwrap_or_default()).map_err(|e| e.to_string())
    }
    /// Read, change and write back in one step: the sync and settings threads
    /// of one process do not lose each other's fields.
    pub fn update<R>(app: &Path, lib_dir: &Path, f: impl FnOnce(&mut LibSync) -> R) -> R {
        static GUARD: Mutex<()> = Mutex::new(());
        let _g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let mut l = LibSync::load(app, lib_dir);
        let r = f(&mut l);
        let _ = l.save(app, lib_dir);
        r
    }
}

/// How to run the engine for one library.
#[derive(Clone, Debug)]
pub struct SyncOpts {
    /// Empty: no relay configured, offline.
    pub relay: String,
    pub direct: bool,
    /// Bytes.
    pub tunnel_limit: u64,
    pub instance: String,
    pub state_path: Option<PathBuf>,
    pub stun: Option<String>,
    pub timeouts: Option<Timeouts>,
}

impl SyncOpts {
    /// For the library in `lib_dir`: the effective relay.
    /// The library record's `relay` (`recorded`, D1) wins, so every device
    /// follows what the others wrote; without one this computer's app data
    /// (`LibSync`, a cache), else `relay` (the setting).
    pub fn for_library(app: &Path, lib_dir: &Path, relay: &str, recorded: Option<String>, direct: bool, _tunnel_mb: u64) -> SyncOpts {
        let l = LibSync::load(app, lib_dir);
        SyncOpts {
            relay: recorded.filter(|r| !r.trim().is_empty()).or(l.relay.filter(|r| !r.trim().is_empty())).unwrap_or_else(|| relay.trim().to_string()),
            direct,
            // Product policy, not a user setting: old config files may still
            // carry tunnel_mb, but it cannot raise (or lower) the limit.
            tunnel_limit: gleanash_sync::RELAY_ORIGINAL_LIMIT,
            instance: l.instance,
            state_path: Some(lib_file(app, lib_dir, "-state.json")),
            stun: Some("stun.cloudflare.com:3478".into()),
            timeouts: None,
        }
    }
}

// ---------------------------------------------------------------- status

/// A connected device.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub device: String,
    /// From its device record (§5.3).
    pub name: String,
    /// "desktop" / "ios" / "web".
    pub kind: String,
    pub role: Option<Role>,
    /// Direct connection (LAN / NAT traversal) rather than the relay tunnel.
    pub direct: bool,
    pub sync: PeerSync,
}

/// A preview or original on its way.
#[derive(Clone, Debug, PartialEq)]
pub struct TransferView {
    pub id: String,
    pub name: String,
    pub original: bool,
    /// true: this device sends.
    pub out: bool,
    pub device: String,
    pub done: u64,
    pub total: u64,
}

/// What the window and the tray show about syncing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeerStatus {
    /// The engine runs (a relay is configured).
    pub running: bool,
    pub relay: String,
    pub role: Role,
    pub peers: Vec<Peer>,
    /// Items only on this device (the rule in the module docs); counted, never shown per item.
    pub local_only: BTreeSet<String>,
    /// This computer is the library's only archive: everything is only here.
    pub sole_archive: bool,
    pub transfers: Vec<TransferView>,
    /// Blobs still to fetch, and how many of them no connected device has.
    pub wanted: usize,
    pub parked: usize,
    pub last_error: String,
    /// Equal vectors, different checksums even after a full reconcile (§2.4).
    pub diverged: bool,
    /// 연결 끊기 (§13): this device was removed, by these devices (names).
    pub removed_by: Option<String>,
    /// Removed by a mutual removal the more senior device won.
    pub outvoted: bool,
    /// The rekeys did not know this device yet: waiting for a member.
    pub waiting: bool,
    /// Waiting because my branch lost and the winner does not know this
    /// device: the window asks to re-connect if nobody does.
    pub lost_branch: bool,
    /// Waiting as a device the others do not know (a restored backup): the
    /// window asks to re-connect with a code that takes it.
    pub unknown: bool,
    /// Following a rekey: dots of the base received, of all.
    pub rekeying: Option<(u64, u64)>,
    /// Contested epochs (§13.6): ask the user (`on` None), or tell them which
    /// side this device is on.
    pub contested: Vec<ContestView>,
    /// Originals this device does not hold yet.
    pub originals_missing: OriginalsMissing,
    /// What is on this device and on no archive. `None` on an archive, and until an engine has run.
    pub only_here: Option<OnlyHere>,
    /// The main relay turned this device away because of a limit of the room, and nothing shows yet that it is over:
    /// (4008 room full | 4030 daily limit, when it said so in ms since the Unix epoch).
    pub relay_cap: Option<(u16, u64)>,
    /// The main relay said "another running copy holds this device id" more often than the engine rotates for, so this
    /// device leaves that relay alone for an hour. Display only.
    pub relay_resting: bool,
}

/// What a cache has that no archive has yet, as far as it knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OnlyHere {
    /// The records whose original is only here.
    pub ids: BTreeSet<String>,
    /// The bytes of those originals (the sealed files), and when the first of them was added (ms; 0: none, or unknown).
    pub bytes: u64,
    pub oldest: i64,
    /// Other items added or edited here; `addresses` are the ones whose file is still to be downloaded.
    pub edits: usize,
    pub addresses: usize,
    /// This device's other writes no archive has (deletes, folders, devices, the name of the scrapbook).
    pub writes: u64,
    /// Of `ids`: too big for the relay, with no direct way to an archive open now (how many, their bytes).
    pub blocked: (u64, u64),
    /// Since a device was disconnected no archive has said what it holds: `edits` and `writes` count all that was ever
    /// written here (`gleanash_sync::Status::recheck`).
    pub recheck: bool,
}

/// How many originals are not on this device and how big they are together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OriginalsMissing {
    /// Of the records readable here.
    pub count: usize,
    /// Sum of the items' plaintext sizes (`Item::size`, from the sealed
    /// record), not of the sealed files.
    pub bytes: u64,
    /// How much of `bytes` has already arrived, in downloads still under way.
    pub partial: u64,
    /// Records not readable here (a locked folder not opened) whose original
    /// file is not here. An upper bound: whether such a record has an original
    /// at all (a link or a board has none) is unknown, and so is its size.
    pub locked: usize,
    /// The original of one of those is arriving now.
    pub locked_receiving: bool,
}

impl PeerStatus {
    /// Some connected device is not in sync yet.
    pub fn syncing(&self) -> bool {
        self.peers.iter().any(|p| matches!(p.sync, PeerSync::Hello | PeerSync::Syncing | PeerSync::Behind))
    }
}

/// The session's share of syncing.
#[derive(Default)]
pub struct LiveState {
    node: Mutex<Option<(Node, SyncOpts)>>,
    /// How the engine ran when [`Session::pause_sync`] stopped it.
    paused: Mutex<Option<SyncOpts>>,
    status: Mutex<PeerStatus>,
    /// Blobs a user asked for that no connected device has.
    unavailable: Mutex<HashSet<(String, bool)>>,
    /// Originals a user asked for that may only cross a direct path.
    waiting_direct: Mutex<HashSet<(String, bool)>>,
    /// Item id → (has an original, has a preview, plaintext size), from the
    /// decrypted records; the engine's back-fill skips what does not exist,
    /// and the requester's tunnel rule uses the size.
    kinds: Arc<RwLock<HashMap<String, (bool, bool, u64)>>>,
    previews: Mutex<Vec<String>>,
    healed: Mutex<HashMap<(String, bool), u32>>,
    role: Mutex<Option<Role>>,
    /// The relay this session is moving the engine to (a change made here, or a
    /// follow): the merge that brings the same record again does not start a
    /// second move or a second notice (`session_relay.rs`).
    pub(crate) relay_target: Mutex<Option<String>>,
    /// A relay this computer was moving the engine to when another device's change (the winner of a
    /// change made at the same time, §3.7) sent it elsewhere: the older restart, still waiting for its
    /// peers, must not start the engine there after all.
    pub(crate) relay_superseded: Mutex<Option<String>>,
    /// (device id, relay) last written into the device record's `relay`.
    pub(crate) device_relay: Mutex<(String, String)>,
    /// `Session::relay_move_state` memo: (digest of what it was computed from, result).
    pub(crate) move_memo: Mutex<Option<(String, Option<crate::session::session_relay::RelayProgress>)>>,
    /// The old relays the engine stays on besides its main one, as last told to it
    /// (`Session::sync_lingers`).
    pub(crate) lingering: Mutex<Vec<String>>,
    /// When the nearest of them expires (ms since the epoch; 0: none): the
    /// events thread then asks `Session::sync_lingers` again.
    pub(crate) linger_due: AtomicU64,
    /// The main relay has said no `welcome` since when, and whether the notice was shown
    /// (`Session::watch_relay_outage`).
    pub(crate) relay_down: Mutex<Option<crate::session::session_relay::RelayDown>>,
    /// How long the main relay may be silent before the outage shows, in ms (0: the
    /// default, 30 minutes; tests make it short).
    pub(crate) relay_down_after_ms: AtomicU64,
    /// The window is shown: progress may be published without a note.
    pub visible: AtomicBool,
    /// On a cache: the last [`Session::originals_missing`] (nearly every original is missing there) …
    missing_memo: Mutex<Option<(Instant, OriginalsMissing)>>,
    /// … the originals only here and their bytes …
    only_memo: Mutex<(Vec<String>, u64)>,
    /// … when to look whether it holds more originals than it should ([`Session::trim_cache`]), one look at a time …
    trim_at: Mutex<Option<Instant>>,
    trimming: AtomicBool,
    /// … and how many bytes of them it should (0: the default; tests make it small).
    pub(crate) cache_limit: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl LiveState {
    /// The merged items changed (called by `Session::show`).
    pub fn index(&self, items: &HashMap<String, Item>) {
        let k: HashMap<String, (bool, bool, u64)> = items.iter().map(|(id, it)| (id.clone(), (it.has_original(), it.has_thumb && !it.fk.is_empty(), it.size))).collect();
        *self.kinds.write().unwrap_or_else(|e| e.into_inner()) = k;
    }
    /// Some merged items changed: `(id, Some((has original, has preview,
    /// plaintext size)))`, or `None` when the item is gone.
    pub fn index_changes(&self, changes: Vec<(String, Option<(bool, bool, u64)>)>) {
        if changes.is_empty() {
            return;
        }
        let mut k = self.kinds.write().unwrap_or_else(|e| e.into_inner());
        for (id, x) in changes {
            match x {
                Some(x) => k.insert(id, x),
                None => k.remove(&id),
            };
        }
    }
}

/// Does item `id` have a blob of this kind at all (something the engine may ask peers for)?
/// An address-only item has none yet, a clip has a preview but no original
/// Unknown (e.g. in a locked folder not opened here): try anyway.
fn kind_exists(k: &HashMap<String, (bool, bool, u64)>, id: &str, kind: BlobKind) -> bool {
    k.get(id).is_none_or(|(o, t, _)| if kind == BlobKind::Original { *o } else { *t })
}

impl LiveState {
    /// [`kind_exists`] on the index (tests).
    #[cfg(test)]
    pub(crate) fn has_kind(&self, id: &str, kind: BlobKind) -> bool {
        kind_exists(&self.kinds.read().unwrap_or_else(|e| e.into_inner()), id, kind)
    }
}

fn kind_name(kind: BlobKind) -> &'static str {
    if kind == BlobKind::Thumb {
        "thumb"
    } else {
        "original"
    }
}

/// Why `ensure_original` did not produce the file. `DirectOnly` is a normal
/// policy outcome, not a missing file: the UI should wait for a direct path.
#[derive(Debug)]
pub enum EnsureError {
    DirectOnly,
    Other(String),
}

impl std::fmt::Display for EnsureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnsureError::DirectOnly => f.write_str(&tr("원본이 커서 직접 연결을 기다리는 중입니다")),
            EnsureError::Other(e) => f.write_str(e),
        }
    }
}

/// On a cache, how old [`PeerStatus::originals_missing`] may be.
const MISSING_EVERY: Duration = Duration::from_secs(3);
/// A cache looks at how much it holds this long after the start and after an original came, and now and then.
const TRIM_FIRST: Duration = Duration::from_secs(60);
const TRIM_AFTER: Duration = Duration::from_secs(5);
const TRIM_EVERY: Duration = Duration::from_secs(600);

/// How often a blob is deleted and fetched again in one session at most.
const MAX_HEALS: u32 = 3;

impl Session {
    pub(crate) fn devices(&self) -> Vec<DeviceRow> {
        self.info_devices()
    }

    /// This device's role, from its device record.
    pub fn my_role(&self) -> Role {
        self.devices().into_iter().find(|d| d.this).map(|d| d.doc.role).unwrap_or_else(|| self.own_role())
    }

    /// This device is a cache, as the engine was last told.
    pub(crate) fn is_cache(&self) -> bool {
        lock(&self.live.role).unwrap_or_else(|| self.own_role()) == Role::Cache
    }

    /// Start (or restart) the engine. No relay: offline, nothing started.
    pub fn start_sync(&self, o: SyncOpts) -> Res<()> {
        self.stop_sync();
        if self.store().is_read_only() {
            // Nothing could be stored.
            return Err(tr("디스크 공간이 부족해 스크랩북을 읽기 전용으로 열었습니다. 공간을 비운 뒤 다시 여세요").into());
        }
        if o.relay.trim().is_empty() {
            *lock(&self.live.status) = PeerStatus { role: self.my_role(), ..Default::default() };
            self.publish_status(true);
            return Ok(());
        }
        if !relay_ok(&o.relay) {
            return Err(trf!("릴레이 주소가 올바르지 않습니다: {0}", o.relay));
        }
        let role = self.my_role();
        *lock(&self.live.role) = Some(role);
        let (tx, rx) = channel::<Note>();
        let mut c = NodeConfig::new(o.relay.trim(), RoomSecrets::from_dk(&self.dk()));
        c.kind = crate::session::DEVICE_KIND.into();
        c.instance = Some(o.instance.clone());
        c.direct = o.direct;
        c.stun = o.stun.clone();
        c.timeouts = o.timeouts.clone();
        c.state_path = o.state_path.clone();
        if let Some(d) = o.state_path.as_ref().and_then(|p| p.parent()) {
            let _ = std::fs::create_dir_all(d);
        }
        // (An archive fetches every preview; a cache those it shows, as the web app does.)
        c.sync = gleanash_sync::Config { role, tunnel_original_limit: o.tunnel_limit, note_fetched: true, room: self.epoch_id(), ..Default::default() };
        // Membership (§13): who I am, the documents, the older rooms to linger in.
        let (ident, docs) = self.sync_membership();
        c.identity = ident;
        c.docs = Some(docs);
        c.answers = self.member_file().answers;
        for (e, k, serve) in self.linger_rooms() {
            if serve {
                match self.store.frozen_replica(&e.id) {
                    Ok(r) => {
                        c.frozen.insert(e.id.clone(), r);
                    }
                    Err(x) => eprintln!("sync: the frozen replica of epoch {}: {x}", e.n),
                }
            }
            c.linger.push((e, RoomSecrets::from_dk(&k)));
        }
        // The old relays of a move still under way.
        let stay = self.linger_relays();
        self.live.linger_due.store(stay.iter().map(|o| o.until).min().unwrap_or(0), Ordering::Relaxed);
        c.relay_linger = stay.into_iter().map(|o| o.url).collect();
        *lock(&self.live.lingering) = c.relay_linger.clone();
        c.base_cut = self.member_file().follow.filter(|f| f.reset && !f.based).map(|f| f.cut);
        // G6: own edits not replayed yet count as unsaved elsewhere.
        let mf = self.member_file();
        c.pending_edits = mf.follow.map(|f| f.todo.len()).or(mf.held.map(|h| h.todo.len())).unwrap_or(0) as u64;
        let me = self.me.clone();
        c.fetcher = Some(Arc::new(move |url: &str, id: &str| match me.upgrade() {
            Some(s) => s.fetch_for_peer(url, id),
            None => Err("the library was closed".into()),
        }));
        let tx = Mutex::new(tx);
        c.notify = Some(Arc::new(move |n: &Note| {
            let _ = lock(&tx).send(n.clone());
        }));
        let kinds = self.live.kinds.clone();
        c.has_kind = Some(Arc::new(move |id: &str, kind: BlobKind| kind_exists(&kinds.read().unwrap_or_else(|e| e.into_inner()), id, kind)));
        // The index holds what this device can read: those originals come first.
        let kinds = self.live.kinds.clone();
        c.readable = Some(Arc::new(move |id: &str| kinds.read().unwrap_or_else(|e| e.into_inner()).contains_key(id)));
        let rules = self.live.kinds.clone();
        c.relay_rule = Some(Arc::new(move |id: &str, kind: BlobKind| {
            // Unknown (locked folder, record not arrived): the holder's
            // sealed-length check still applies. Known originals at or above
            // the product limit are direct-only.
            kind != BlobKind::Original
                || rules.read().unwrap_or_else(|e| e.into_inner()).get(id).is_none_or(|(_, _, size)| *size < gleanash_sync::RELAY_ORIGINAL_LIMIT)
        }));
        // Hearsay about archives (`held_by`) counts only for devices this
        // device's own records call archives.
        let me = self.me.clone();
        c.archive_whos = Some(Arc::new(move || match me.upgrade() {
            Some(s) => s
                .info_devices()
                .into_iter()
                .filter(|d| d.doc.role == Role::Archive)
                .map(|d| match d.member {
                    Some(m) => format!("m:{m}"),
                    None => format!("d:{}", d.id),
                })
                .collect(),
            None => BTreeSet::new(),
        }));
        // Received and held files are checked with the item's file key before
        // they are acknowledged (§6); unknown here (locked folder not opened,
        // record not arrived yet): "stored, unverified".
        let me = self.me.clone();
        c.verify = Some(Arc::new(move |id: &str, kind: BlobKind, src: BlobSrc| {
            let Some(s) = me.upgrade() else { return (Verdict::Unknown, String::new()) };
            match s.item_of(id).map(|i| i.fk).filter(|k| !k.is_empty()) {
                // With the key's identity: an acknowledgement is for that key (A11).
                // Streaming (docs/FILE_FORMAT.md): one segment in memory.
                Some(fk) if verify_src(&fk, id, kind, src) => (Verdict::Good, gleanash_core::file_key_id(&fk)),
                Some(_) => (Verdict::Bad, String::new()),
                None => (Verdict::Unknown, String::new()),
            }
        }));
        // Downloads whose key is known here are checked segment by segment as
        // they arrive: only verified segments count as resumable progress.
        let me = self.me.clone();
        c.seg_check = Some(Arc::new(move |id: &str, kind: BlobKind| {
            let s = me.upgrade()?;
            let fk = s.item_of(id).map(|i| i.fk).filter(|k| !k.is_empty())?;
            seg_feed(&fk, id, kind)
        }));
        c.refuse = Some(Arc::new(refuse_download));
        let node = Node::start(self.store.clone(), c)?;
        *lock(&self.live.node) = Some((node, o));
        *lock(&self.live.trim_at) = Some(Instant::now() + TRIM_FIRST);
        spawn_events(self.me.clone(), rx);
        self.publish_status(true);
        Ok(())
    }

    /// Run `f` on the engine, if it runs.
    pub(crate) fn with_node(&self, f: impl FnOnce(&Node)) {
        if let Some((n, _)) = lock(&self.live.node).as_ref() {
            f(n);
        }
    }

    /// Stop the engine (say bye to peers, close the transport).
    pub fn stop_sync(&self) {
        *lock(&self.live.paused) = None;
        let n = lock(&self.live.node).take();
        if let Some((node, _)) = n {
            node.stop();
            let mut st = lock(&self.live.status);
            st.running = false;
            st.peers.clear();
            st.transfers.clear();
        }
    }

    /// Leave the relay for a while (an app in the background): the engine stops as in [`Session::stop_sync`], and
    /// [`Session::resume_sync`] starts it as it was. Any other start or stop in between takes over.
    pub fn pause_sync(&self) {
        let o = self.sync_opts();
        self.stop_sync();
        *lock(&self.live.paused) = o;
    }

    /// After [`Session::pause_sync`]; nothing to do when it was not paused.
    pub fn resume_sync(&self) -> Res<()> {
        let o = lock(&self.live.paused).take();
        o.map_or(Ok(()), |o| self.start_sync(o))
    }

    /// "Compare again" after a divergence: reconnect, every peer starts over
    /// with hello (and a full reconcile when the checksums still differ).
    pub fn restart_sync(&self) -> Res<()> {
        let o = lock(&self.live.node).as_ref().map(|(_, o)| o.clone());
        match o {
            Some(o) => self.start_sync(o),
            None => Ok(()),
        }
    }

    /// How the engine runs, or will again when the pause ends.
    pub fn sync_opts(&self) -> Option<SyncOpts> {
        let o = lock(&self.live.node).as_ref().map(|(_, o)| o.clone());
        o.or_else(|| lock(&self.live.paused).clone())
    }

    pub fn set_visible(&self, on: bool) {
        self.live.visible.store(on, Ordering::Relaxed);
    }

    pub fn sync_status(&self) -> PeerStatus {
        lock(&self.live.status).clone()
    }

    /// Live originals whose file is not on this device, with the sum of their
    /// sizes. `count` and `bytes` are the same set as `missing_originals`
    /// (items whose record is readable here and has a file); the size comes
    /// from the merged item. Records not readable here are only counted.
    pub fn originals_missing(&self) -> OriginalsMissing {
        let store = self.store();
        let ids = store.missing_blobs(BlobKind::Original);
        let k = self.live.kinds.read().unwrap_or_else(|e| e.into_inner());
        let mut out = OriginalsMissing::default();
        for id in ids {
            match k.get(&id) {
                Some((true, _, size)) => {
                    out.count += 1;
                    out.bytes += size;
                    // The checked front of the sealed file (a little longer than the plaintext).
                    out.partial += store.part_pub(&id).map_or(0, |p| p.state().readable.min(*size));
                }
                Some(_) => {}
                None => {
                    out.locked += 1;
                    out.locked_receiving |= store.part_pub(&id).is_some();
                }
            }
        }
        out
    }

    /// [`Session::originals_missing`] for the status, which is made twice a second while the window shows.
    fn missing_now(&self, role: Role) -> OriginalsMissing {
        if role != Role::Cache {
            return self.originals_missing();
        }
        if let Some((at, m)) = *lock(&self.live.missing_memo) {
            if at.elapsed() < MISSING_EVERY {
                return m;
            }
        }
        let m = self.originals_missing();
        *lock(&self.live.missing_memo) = Some((Instant::now(), m));
        m
    }

    /// What the status `s` of the engine says about this device's own things.
    fn only_here(&self, s: &gleanash_sync::Status, archive: bool) -> OnlyHere {
        let mut out = OnlyHere { blocked: (s.local_only_blocked.n, s.local_only_blocked.bytes), recheck: s.recheck && archive, ..Default::default() };
        out.bytes = {
            let mut memo = lock(&self.live.only_memo);
            if memo.0 != s.local_originals {
                *memo = (s.local_originals.clone(), s.local_originals.iter().filter_map(|id| self.store.blob_len(id, BlobKind::Original)).sum());
            }
            memo.1
        };
        out.oldest = s.local_originals.iter().filter_map(|id| self.peek(id, |i| i.added)).filter(|t| *t > 0).min().unwrap_or(0);
        out.ids = s.local_originals.iter().cloned().collect();
        for id in s.local_edits.iter().filter(|id| !out.ids.contains(*id)) {
            if self.peek(id, |i| i.fk.is_empty() && !i.url.is_empty()) == Some(true) {
                out.addresses += 1;
            } else {
                out.edits += 1;
            }
        }
        // (Each of those items is a write as well, and so is the record of a picture added here.)
        out.writes = s.local_writes.saturating_sub(s.local_edits.len() as u64);
        out
    }

    /// Look at how much this cache holds before `wait` is over.
    pub(crate) fn trim_soon(&self, wait: Duration) {
        let t = Instant::now() + wait;
        let mut at = lock(&self.live.trim_at);
        *at = Some(at.map_or(t, |a| a.min(t)));
    }
    /// It is time ([`LiveState::trim_at`]): on a thread of its own.
    fn trim_when_due(&self) {
        {
            let mut at = lock(&self.live.trim_at);
            if at.is_none_or(|t| Instant::now() < t) {
                return;
            }
            *at = Some(Instant::now() + TRIM_EVERY);
        }
        // (Where nobody chose the role, on a computer, everything that came stays.)
        if !self.is_cache() || LibSync::role_of(&self.app, &self.dir()).is_none() || self.live.trimming.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        std::thread::spawn(move || {
            let Some(s) = me.upgrade() else { return };
            s.trim_cache();
            s.live.trimming.store(false, Ordering::SeqCst);
        });
    }

    /// Item records known here to have no original of their own (a link item,
    /// a clip, an address-only item): the store, which reads no plaintext,
    /// counts them among the originals it does not have.
    pub(crate) fn without_original(&self) -> usize {
        self.live.kinds.read().unwrap_or_else(|e| e.into_inner()).values().filter(|k| !k.0).count()
    }

    /// Archives this device (as a cache) has not connected to for 7 days or
    /// more: their acknowledgements alone no longer let it drop an original
    /// (name, days).
    pub(crate) fn unseen_archives(&self) -> Vec<(String, u64)> {
        let s = {
            let g = lock(&self.live.node);
            let Some((node, _)) = g.as_ref() else { return vec![] };
            node.status()
        };
        if s.archives_unseen.is_empty() {
            return vec![];
        }
        let devices = self.devices();
        s.archives_unseen
            .into_iter()
            .map(|u| {
                let by_member = u.who.strip_prefix("m:").and_then(|m| devices.iter().find(|d| d.member.as_deref() == Some(m)));
                let name = devices.iter().find(|d| d.id == u.device).or(by_member).map(|d| d.doc.name.clone()).filter(|n| !n.is_empty());
                (name.unwrap_or_else(|| tr("다른 기기").to_string()), u.days)
            })
            .collect()
    }

    pub(crate) fn compute_status(&self) -> PeerStatus {
        let devices = self.devices();
        let role = self.my_role();
        let name_of = |dev: &str| devices.iter().find(|d| d.id == dev).map(|d| d.doc.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| tr("다른 기기").to_string());
        let g = lock(&self.live.node);
        let mf = self.member_file();
        let names: std::collections::BTreeMap<String, String> = devices.iter().filter_map(|d| d.member.clone().map(|m| (m, d.doc.name.clone()))).collect();
        let removed_by = mf.removed.as_ref().filter(|_| !mf.keep_branch).map(|r| r.by.iter().map(|m| names.get(m).cloned().filter(|n| !n.is_empty()).unwrap_or_else(|| tr("다른 기기").to_string())).collect::<Vec<_>>().join(", "));
        let (outvoted, waiting) = (mf.removed.as_ref().is_some_and(|r| r.outvoted), mf.waiting);
        let lost_branch = waiting && mf.waiting_at.is_some();
        let unknown = waiting && mf.unknown;
        let contested = self.contest_views(&names);
        let Some((node, o)) = g.as_ref() else {
            drop(g);
            // Without an engine: what it last said (an app in the background, or about to forget the scrapbook).
            let only_here = lock(&self.live.status).only_here.clone().filter(|_| role == Role::Cache);
            return PeerStatus { role, removed_by, outvoted, waiting, lost_branch, unknown, contested, rekeying: mf.follow.map(|_| (0, 0)), originals_missing: self.missing_now(role), only_here, ..Default::default() };
        };
        let s = node.status();
        let relay = o.relay.clone();
        let relay_cap = node.relay_info().into_iter().find(|r| r.main).and_then(|r| r.cap).map(|c| (c.code, c.at_ms));
        drop(g);
        let other_archive = devices.iter().any(|d| !d.this && d.doc.role == Role::Archive);
        let badges = role == Role::Cache || other_archive;
        let only_here = (role == Role::Cache).then(|| self.only_here(&s, other_archive));
        let mut transfers = vec![];
        for p in &s.peers {
            for t in &p.transfers {
                let name = self.item_of(&t.id).map(|i| i.full_name()).unwrap_or_default();
                transfers.push(TransferView { id: t.id.clone(), name, original: t.kind == BlobKind::Original, out: t.out, device: name_of(&p.device), done: t.done, total: t.total });
            }
        }
        PeerStatus {
            running: true,
            relay,
            role,
            peers: s.peers.iter().map(|p| Peer { device: p.device.clone(), name: name_of(&p.device), kind: p.kind.clone(), role: p.role, direct: p.path == NetPath::Direct, sync: p.sync }).collect(),
            local_only: if badges { s.local_only.into_iter().collect() } else { BTreeSet::new() },
            sole_archive: !badges,
            transfers,
            wanted: s.wanted,
            parked: s.parked,
            last_error: s.last_error.unwrap_or_default(),
            diverged: s.diverged,
            removed_by,
            outvoted,
            waiting,
            lost_branch,
            unknown,
            rekeying: mf.follow.as_ref().map(|_| s.base.unwrap_or((0, 0))),
            contested,
            originals_missing: self.missing_now(role),
            only_here,
            relay_cap,
            relay_resting: s.relay_resting,
        }
    }

    /// Recompute the status; tell the window when it changed (or `force`).
    pub(crate) fn publish_status(&self, force: bool) {
        let st = self.compute_status();
        {
            let mut cur = lock(&self.live.status);
            if *cur == st && !force {
                return;
            }
            *cur = st.clone();
        }
        self.emit(Reply::Peers(st));
    }

    /// After every re-merge: follow this device's role, refresh the status
    /// (the device list decides the badge rule), check re-keyed items.
    pub(crate) fn after_show(&self, rekeyed: &[String]) {
        let role = self.my_role();
        {
            let mut r = lock(&self.live.role);
            if *r != Some(role) {
                *r = Some(role);
                if let Some((n, _)) = lock(&self.live.node).as_ref() {
                    n.set_role(role);
                }
            }
        }
        if let Some((n, _)) = lock(&self.live.node).as_ref() {
            // Records may have arrived or folders opened: files that could
            // not be checked before may be now.
            n.recheck();
        }
        if lock(&self.live.node).is_some() {
            self.publish_status(false);
        }
        self.after_relay_merge();
        self.sync_lingers();
        let held: Vec<String> = rekeyed.iter().filter(|id| self.store.has_blob(id, BlobKind::Thumb) || self.store.has_blob(id, BlobKind::Original)).cloned().collect();
        if !held.is_empty() {
            let me = self.me.clone();
            std::thread::spawn(move || {
                for id in held {
                    let Some(s) = me.upgrade() else { return };
                    s.check_blobs(&id);
                }
            });
        }
    }

    // ------------------------------------------------------------ blobs

    /// Does the blob held here open with the item's current file key?
    /// None: nothing held, or the key is not known.
    pub fn verify_blob(&self, id: &str, kind: BlobKind) -> Option<bool> {
        let fk = self.item_of(id).map(|i| i.fk).filter(|k| !k.is_empty())?;
        self.store.blob_len(id, kind)?;
        // Streaming (docs/FILE_FORMAT.md): one segment in memory.
        let ok = match self.store.open_blob(id, kind).ok()? {
            gleanash_store::BlobData::File(f) => {
                let n = f.metadata().ok()?.len();
                verify_src(&fk, id, kind, BlobSrc::File(&f, n))
            }
            gleanash_store::BlobData::Mem(b) => verify_src(&fk, id, kind, BlobSrc::Mem(&b)),
        };
        Some(ok)
    }

    /// Verify both blobs of an item; delete and fetch again what does not open.
    pub fn check_blobs(&self, id: &str) {
        for kind in [BlobKind::Thumb, BlobKind::Original] {
            if self.verify_blob(id, kind) == Some(false) {
                self.heal_blob(id, kind);
            }
        }
    }

    /// Put aside a blob that does not open (kept until a replacement is
    /// stored, A3) and ask the peers for it again.
    pub fn heal_blob(&self, id: &str, kind: BlobKind) {
        let k = (id.to_string(), kind == BlobKind::Original);
        {
            let mut h = lock(&self.live.healed);
            let n = h.entry(k.clone()).or_default();
            if *n >= MAX_HEALS {
                return;
            }
            *n += 1;
        }
        eprintln!("sync: {} of {id} does not open with the item's key; fetching it again", kind_name(kind));
        if let Err(e) = self.store.quarantine_blob(id, kind) {
            eprintln!("sync: putting aside {id}: {e}");
            return;
        }
        lock(&self.live.unavailable).remove(&k);
        lock(&self.live.waiting_direct).remove(&k);
        if let Some((n, _)) = lock(&self.live.node).as_ref() {
            match kind {
                BlobKind::Thumb => n.want_previews(vec![id.to_string()]),
                BlobKind::Original => n.want_original(id),
            }
        }
        self.emit(Reply::BlobArrived(id.to_string()));
    }

    /// The grid shows an item whose preview is not here: ask the peers
    /// (collected for a moment, then sent as one batch). Returns whether it
    /// was asked for.
    pub fn want_preview(&self, id: &str) -> bool {
        if lock(&self.live.node).is_none() {
            return false;
        }
        let first = {
            let mut q = lock(&self.live.previews);
            if !q.iter().any(|x| x == id) {
                q.push(id.to_string());
            }
            q.len() == 1
        };
        if first {
            let me = self.me.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                let Some(s) = me.upgrade() else { return };
                let ids = std::mem::take(&mut *lock(&s.live.previews));
                if let Some((n, _)) = lock(&s.live.node).as_ref() {
                    n.want_previews(ids);
                };
            });
        }
        true
    }

    /// Make sure the original of `id` is here: fetch it from a connected
    /// device first if needed (`progress` gets "원본 받는 중… n%").
    pub fn ensure_original(&self, id: &str, progress: &dyn Fn(String)) -> Res<()> {
        self.ensure_original_state(id, progress).map_err(|e| e.to_string())
    }

    /// `ensure_original` with the policy outcome kept distinct, for the
    /// command surface (the viewer shows a direct-only wait, not "offline").
    pub fn ensure_original_state(&self, id: &str, progress: &dyn Fn(String)) -> Result<(), EnsureError> {
        if self.store.has_blob(id, BlobKind::Original) {
            return Ok(());
        }
        let k = (id.to_string(), true);
        lock(&self.live.unavailable).remove(&k);
        lock(&self.live.waiting_direct).remove(&k);
        let asked = lock(&self.live.node).as_ref().map(|(n, _)| n.want_original(id)).is_some();
        if !asked {
            return Err(EnsureError::Other(self.where_text()));
        }
        progress(tr("원본을 다른 기기에서 받는 중…").into());
        let t0 = Instant::now();
        let (mut moved, mut done) = (Instant::now(), 0u64);
        loop {
            std::thread::sleep(Duration::from_millis(100));
            if self.store.has_blob(id, BlobKind::Original) {
                return Ok(());
            }
            if lock(&self.live.waiting_direct).contains(&k) {
                return Err(EnsureError::DirectOnly);
            }
            if lock(&self.live.unavailable).contains(&k) {
                return Err(EnsureError::Other(self.where_text()));
            }
            let st = match lock(&self.live.node).as_ref() {
                Some((n, _)) => n.status(),
                None => return Err(EnsureError::Other(self.where_text())),
            };
            if st.peers.is_empty() && t0.elapsed() > Duration::from_secs(3) {
                return Err(EnsureError::Other(self.where_text()));
            }
            if let Some(t) = st.peers.iter().flat_map(|p| p.transfers.iter()).find(|t| t.id == id && !t.out && t.kind == BlobKind::Original) {
                if t.done > done {
                    done = t.done;
                    moved = Instant::now();
                }
                progress(trf!("원본 받는 중… {0}%", if t.total > 0 { t.done * 100 / t.total } else { 0 }));
            }
            if moved.elapsed() > Duration::from_secs(90) {
                return Err(EnsureError::Other(tr("원본을 받지 못했습니다 (응답 없음)").into()));
            }
        }
    }

    /// The viewer shows the original of entry `id` (a video) now, or nothing
    /// that needs one (`None`): tell the engine, which serves that original
    /// first and keeps the others coming in the background.
    /// The record named is the one `fetch_original` asks for
    /// (`original_source`: for a merged entry the record held here, else the
    /// representative), so the engine's focus and its want are the same id.
    /// Returns that record (also when no engine runs, then nothing is sent).
    pub fn focus_original(&self, id: Option<&str>) -> Option<String> {
        let record = id.map(|id| self.original_source(id));
        self.with_node(|n| n.focus_original(record.clone()));
        record
    }

    /// "원본은 ○○에 있음 · 오프라인": the rule shared with the web app
    /// (`gleanash_sync::where_original`: archives not connected now, else
    /// any other device not connected now).
    pub fn where_text(&self) -> String {
        let online: BTreeSet<String> = self.sync_status().peers.iter().map(|p| p.device.clone()).collect();
        let devs = self.devices();
        let me = devs.iter().find(|d| d.this).map(|d| d.id.clone()).unwrap_or_default();
        let list: Vec<(String, Role)> = devs.iter().map(|d| (d.id.clone(), d.doc.role)).collect();
        let names: Vec<String> = gleanash_sync::where_original(&list, &me, &online)
            .into_iter()
            .filter_map(|id| devs.iter().find(|d| d.id == id))
            .map(|d| if d.doc.name.is_empty() { tr("다른 기기").to_string() } else { d.doc.name.clone() })
            .collect();
        if names.is_empty() {
            // Every other device is connected and none has it: gone everywhere
            // (VERIFY_FINDINGS A15: every archive removed it 30 days after the
            // item was deleted, and a long-offline device's edit brought the
            // item back). Said plainly, not left waiting.
            tr("원본이 어느 기기에도 없습니다. 오래전에 지워진 항목이 다른 기기의 편집으로 되살아났을 수 있습니다").into()
        } else {
            trf!("원본은 {0}에 있음 · 오프라인", names.join(", "))
        }
    }

    /// The `&r=…&m=…` part of this library's pairing link (empty on the build relay).
    pub fn pair_link_extra(&self, lib_relay: &str, build: &str) -> String {
        pairing_link_extra(lib_relay, build, &RoomSecrets::from_dk(&self.dk()).psk)
    }

    /// What the pairing code hands to the new device (§5.2 step 3).
    pub fn pair_bundle(&self, relay: &str) -> Res<Bundle> {
        // The relay a joining device gets is the library's: recorded (D1).
        let _ = self.set_library_relay(relay);
        let k = self.store.keys().map_err(|e| e.to_string())?;
        Ok(Bundle { lib: self.lib_id(), relay: relay.trim().to_string(), salt: k.salt, iter: k.iter, wrapped_dk: k.wrapped_dk, extra: Default::default() })
    }
}

/// Engine notes → the window: status (coalesced), arrived blobs (verified
/// first), blobs no connected device has. Ends when the engine stops.
fn spawn_events(me: Weak<Session>, rx: Receiver<Note>) {
    let _ = std::thread::Builder::new().name("sync-events".into()).spawn(move || loop {
        let mut notes = vec![];
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(n) => {
                notes.push(n);
                std::thread::sleep(Duration::from_millis(40));
                while let Ok(n) = rx.try_recv() {
                    notes.push(n);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(s) = me.upgrade() else { return };
        let mut arrived = vec![];
        for n in &notes {
            match n {
                Note::BlobReady { id, kind } => {
                    lock(&s.live.unavailable).remove(&(id.clone(), *kind == BlobKind::Original));
                    lock(&s.live.waiting_direct).remove(&(id.clone(), *kind == BlobKind::Original));
                    arrived.push((id.clone(), *kind));
                }
                Note::BlobUnavailable { id, kind } => {
                    lock(&s.live.waiting_direct).remove(&(id.clone(), *kind == BlobKind::Original));
                    lock(&s.live.unavailable).insert((id.clone(), *kind == BlobKind::Original));
                }
                Note::BlobWaitingDirect { id, kind } => {
                    if *kind == BlobKind::Original {
                        lock(&s.live.waiting_direct).insert((id.clone(), true));
                    }
                }
                Note::Diverged { device } => eprintln!("sync: DIVERGED from device {device}"),
                Note::DocsArrived { rekeys, admits } => s.docs_arrived(rekeys.clone(), admits.clone()),
                Note::Membership { decision } => s.decided(decision.clone()),
                Note::AdmitWanted { chain } => s.admit_wanted(chain.clone()),
                Note::BaseReady => s.base_ready(),
                Note::Error { text } => eprintln!("sync: {text}"),
                _ => {}
            }
        }
        // Checked by the engine before it was put in place (a copy that does
        // not open is never kept, and fetched again).
        for (id, kind) in arrived {
            if kind == BlobKind::Original {
                s.trim_soon(TRIM_AFTER);
            }
            s.emit(Reply::BlobArrived(id));
        }
        s.trim_when_due();
        // While hidden, only notes publish (no timer wakes the window).
        if !notes.is_empty() || s.live.visible.load(Ordering::Relaxed) {
            s.publish_status(false);
        }
        s.note_device_relay();
        s.watch_relay_outage();
        let due = s.live.linger_due.load(Ordering::Relaxed);
        if due != 0 && gleanash_store::now_ms() >= due {
            s.sync_lingers(); // an old relay's deadline passed
        }
    });
}

#[cfg(test)]
impl Session {
    /// Ask a connected desktop to fetch `url` as item `id` (what the web app does, §7).
    pub fn ask_fetch(&self, url: &str, id: &str) -> Option<u64> {
        lock(&self.live.node).as_ref().map(|(n, _)| n.fetch_url(url, id))
    }
}
