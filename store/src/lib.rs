//! The desktop's local store: one
//! library folder on disk, holding only sealed data, with a
//! [`gleanash_core::Replica`] in memory. The storage engineering is the
//! old server's, carried over:
//!
//! ```text
//! <library>/
//!   keys.json          {salt, iter, wrapped_dk} (+ .bak)
//!   library.json       snapshot: {format, seq, rep: core Snapshot} (+ .bak)
//!   journal.jsonl      append-only units since the snapshot (see `disk.rs`)
//!   frozen/<epoch>.json replicas left behind in key epochs (§13.4,
//!                      `Replica::freeze`), read only
//!   thumbs.pack/.idx   sealed previews, back to back, and their index
//!   boards/<id>.thumb  a mood board's card picture drawn on this computer (sealed; a cache
//!                      of this folder only: not sent to peers, not backed up)
//!   files/ab/<id>.bin  sealed originals, sharded by the first two id letters
//!   files/ab/<id>.bin.bad, <id>.thumb.bad   copies that did not open with the
//!                      item's key, kept until a replacement is stored
//!   graves.json        when blobs of dead records were first seen dead
//!   tmp/               uploads and resumable downloads in progress
//!   lock               held (OS file lock) by the one process that has it open
//! <app data>/devices/<hash>.json   device marker (outside the library)
//! ```
//!
//! Durability:
//! - every change (local commit, applied remote delta or full reconcile,
//!   device-id rotation) is applied in memory and appended to the journal in
//!   one `write`, inside the store lock, before anyone can see it;
//! - the background writer fsyncs every 0.4 s on a duplicated handle outside
//!   the lock (`flush_now` to do it at once), then updates the device marker,
//!   and only then raises the core's durable mark: own dots are never shown
//!   to a peer before they are on disk (§2.5), and the marker is never behind
//!   what was shown (§11);
//! - snapshot + journal swap when the journal outgrows the snapshot;
//! - blobs are written (to `tmp/`, fsync, moved into place or appended to the
//!   pack) before the commit that refers to them; blobs of dead records are
//!   removed only after a grace period (30 days).
//!
//! Threads, no async: the store is `Send + Sync`; share it in an `Arc`.

pub mod backup;
mod disk;
pub mod gens;
pub mod kept;
mod pack;
mod part;
mod range;
pub mod space;

pub use kept::{KeepList, Kept};

pub use disk::{lasting_path, Marker};
pub use part::{part_error, PartError, PartPub, PartReader, PartState};
pub use range::{range_window, RangeClaim, RangeStats, SlotState, RANGE_CAP, RANGE_MAX, RANGE_NEAR};
pub use gleanash_core as core;
pub use gleanash_core::wire::BlobKind;

use disk::{SnapFile, UnitRef};
use gleanash_core::member::carry::{self, Edit};
use gleanash_core::{epoch_device_id, Applied, Delta, Dot, Listing, Op, Record, Replica, VClock};
use pack::Pack;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

pub(crate) use disk::sync_dir;

/// Kind of item records (the only records with blobs).
pub const ITEM: &str = "i";

/// `{salt, iter, wrapped_dk}`: what is needed to unlock the library with its
/// password. Public parameters plus the sealed library key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBundle {
    /// Base key epoch (§13.7: the password wraps the ring of keys up to it;
    /// forward links lead on). 0 omitted: today's bundle.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub e: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub eid: String,
    pub salt: String,
    pub iter: u32,
    pub wrapped_dk: String,
    /// The backup key BK of the base epoch under the same password key as
    /// `wrapped_dk`: `seal(KEK, \"gleanash:bk\", BK)`.
    /// Empty (omitted): none made yet, or not for this base epoch.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wrapped_bk: String,
    /// The same BK under the library key of the base epoch, so a member device
    /// knows it without the password: `seal(DK, "gleanash:bk", BK)`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bk: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Clone)]
pub struct Options {
    /// fsync cadence of the background writer.
    pub fsync_every: Duration,
    /// Run the background writer (tests drive `flush_now` themselves).
    pub background: bool,
    /// Blobs of a dead record are removed this long after it was first seen dead.
    pub grace_ms: u64,
    /// Files in `tmp/` untouched for this long are abandoned.
    pub tmp_ttl_ms: u64,
    pub sweep_every: Duration,
    /// After an open, the background sweep deletes no file of a dead record
    /// until the app says this replica has caught up with another device
    /// ([`Store::caught_up`]) or this long has passed: the grace runs
    /// from when a delete was first seen here, so a device that was off for
    /// longer than the grace would otherwise delete, seconds after it starts,
    /// the files of an item another device brought back meanwhile, before the
    /// sync brings that edit. [`Store::sweep`] called directly is not held.
    pub sweep_hold: Duration,
    /// Wall clock in ms (injectable for tests of the grace period).
    pub clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    pub tomb_cap: usize,
    /// The journal may grow to max(this, snapshot size) before compaction.
    pub snapshot_min: u64,
    /// fsync at all. Only crash tests that model the disk by file contents
    /// turn this off, to run thousands of restarts quickly.
    pub sync: bool,
    /// Tests that model the disk by file contents: called with the path of
    /// the journal and of every file of a partial download when it is
    /// fsynced (whether or not `sync` is on), so the test knows what a power
    /// cut leaves.
    #[doc(hidden)]
    pub on_fsync: Option<Arc<dyn Fn(&Path) + Send + Sync>>,
    /// The value of this computer for the device marker (the Mac: a hash of the hardware UUID and
    /// the library id, called with the library id; iOS: of values made on the device). `None` (default, and Windows): the marker carries no
    /// computer value and none is checked. `Some`, returning `None`: the value could not be read, which
    /// counts as "different" (the id is replaced on every open: the safe side).
    pub host: Option<HostValue>,
}

/// See [`Options::host`].
pub type HostValue = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

impl Options {
    /// The computer value to write into the marker of library `lib`: empty when none is kept or readable.
    fn host_of(&self, lib: &str) -> String {
        self.host.as_ref().and_then(|f| f(lib)).unwrap_or_default()
    }
}

impl Default for Options {
    fn default() -> Options {
        Options {
            fsync_every: Duration::from_millis(400),
            background: true,
            grace_ms: 30 * 24 * 3600 * 1000,
            tmp_ttl_ms: 7 * 24 * 3600 * 1000,
            sweep_every: Duration::from_secs(600),
            sweep_hold: Duration::from_secs(3600),
            clock: Arc::new(now_ms),
            tomb_cap: gleanash_core::DEFAULT_TOMB_CAP,
            snapshot_min: 8 * 1024 * 1024,
            sync: true,
            on_fsync: None,
            host: None,
        }
    }
}

/// How a store starts in a key epoch ([`Store::create_in`]).
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub epoch: u32,
    pub cuts: BTreeMap<u32, VClock>,
    /// Fingerprints of the epochs of the path (`member::path_fps`, G4).
    pub fps: BTreeMap<u32, String>,
    pub log: Vec<Edit>,
}

/// What [`Store::switch_replica`] did.
#[derive(Clone, Debug, Default)]
pub struct Switched {
    /// This device's id now.
    pub device: String,
    /// The replica left was kept frozen (it held the base of its epoch).
    pub froze: bool,
    /// The new epoch's replica came from its frozen one: the id it had there
    /// and its vector (the base and this device's writes of that epoch).
    pub thawed: Option<(String, VClock)>,
}

/// The file of the replica frozen for epoch `id`, under the library folder.
fn frozen_name(id: &str) -> Result<String, Error> {
    if id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(Error::Damaged(format!("not an epoch id: {id:?}")));
    }
    Ok(format!("{id}.json"))
}

/// The plaintexts of one op of [`Store::commit_logged`].
#[derive(Clone, Debug, Default)]
pub struct Plain {
    /// The merged plaintext the op was built on (None: not here).
    pub before: Option<String>,
    /// What a put writes (None for a delete).
    pub after: Option<String>,
    /// Log these entries for the op instead of what `before` / `after` give
    /// (an intent, as the dedupe tidy: `carry::EditOp::Tidy`); empty: none.
    pub instead: Option<Vec<carry::EditOp>>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Core(gleanash_core::Error),
    /// The folder's files contradict each other (not a torn tail, which is
    /// repaired silently).
    Damaged(String),
    /// Another process holds the folder's lock file (another window, app
    /// profile or computer has this library open).
    InUse,
    /// No space left: the change was not applied.
    Full(Full),
    /// The store was opened read-only ([`Store::open_read_only`]).
    ReadOnly,
    /// A new library was being filled here when the program stopped
    /// ([`Store::create_building`]): the folder is no library.
    Unfinished,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::InUse => write!(f, "this library folder is already open in another Gleanash (another window, profile or computer)"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Core(e) => write!(f, "{e}"),
            Error::Damaged(s) => write!(f, "library folder damaged: {s}"),
            Error::Full(x) => write!(f, "no space left on {} (writing the {} needs {} bytes)", x.drive, x.what, x.need),
            Error::ReadOnly => write!(f, "the library is open read-only"),
            Error::Unfinished => write!(f, "a new library was being made in this folder and was not finished: empty the folder and make it again"),
        }
    }
}
impl std::error::Error for Error {}
impl Error {
    /// Out of space: [`Error::Full`], or an I/O error that says so.
    pub fn is_full(&self) -> bool {
        match self {
            Error::Full(_) => true,
            Error::Io(e) => space::is_full(e),
            _ => false,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::Io(e)
    }
}
impl From<gleanash_core::Error> for Error {
    fn from(e: gleanash_core::Error) -> Error {
        Error::Core(e)
    }
}

/// What happened, for the user interface and the peer connections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A local commit wrote these records.
    Committed { ids: Vec<String> },
    /// A remote delta or full reconcile changed these records.
    Applied { ids: Vec<String> },
    /// Own dots up to `counter` are on disk and may be sent (deltas, acks).
    Durable { device: String, counter: u64 },
    /// The store continues under a new device id (update the HLC clock).
    Rotated { device: String },
}

/// What a hello / ack advertises (§4.4): only durable own dots, and the
/// checksum only when it covers nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub lib: String,
    pub device: String,
    pub v: VClock,
    pub h: VClock,
    pub digest: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub journal_bytes: u64,
    pub snapshot_bytes: u64,
    pub previews: usize,
    pub pack_bytes: u64,
    pub pack_unused: u64,
    pub originals: usize,
    /// Last write or fsync error (the writer keeps retrying).
    pub last_error: Option<String>,
    /// Out of space ([`Store::full`]).
    pub full: Option<Full>,
    /// Opened read-only.
    pub read_only: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Blobs removed (their records dead for longer than the grace period).
    pub blobs: Vec<String>,
    pub tmp_files: usize,
}

/// In a folder from before its first write until the new library in it is whole
/// ([`Store::create_building`]).
pub const BUILDING: &str = "building.json";

/// Ids are made by the apps: lowercase letters and digits only, so they are
/// always safe as file names.
pub fn valid_id(id: &str) -> bool {
    (4..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// A fresh random id (devices, records, uploads).
pub fn new_id() -> String {
    const ALPHA: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut buf = [0u8; 14];
    if getrandom::fill(&mut buf).is_err() {
        let t = now_ms() ^ ((std::process::id() as u64) << 20) ^ (Instant::now().elapsed().as_nanos() as u64);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (t >> ((i % 8) * 8)) as u8 ^ (i as u8).wrapping_mul(37);
        }
    }
    buf.iter().map(|b| ALPHA[(*b as usize) % ALPHA.len()] as char).collect()
}

/// Where a sealed original lives: `files/<first two id letters>/<id>.bin`.
pub fn original_path(dir: &Path, id: &str) -> PathBuf {
    let shard = id.get(..2).unwrap_or("__");
    dir.join("files").join(shard).join(format!("{id}.bin"))
}

fn board_thumb_path(dir: &Path, id: &str) -> PathBuf {
    dir.join("boards").join(format!("{id}.thumb"))
}

fn bad_input(s: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, s.to_string())
}

struct State {
    rep: Replica,
    /// The own-edit log (§13.4): written with the commits that made it.
    log: Vec<Edit>,
    /// Its length after the last compaction.
    log_compacted: usize,
    /// Last journal unit (written or pending).
    seq: u64,
    /// Encoded units not yet written (a write failed; retried).
    pending: Vec<u8>,
    journal: Option<File>,
    /// Length of the journal file holding every written unit.
    journal_bytes: u64,
    /// Units were written since the last fsync.
    unsynced: bool,
    snapshot_bytes: u64,
    /// Last marker written: (device, counter).
    marker: (String, u64),
    last_error: Option<String>,
    /// Closed ([`Store::shut`]): nothing more is written, so the marker may
    /// say "closed cleanly".
    closed: bool,
    /// Put down with a clean marker, but still open ([`Store::rest`]): the first change takes the marker
    /// back before anything of it is written ([`Inner::leave_rest`]).
    resting: bool,
    /// The last journal write failed for lack of space:
    /// no new change is applied until the pending
    /// unit is written ([`State::writable`]).
    full: Option<Full>,
    /// Opened read-only ([`Store::open_read_only`]): nothing is ever written.
    read_only: bool,
    /// "Recently deleted" (`kept.rs`): rebuilt by the journal's replay.
    kept: KeepList,
}

impl State {
    /// Append pending units to the journal in one write. A failed write is
    /// cut off again so the next attempt starts on a clean line.
    fn write_pending(&mut self, dir: &Path) -> std::io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let res = (|| -> std::io::Result<()> {
            if self.journal.is_none() {
                let path = dir.join("journal.jsonl");
                if std::fs::metadata(&path).map_or(0, |m| m.len()) != self.journal_bytes {
                    // (An append-only handle may not truncate on Windows.)
                    OpenOptions::new().create(true).write(true).truncate(false).open(&path)?.set_len(self.journal_bytes)?;
                }
                self.journal = Some(OpenOptions::new().create(true).append(true).open(&path)?);
            }
            space::write_all(self.journal.as_mut().unwrap(), &dir.join("journal.jsonl"), &self.pending)
        })();
        match res {
            Ok(()) => {
                self.journal_bytes += self.pending.len() as u64;
                self.pending.clear();
                self.unsynced = true;
                self.full = None;
                Ok(())
            }
            Err(e) => {
                self.journal = None;
                self.last_error = Some(format!("journal write: {e}"));
                if space::is_full(&e) {
                    self.full = Some(Full::at(dir, "journal", self.pending.len() as u64));
                }
                Err(e)
            }
        }
    }

    /// May a new change be applied? Not while a unit is waiting to be
    /// written (at most one change is ever only in memory: the one whose
    /// write failed); its write is retried first. Never when read-only.
    fn writable(&mut self, dir: &Path) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if self.pending.is_empty() {
            return Ok(());
        }
        match self.write_pending(dir) {
            Ok(()) => Ok(()),
            Err(e) if space::is_full(&e) => Err(Error::Full(self.full.clone().unwrap_or_else(|| Full::at(dir, "journal", self.pending.len() as u64)))),
            Err(e) => Err(e.into()),
        }
    }
}

/// "No space": where, for what, how much.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Full {
    /// The drive (`C:`) or folder.
    pub drive: String,
    /// What was being written: `journal`, `snapshot`, `preview`,
    /// `original`, `download`, `backup`.
    pub what: String,
    /// Bytes the failed write needed.
    pub need: u64,
    /// Free bytes on the drive when it failed, if known.
    pub free: Option<u64>,
    /// When (ms).
    pub at: u64,
}

impl Full {
    pub fn at(dir: &Path, what: &str, need: u64) -> Full {
        Full { drive: space::drive_of(dir), what: what.into(), need, free: space::free_bytes(dir), at: now_ms() }
    }
}

struct Inner {
    dir: PathBuf,
    path_key: String,
    app_data: PathBuf,
    opts: Options,
    st: Mutex<State>,
    pack: Pack,
    originals: Mutex<HashSet<String>>,
    graves: Mutex<BTreeMap<String, u64>>,
    /// One flush / compaction / sweep at a time (taken before `st`, never inside it).
    writer: Mutex<()>,
    /// Commits and applied remote data take it shared (before `st`); an
    /// issuer of a rekey holds it alone from its cut to the epoch switch
    /// ([`Store::hold_writes`]).
    gate: RwLock<()>,
    wake: (Mutex<bool>, Condvar),
    stop: AtomicBool,
    crashed: AtomicBool,
    /// [`Store::caught_up`] was called since the open ([`Options::sweep_hold`]).
    caught_up: AtomicBool,
    opened_at: Instant,
    /// The folder's `lock` file, held while the store is open.
    _lock: File,
    /// Its entry in [`OPEN_HERE`] (dropped after the lock: never "locked, not by us").
    _held: Held,
    watchers: Mutex<Vec<Sender<Event>>>,
    /// Versions the checksum repair took back into this replica, with the
    /// local time ([`Store::revived`]). Cleared when the replica is
    /// replaced.
    revived: Mutex<carry::Revived>,
    /// A blob write (preview, original, download) failed for lack of space:
    /// receiving waits until there is room again ([`Store::space_ok`]).
    blob_full: Mutex<Option<Full>>,
    /// Downloads of originals in progress that publish what may be read
    /// ([`Store::publish_part`]), by item id.
    parts: Mutex<HashMap<String, Arc<PartPub>>>,
    /// Source of [`PartState::generation`] numbers (never reused).
    part_gen: Arc<AtomicU64>,
}

/// The hold of [`Store::hold_writes`].
pub type WriteHold<'a> = RwLockWriteGuard<'a, ()>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Inner {
    fn gate_shared(&self) -> RwLockReadGuard<'_, ()> {
        self.gate.read().unwrap_or_else(|e| e.into_inner())
    }
    fn st(&self) -> MutexGuard<'_, State> {
        lock(&self.st)
    }

    fn emit(&self, e: Event) {
        lock(&self.watchers).retain(|w| w.send(e.clone()).is_ok());
    }

    fn blob_full(&self, f: Full) {
        *lock(&self.blob_full) = Some(f);
    }

    /// The outcome of a blob write: a full disk is remembered, a success
    /// clears it.
    fn blob_result<T>(&self, what: &str, need: u64, r: std::io::Result<T>) -> std::io::Result<T> {
        match &r {
            Ok(_) => *lock(&self.blob_full) = None,
            Err(e) if space::is_full(e) => self.blob_full(Full::at(&self.dir, what, need)),
            Err(_) => {}
        }
        r
    }

    fn fsync(&self, f: &File) -> std::io::Result<()> {
        if self.opts.sync {
            f.sync_data()
        } else {
            Ok(())
        }
    }

    /// Make a small file durable (its contents, by path).
    fn fsync_path(&self, p: &Path) -> std::io::Result<()> {
        if self.opts.sync {
            OpenOptions::new().write(true).open(p)?.sync_all()?;
        }
        self.fsynced(p);
        Ok(())
    }

    fn fsynced(&self, p: &Path) {
        if let Some(h) = &self.opts.on_fsync {
            h(p);
        }
    }

    /// Journal one unit (the change is already applied in memory). A write
    /// error leaves it pending for the writer; it is then not durable, so
    /// nothing of it is exposed.
    fn append(&self, st: &mut State, u: &UnitRef) {
        let at = (self.opts.clock)();
        let bytes = disk::encode_at(st.seq + 1, at, u);
        self.append_encoded(st, bytes, at);
    }

    /// [`Inner::append`] of a unit encoded beforehand (as unit `st.seq + 1`,
    /// applied at `at`). The records the change killed go to "recently
    /// deleted" with the unit's time, as a replay of the unit does.
    fn append_encoded(&self, st: &mut State, bytes: Vec<u8>, at: u64) {
        st.seq += 1;
        st.pending.extend_from_slice(&bytes);
        let deaths = st.rep.take_deaths();
        st.kept.capture(deaths, at);
        let _ = st.write_pending(&self.dir);
    }

    /// Make everything written durable, then the marker, then the durable
    /// mark, in that order (§2.5, §11).
    fn flush(&self) -> Result<(), Error> {
        let _w = lock(&self.writer);
        self.flush_locked()
    }

    fn ro(&self) -> bool {
        self.st().read_only
    }

    fn sweep_released(&self) -> bool {
        self.caught_up.load(Ordering::SeqCst) || self.opened_at.elapsed() >= self.opts.sweep_hold
    }

    fn ro_check(&self) -> std::io::Result<()> {
        if self.ro() {
            return Err(std::io::Error::new(std::io::ErrorKind::ReadOnlyFilesystem, "the library is open read-only"));
        }
        Ok(())
    }

    fn flush_locked(&self) -> Result<(), Error> {
        if self.ro() {
            return Ok(()); // nothing was written: nothing to make durable or expose
        }
        self.pack.sync();
        let (dev, counter, v) = self.sync_journal()?;
        self.expose(&dev, counter, &v)
    }

    /// Step 1: fsync the journal outside the lock. Returns the device and
    /// counter that are durable now.
    fn sync_journal(&self) -> Result<(String, u64, VClock), Error> {
        let (handle, dev, counter, v) = {
            let mut st = self.st();
            st.write_pending(&self.dir)?;
            let h = if st.unsynced {
                match st.journal.as_ref().map(|f| f.try_clone()) {
                    Some(Ok(h)) => Some(h),
                    Some(Err(e)) => return Err(e.into()),
                    None => return Err(std::io::Error::other("journal not open").into()),
                }
            } else {
                None
            };
            st.unsynced = false;
            (h, st.rep.device().to_string(), st.rep.counter(), st.rep.vector().clone())
        };
        if let Some(f) = handle {
            if let Err(e) = space::check_fsync(&self.dir).and_then(|_| self.fsync(&f)) {
                let mut st = self.st();
                st.unsynced = true;
                st.last_error = Some(format!("fsync: {e}"));
                return Err(e.into());
            }
            self.fsynced(&self.dir.join("journal.jsonl"));
        }
        Ok((dev, counter, v))
    }

    /// Steps 2 and 3: the marker, then the durable mark.
    fn expose(&self, dev: &str, counter: u64, v: &VClock) -> Result<(), Error> {
        let (lib, need) = {
            let st = self.st();
            (st.rep.lib_id().to_string(), st.marker != (dev.to_string(), counter))
        };
        if need {
            let host = self.opts.host_of(&lib);
            let m = Marker { path: self.path_key.clone(), lib, device: dev.into(), counter, clean: false, host };
            if let Err(e) = disk::write_marker(&self.app_data, &m, self.opts.sync) {
                self.st().last_error = Some(format!("device marker: {e}"));
                return Err(e.into());
            }
            self.st().marker = (dev.into(), counter);
        }
        let raised = {
            let mut st = self.st();
            let before = st.rep.hello_vector();
            let same = st.rep.device() == dev;
            if same {
                st.rep.mark_durable_v(counter, v);
            }
            let up = same && st.rep.hello_vector() != before;
            if up {
                st.rep.mark_durable(counter);
            }
            st.last_error = None;
            up
        };
        if raised {
            self.emit(Event::Durable { device: dev.into(), counter });
        }
        Ok(())
    }

    /// The store, refusing once closed (nothing may be written after the
    /// clean marker).
    fn st_open(&self) -> Result<MutexGuard<'_, State>, Error> {
        let mut st = self.st();
        if st.read_only {
            return Err(Error::ReadOnly);
        }
        if st.closed {
            return Err(std::io::Error::other("the library was closed").into());
        }
        if st.resting {
            self.leave_rest(&mut st)?;
        }
        Ok(st)
    }

    /// The first change after [`Store::rest`]: the marker says "not closed cleanly" again, durably, before
    /// anything is written, as the open of a cleanly closed folder does (Identity.lean `openKeep`). When it
    /// cannot be written, the change is refused.
    fn leave_rest(&self, st: &mut State) -> Result<(), Error> {
        let (device, counter) = st.marker.clone();
        let m = Marker { path: self.path_key.clone(), lib: st.rep.lib_id().into(), device, counter, clean: false, host: self.opts.host_of(st.rep.lib_id()) };
        disk::write_marker(&self.app_data, &m, self.opts.sync)?;
        st.resting = false;
        Ok(())
    }

    /// [`Inner::st_open`] for applying a change: refused (nothing applied)
    /// while an earlier unit still waits to be written (no space).
    fn st_write(&self) -> Result<MutexGuard<'_, State>, Error> {
        let mut st = self.st_open()?;
        st.writable(&self.dir)?;
        Ok(st)
    }

    /// A clean close (Identity.lean `close`): no more writes, everything
    /// flushed, then the marker with `clean` (device, counter). Only if the
    /// flush left nothing unsynced; otherwise the next open takes a new id.
    fn close_clean(&self) -> Result<(), Error> {
        if self.ro() {
            return Ok(());
        }
        let _w = lock(&self.writer);
        self.st().closed = true;
        self.flush_locked()?;
        let st = self.st();
        if !st.pending.is_empty() || st.unsynced {
            return Err(std::io::Error::other("unflushed changes at close").into());
        }
        let host = self.opts.host_of(st.rep.lib_id());
        let m = Marker { path: self.path_key.clone(), lib: st.rep.lib_id().into(), device: st.rep.device().into(), counter: st.rep.counter(), clean: true, host };
        disk::write_marker(&self.app_data, &m, self.opts.sync)?;
        Ok(())
    }

    /// [`Store::rest`]. The marker is written under the store's lock, from a moment with nothing left to
    /// flush: no change can come between what was made durable and the mark that says so.
    fn rest(&self) -> Result<(), Error> {
        if self.ro() {
            return Ok(());
        }
        let _w = lock(&self.writer);
        for _ in 0..5 {
            self.flush_locked()?;
            let mut st = self.st();
            if st.closed || st.resting {
                return Ok(());
            }
            let now = (st.rep.device().to_string(), st.rep.counter());
            if !st.pending.is_empty() || st.unsynced || st.marker != now {
                continue; // a change came in while flushing
            }
            let host = self.opts.host_of(st.rep.lib_id());
            let m = Marker { path: self.path_key.clone(), lib: st.rep.lib_id().into(), device: now.0, counter: now.1, clean: true, host };
            // Set first: a write that fails half way may have left the clean mark on the disk, and the next
            // change must then take it back all the same.
            st.resting = true;
            disk::write_marker(&self.app_data, &m, self.opts.sync)?;
            return Ok(());
        }
        Err(std::io::Error::other("changes kept coming in").into())
    }

    fn snapshot_due(&self) -> bool {
        let st = self.st();
        st.journal_bytes > self.opts.snapshot_min.max(st.snapshot_bytes)
    }

    /// Snapshot contents at the current unit, and the journal length that
    /// holds every unit up to it.
    fn snapshot_parts(&self) -> Result<(Vec<u8>, u64), Error> {
        let now = (self.opts.clock)();
        let snap = {
            let mut st = self.st();
            st.write_pending(&self.dir)?;
            let st = &mut *st;
            let rep = &st.rep;
            st.kept.prune(now, self.opts.grace_ms, |id| rep.record(id).is_some_and(|r| r.is_live()));
            // Shares the records (cheap): commits may go on while it is written out.
            (st.rep.snapshot_shared(), st.seq, st.journal_bytes, st.rep.epoch(), st.rep.cuts().clone(), st.rep.fps().clone(), st.log.clone(), st.kept.to_vec())
        };
        let (snap, seq, jlen, epoch, cuts, fps, log, kept) = (snap.0, snap.1, snap.2, snap.3, snap.4, snap.5, snap.6, snap.7);
        let bytes = serde_json::to_vec(&disk::SnapOut { format: disk::FORMAT, seq, rep: &snap, epoch, cuts: &cuts, fps: &fps, log: &log, kept: &kept }).map_err(std::io::Error::other)?;
        drop(snap);
        Ok((bytes, jlen))
    }

    /// After a snapshot holding the journal's first `jlen` bytes is safely on
    /// disk: replace the journal with one holding only what came after
    /// (atomic rename; at every instant snapshot + journal give everything).
    fn swap_journal(&self, jlen: u64, snap_len: u64) -> Result<(), Error> {
        let mut st = self.st();
        st.write_pending(&self.dir)?;
        let path = self.dir.join("journal.jsonl");
        let mut tail = vec![];
        if st.journal_bytes > jlen {
            let mut f = File::open(&path)?;
            f.seek(SeekFrom::Start(jlen))?;
            f.take(st.journal_bytes - jlen).read_to_end(&mut tail)?;
        }
        let tmp = self.dir.join("journal.jsonl.tmp");
        let res = (|| -> std::io::Result<()> {
            let mut f = File::create(&tmp)?;
            space::write_all(&mut f, &tmp, &tail)?;
            space::check_fsync(&tmp)?;
            self.fsync(&f)
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        st.journal = None;
        disk::rename(&tmp, &path)?;
        if self.opts.sync {
            sync_dir(&self.dir);
        }
        st.journal_bytes = tail.len() as u64;
        st.snapshot_bytes = snap_len;
        st.unsynced = false;
        Ok(())
    }

    fn compact_locked(&self) -> Result<(), Error> {
        self.ro_check()?;
        let (bytes, jlen) = self.snapshot_parts()?;
        disk::write_atomic(&self.dir, "library.json", &bytes, true, self.opts.sync)?;
        self.swap_journal(jlen, bytes.len() as u64)
    }

    fn place_original(&self, tmp: &Path, id: &str) -> std::io::Result<()> {
        let dest = original_path(&self.dir, id);
        if let Some(parent) = dest.parent() {
            if !parent.exists() {
                std::fs::create_dir_all(parent)?;
                if self.opts.sync {
                    sync_dir(&self.dir.join("files"));
                }
            }
        }
        disk::rename(tmp, &dest)?;
        if self.opts.sync {
            if let Some(parent) = dest.parent() {
                sync_dir(parent);
            }
        }
        lock(&self.originals).insert(id.to_string());
        // A replacement is in place: the quarantined copy may go (A3).
        let _ = std::fs::remove_file(quarantine_path(&self.dir, id, BlobKind::Original));
        Ok(())
    }

    /// Records that came back to life lose their grave at once
    /// (VERIFY_FINDINGS A14; BlobsGrace.lean `f7_continuous`, the old rule's run `f7_between_kept`): the grace
    /// period runs from the last time a record was seen alive, not from the
    /// first sweep that saw it dead.
    fn clear_graves(&self, ids: &[String]) {
        let cand: Vec<String> = {
            let g = lock(&self.graves);
            if g.is_empty() {
                return;
            }
            ids.iter().filter(|i| g.contains_key(*i)).cloned().collect()
        };
        if cand.is_empty() {
            return;
        }
        let st = self.st();
        let mut g = lock(&self.graves);
        let mut changed = false;
        for id in cand {
            if st.rep.record(&id).is_some_and(|r| r.is_live()) {
                changed |= g.remove(&id).is_some();
            }
        }
        drop(st);
        if changed {
            if let Err(e) = disk::write_atomic(&self.dir, "graves.json", &serde_json::to_vec(&*g).unwrap_or_default(), false, self.opts.sync) {
                eprintln!("store: graves: {e}");
            }
        }
    }

    /// `expire`: delete the files of records dead past the grace (else the
    /// graves are only kept up to date, and `tmp/` cleaned).
    fn sweep(&self, expire: bool) -> std::io::Result<Swept> {
        self.ro_check()?;
        let _w = lock(&self.writer);
        let now = (self.opts.clock)();
        let mut out = Swept::default();
        // Judge deadness on the durable state (VERIFY_FINDINGS A10,
        // Durable.lean `file_before_record`): flush, and keep the store locked
        // from a moment with nothing unsynced until the files are gone, so no
        // revival can be applied in between and no unfsynced delete is seen.
        // (Otherwise: revived, deleted again, unfsynced, the file removed, a
        // power cut brings the live record back without its file.)
        let mut st = None;
        for _ in 0..3 {
            self.flush_locked().map_err(|e| std::io::Error::other(e.to_string()))?;
            let g = self.st();
            if g.pending.is_empty() && !g.unsynced {
                st = Some(g);
                break;
            }
        }
        let Some(st) = st else { return Ok(out) }; // busy: next time
        let mut ids: BTreeSet<String> = lock(&self.originals).iter().cloned().collect();
        ids.extend(self.pack.ids());
        if let Ok(rd) = std::fs::read_dir(self.dir.join("boards")) {
            ids.extend(rd.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".thumb")).filter(|id| valid_id(id)).map(str::to_string)));
        }
        let dead: BTreeSet<String> = ids.iter().filter(|id| st.rep.record(id).map_or(true, |r| !r.is_live())).cloned().collect();
        let expired: Vec<String> = {
            let mut g = lock(&self.graves);
            let before = g.clone();
            g.retain(|id, _| dead.contains(id));
            for id in &dead {
                g.entry(id.clone()).or_insert(now);
            }
            let expired: Vec<String> = if expire { g.iter().filter(|(_, t)| now.saturating_sub(**t) >= self.opts.grace_ms).map(|(id, _)| id.clone()).collect() } else { vec![] };
            if *g != before || !expired.is_empty() {
                let mut keep = g.clone();
                for id in &expired {
                    keep.remove(id);
                }
                disk::write_atomic(&self.dir, "graves.json", &serde_json::to_vec(&keep).unwrap_or_default(), false, self.opts.sync)?;
                *g = keep;
            }
            expired
        };
        for id in expired {
            let _ = std::fs::remove_file(original_path(&self.dir, &id));
            let _ = std::fs::remove_file(quarantine_path(&self.dir, &id, BlobKind::Original));
            let _ = std::fs::remove_file(quarantine_path(&self.dir, &id, BlobKind::Thumb));
            let _ = std::fs::remove_file(board_thumb_path(&self.dir, &id));
            lock(&self.originals).remove(&id);
            self.pack.remove(&id);
            out.blobs.push(id);
        }
        drop(st);
        self.pack.sync();
        if let Ok(rd) = std::fs::read_dir(self.dir.join("tmp")) {
            for e in rd.flatten() {
                let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| now.saturating_sub(d.as_millis() as u64));
                if age.map_or(true, |a| a >= self.opts.tmp_ttl_ms) && std::fs::remove_file(e.path()).is_ok() {
                    out.tmp_files += 1;
                }
            }
        }
        Ok(out)
    }
}

/// A library folder opened for reading and writing.
pub struct Store {
    inner: Arc<Inner>,
    thread: Option<std::thread::JoinHandle<()>>,
    rotated_from: Option<String>,
}

impl Store {
    /// Make a new library in an empty (or missing) folder.
    pub fn create(dir: &Path, app_data: &Path, lib_id: &str, keys: &KeyBundle, opts: Options) -> Result<Store, Error> {
        Store::create_in(dir, app_data, lib_id, keys, opts, Start::default())
    }

    /// [`Store::create`] in a key epoch (§13.4, following a rekey): a fresh
    /// replica under a new id of that epoch, the epoch's cuts, and the own-edit
    /// log carried over (replayed onto the base once it is here).
    pub fn create_in(dir: &Path, app_data: &Path, lib_id: &str, keys: &KeyBundle, opts: Options, start: Start) -> Result<Store, Error> {
        Store::create_at(dir, app_data, lib_id, keys, opts, start, false)
    }

    /// [`Store::create`] for a library that is filled before it may be used
    /// (a new library made from a backup or from another library): the folder
    /// carries the mark [`BUILDING`] from before anything else is written
    /// until [`Store::finish_building`], and every other open refuses it
    /// ([`Error::Unfinished`]). A stop at any point leaves a folder that is no
    /// library, not a half one.
    pub fn create_building(dir: &Path, app_data: &Path, lib_id: &str, keys: &KeyBundle, opts: Options) -> Result<Store, Error> {
        Store::create_at(dir, app_data, lib_id, keys, opts, Start::default(), true)
    }

    fn create_at(dir: &Path, app_data: &Path, lib_id: &str, keys: &KeyBundle, opts: Options, start: Start, building: bool) -> Result<Store, Error> {
        if dir.join("library.json").exists() {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "this folder already holds a library").into());
        }
        std::fs::create_dir_all(dir)?;
        if building {
            disk::write_atomic(dir, BUILDING, lib_id.as_bytes(), false, opts.sync)?;
            sync_dir(dir);
        }
        disk::write_atomic(dir, "keys.json", &serde_json::to_vec(keys).unwrap_or_default(), true, opts.sync)?;
        let rep = Replica::new(lib_id, epoch_device_id(&new_id(), start.epoch, start.fps.get(&start.epoch).map_or("", String::as_str)));
        let snap = SnapFile { format: disk::FORMAT, seq: 0, rep: rep.snapshot(), epoch: start.epoch, cuts: start.cuts, fps: start.fps, log: start.log, kept: vec![] };
        let _ = std::fs::remove_file(dir.join("journal.jsonl"));
        disk::write_atomic(dir, "library.json", &serde_json::to_vec(&snap).map_err(std::io::Error::other)?, false, opts.sync)?;
        let m = Marker { path: disk::path_key(dir), lib: lib_id.into(), device: rep.device().into(), counter: 0, clean: true, host: opts.host_of(lib_id) };
        disk::write_marker(app_data, &m, opts.sync)?;
        Store::open_at(dir, app_data, opts, building)
    }

    /// The new library is whole (everything it holds is written and flushed):
    /// take the mark off, and the folder opens as a library from now on.
    pub fn finish_building(&self) -> Result<(), Error> {
        self.flush_now()?;
        for d in [self.dir().join("files"), self.dir().to_path_buf()] {
            sync_dir(&d);
        }
        match std::fs::remove_file(self.dir().join(BUILDING)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        sync_dir(self.dir());
        Ok(())
    }

    /// Open a library folder: snapshot, journal replay (a torn tail is cut
    /// off), fsync of what was read, device marker check (§11: a copied or
    /// restored folder continues under a new device id), previews, originals.
    pub fn open(dir: &Path, app_data: &Path, opts: Options) -> Result<Store, Error> {
        Store::open_at(dir, app_data, opts, false)
    }

    fn open_at(dir: &Path, app_data: &Path, opts: Options, building: bool) -> Result<Store, Error> {
        if !building && dir.join(BUILDING).exists() {
            return Err(Error::Unfinished);
        }
        if !dir.join("library.json").exists() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no library in this folder").into());
        }
        // One process per folder (VERIFY_FINDINGS D8): two writers would
        // interleave the journal. The OS releases the lock when the process
        // ends, killed or not.
        // A store of this process that is still being let go of (a thread
        // finishing its last step with it) is waited for, briefly.
        let lock_file = OpenOptions::new().create(true).read(true).write(true).truncate(false).open(dir.join("lock"))?;
        let path_key = disk::path_key(dir);
        let since = Instant::now();
        loop {
            match lock_file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if lock(&OPEN_HERE).contains(&path_key) && since.elapsed() < Duration::from_secs(10) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(std::fs::TryLockError::WouldBlock) => return Err(Error::InUse),
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        let held = Held::new(path_key.clone());
        std::fs::create_dir_all(dir.join("files"))?;
        std::fs::create_dir_all(dir.join("tmp"))?;
        // Uploads of a previous run were never committed; downloads may resume.
        if let Ok(rd) = std::fs::read_dir(dir.join("tmp")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("up-") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let Loaded { rep, log, kept, seq, snap_len, valid_end, jlen } = load(dir, &opts)?;
        let jpath = dir.join("journal.jsonl");
        if valid_end < jlen {
            eprintln!("journal: dropping {} bytes of an unfinished change (power cut while writing)", jlen - valid_end);
            let f = OpenOptions::new().write(true).open(&jpath)?;
            f.set_len(valid_end)?;
            if opts.sync {
                f.sync_all()?;
            }
        }
        let journal = OpenOptions::new().create(true).append(true).open(&jpath)?;
        // What was read may still be only in the OS cache (the last run was
        // killed): make it durable before any of it is shown to a peer.
        if opts.sync {
            journal.sync_all()?;
        }
        let mut st = State {
            rep,
            log,
            log_compacted: 0,
            seq,
            pending: vec![],
            journal: Some(journal),
            journal_bytes: valid_end,
            unsynced: false,
            snapshot_bytes: snap_len,
            marker: (String::new(), 0),
            last_error: None,
            closed: false,
            resting: false,
            full: None,
            read_only: false,
            kept,
        };
        let marker = disk::read_marker(app_data, &path_key, st.rep.lib_id());
        // `cleanRule` (Identity.lean `u1_clean`): keep the id only if the last
        // session here closed cleanly. After a kill or power cut, always a new id.
        // A marker of another computer (or of none that can be told) is no marker: the store was
        // moved here with its user folder, or the value cannot be read. Only where the platform keeps one.
        let host = opts.host_of(st.rep.lib_id());
        let host_ok = opts.host.is_none() || marker.as_ref().is_some_and(|m| !host.is_empty() && m.host == host);
        let same = marker.as_ref().is_some_and(|m| m.clean && m.device == st.rep.device() && st.rep.counter() >= m.counter)
            && host_ok
            // (a crash between moving to a key epoch and taking an id of it)
            && gleanash_core::id_label(st.rep.device()) == st.rep.label();
        let mut rotated_from = None;
        if !same {
            let old = st.rep.device().to_string();
            let new = st.rep.epoch_id_for(&new_id());
            st.rep.rotate(new.clone())?;
            st.seq += 1;
            st.pending = disk::encode(st.seq, &UnitRef::Rotate { dev: &new });
            st.write_pending(dir)?;
            if opts.sync {
                st.journal.as_ref().unwrap().sync_data()?;
            }
            st.unsynced = false;
            rotated_from = Some(old);
        }
        let m = Marker { path: path_key.clone(), lib: st.rep.lib_id().into(), device: st.rep.device().into(), counter: st.rep.counter(), clean: false, host };
        disk::write_marker(app_data, &m, opts.sync)?;
        st.marker = (m.device, m.counter);
        st.rep.set_gated(true);
        st.rep.track_durable_vector(); // A1: hello and ack show only fsynced dots, any device's
        let graves: BTreeMap<String, u64> = std::fs::read(dir.join("graves.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let now = (opts.clock)();
        // No preview is dropped at open: a record dead past its grace here may
        // have come back on another device while this one was off, and that
        // edit has not arrived yet (A14). The sweep drops it once the
        // replica caught up ([`Options::sweep_hold`]).
        let pack = Pack::open(dir, |_| true)?;
        let originals = list_originals(dir);
        let inner = Arc::new(Inner {
            dir: dir.to_path_buf(),
            path_key,
            app_data: app_data.to_path_buf(),
            opts: opts.clone(),
            st: Mutex::new(st),
            pack,
            originals: Mutex::new(originals),
            graves: Mutex::new(graves),
            writer: Mutex::new(()),
            gate: RwLock::new(()),
            wake: (Mutex::new(false), Condvar::new()),
            stop: AtomicBool::new(false),
            crashed: AtomicBool::new(false),
            caught_up: AtomicBool::new(false),
            opened_at: Instant::now(),
            _lock: lock_file,
            _held: held,
            watchers: Mutex::new(vec![]),
            revived: Mutex::new(carry::Revived::default()),
            blob_full: Mutex::new(None),
            parts: Mutex::new(HashMap::new()),
            part_gen: Arc::new(AtomicU64::new(0)),
        });
        let thread = opts.background.then(|| {
            let inner = inner.clone();
            std::thread::Builder::new().name("store-writer".into()).spawn(move || writer_loop(inner)).expect("writer thread")
        });
        Ok(Store { inner, thread, rotated_from })
    }

    /// Open a library folder for reading only:
    /// a backup being checked, or a library whose open could not
    /// write (no space). Nothing is written, not even the device marker or
    /// a torn journal tail's cut (it is ignored in memory), so the device-id
    /// rule (U3) does not see this open at all. Every write is refused with
    /// [`Error::ReadOnly`]. Holds the folder's lock if it can take it
    /// (another process with it open: [`Error::InUse`]); a folder it cannot
    /// even create the lock file in (read-only media) is opened without.
    pub fn open_read_only(dir: &Path, opts: Options) -> Result<Store, Error> {
        if dir.join(BUILDING).exists() {
            return Err(Error::Unfinished);
        }
        if !dir.join("library.json").exists() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no library in this folder").into());
        }
        let lock_path = dir.join("lock");
        let lock_file = match OpenOptions::new().read(true).open(&lock_path) {
            Ok(f) => f,
            Err(_) => File::open(dir.join("library.json"))?, // no lock file: nobody has it open
        };
        let path_key = disk::path_key(dir);
        if lock_path.exists() {
            match lock_file.try_lock_shared() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) if !lock(&OPEN_HERE).contains(&path_key) => return Err(Error::InUse),
                Err(std::fs::TryLockError::WouldBlock) => {} // this process: a failed open being let go of
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        let Loaded { mut rep, log, kept, seq, snap_len, valid_end, .. } = load(dir, &opts)?;
        rep.set_gated(false);
        let st = State {
            rep,
            log,
            log_compacted: 0,
            seq,
            pending: vec![],
            journal: None,
            journal_bytes: valid_end,
            unsynced: false,
            snapshot_bytes: snap_len,
            marker: (String::new(), 0),
            last_error: None,
            closed: true,
            resting: false,
            full: None,
            read_only: true,
            kept,
        };
        let pack = Pack::open_read_only(dir)?;
        let originals = list_originals(dir);
        let inner = Arc::new(Inner {
            dir: dir.to_path_buf(),
            path_key: path_key.clone(),
            app_data: PathBuf::new(),
            opts: Options { background: false, ..opts },
            st: Mutex::new(st),
            pack,
            originals: Mutex::new(originals),
            graves: Mutex::new(BTreeMap::new()),
            writer: Mutex::new(()),
            gate: RwLock::new(()),
            wake: (Mutex::new(false), Condvar::new()),
            stop: AtomicBool::new(true),
            crashed: AtomicBool::new(false),
            caught_up: AtomicBool::new(false),
            opened_at: Instant::now(),
            _lock: lock_file,
            _held: Held::shared(path_key),
            watchers: Mutex::new(vec![]),
            revived: Mutex::new(carry::Revived::default()),
            blob_full: Mutex::new(None),
            parts: Mutex::new(HashMap::new()),
            part_gen: Arc::new(AtomicU64::new(0)),
        });
        Ok(Store { inner, thread: None, rotated_from: None })
    }

    /// Opened with [`Store::open_read_only`].
    pub fn is_read_only(&self) -> bool {
        self.inner.st().read_only
    }

    // ---------------------------------------------------------------- reading

    /// Read the replica (for `merge::view`, listings of ids …) under the lock.
    pub fn with<R>(&self, f: impl FnOnce(&Replica) -> R) -> R {
        f(&self.inner.st().rep)
    }
    pub fn lib_id(&self) -> String {
        self.with(|r| r.lib_id().to_string())
    }
    pub fn device(&self) -> String {
        self.with(|r| r.device().to_string())
    }
    /// The device id this folder had before `open` rotated it (copied or
    /// restored folder), if it did.
    pub fn rotated_on_open(&self) -> Option<&str> {
        self.rotated_from.as_deref()
    }
    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }
    /// Events from now on (several subscribers may listen).
    pub fn subscribe(&self) -> Receiver<Event> {
        let (tx, rx) = channel();
        lock(&self.inner.watchers).push(tx);
        rx
    }
    pub fn status(&self) -> Status {
        let st = self.inner.st();
        let (previews, pack_bytes, pack_unused) = self.inner.pack.stats();
        Status {
            journal_bytes: st.journal_bytes,
            snapshot_bytes: st.snapshot_bytes,
            previews,
            pack_bytes,
            pack_unused,
            originals: lock(&self.inner.originals).len(),
            last_error: st.last_error.clone(),
            full: st.full.clone().or_else(|| lock(&self.inner.blob_full).clone()),
            read_only: st.read_only,
        }
    }

    /// Out of space: the journal (a change waits
    /// in memory; new ones are refused) or a blob write. None once a write
    /// succeeds again, or (blobs) the drive has room for the failed write.
    pub fn full(&self) -> Option<Full> {
        if let Some(f) = self.inner.st().full.clone() {
            return Some(f);
        }
        let mut b = lock(&self.inner.blob_full);
        if let Some(f) = b.as_ref() {
            if space::free_bytes(&self.inner.dir).is_some_and(|free| free > f.need.max(SPACE_MARGIN)) {
                *b = None;
            }
        }
        b.clone()
    }

    /// May blobs be received now? (The sync engine pauses back-fill and
    /// requests while not.)
    pub fn space_ok(&self) -> bool {
        self.full().is_none()
    }

    /// A change waits in memory to be written (no space): it is shown here
    /// but not yet saved, and not sent to other devices.
    pub fn unsaved(&self) -> bool {
        !self.inner.st().pending.is_empty()
    }

    // ---------------------------------------------------------------- local writes

    /// Apply local changes as one commit, journaled at once (durable within
    /// `fsync_every`, or at `flush_now`). Returns the ids that got a new dot.
    /// Write blobs first. Rotates the device id first if a peer has seen
    /// more of it (`NeedRotation`).
    pub fn commit(&self, ops: &[Op]) -> Result<Vec<String>, Error> {
        let _gate = self.inner.gate_shared();
        loop {
            let mut st = self.inner.st_write()?;
            let (dev, n) = (st.rep.device().to_string(), st.rep.counter());
            match st.rep.commit(ops) {
                Ok(dots) => {
                    self.inner.append(&mut st, &UnitRef::Local { dev: &dev, n, ops, log: &[] });
                    drop(st);
                    let ids: Vec<String> = ops
                        .iter()
                        .zip(dots)
                        .filter(|(_, d)| d.is_some())
                        .map(|(op, _)| match op {
                            Op::Put { id, .. } | Op::Delete { id } => id.clone(),
                        })
                        .collect();
                    self.inner.emit(Event::Committed { ids: ids.clone() });
                    self.inner.clear_graves(&ids);
                    return Ok(ids);
                }
                Err(gleanash_core::Error::NeedRotation) => {
                    drop(st);
                    self.rotate()?;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Build the ops from the replica and commit them under one lock, so a
    /// remote delta cannot slip in between reading the versions an edit is
    /// based on and replacing them (it would be lost). `f` may run again
    /// (after a device-id rotation); an `Err` from it commits nothing.
    pub fn commit_with<E>(&self, mut f: impl FnMut(&Replica) -> Result<Vec<Op>, E>) -> Result<Result<Vec<String>, E>, Error> {
        let _gate = self.inner.gate_shared();
        loop {
            let mut st = self.inner.st_write()?;
            if st.rep.needs_rotation() {
                drop(st);
                self.rotate()?;
                continue;
            }
            let ops = match f(&st.rep) {
                Ok(o) if o.is_empty() => return Ok(Ok(vec![])),
                Ok(o) => o,
                Err(e) => return Ok(Err(e)),
            };
            let (dev, n) = (st.rep.device().to_string(), st.rep.counter());
            match st.rep.commit(&ops) {
                Ok(dots) => {
                    self.inner.append(&mut st, &UnitRef::Local { dev: &dev, n, ops: &ops, log: &[] });
                    drop(st);
                    let ids: Vec<String> = ops
                        .iter()
                        .zip(dots)
                        .filter(|(_, d)| d.is_some())
                        .map(|(op, _)| match op {
                            Op::Put { id, .. } | Op::Delete { id } => id.clone(),
                        })
                        .collect();
                    self.inner.emit(Event::Committed { ids: ids.clone() });
                    self.inner.clear_graves(&ids);
                    return Ok(Ok(ids));
                }
                Err(gleanash_core::Error::NeedRotation) => {
                    drop(st);
                    self.rotate()?;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// [`Store::commit_with`] for user edits, keeping the own-edit log
    /// (§13.4): `f` returns each op with the merged plaintext it was built on
    /// (`before`, None: the record was not here) and, for a put, the plaintext
    /// it writes. The log entries (`carry::edits_of`, `carry::delete_edit`
    /// with the versions the delete replaced) are journaled in the same unit
    /// as the commit: after a crash an entry is there iff its commit is.
    pub fn commit_logged<E>(&self, mut f: impl FnMut(&Replica) -> Result<Vec<(Op, Plain)>, E>) -> Result<Result<Vec<String>, E>, Error> {
        let _gate = self.inner.gate_shared();
        loop {
            let mut st = self.inner.st_write()?;
            if st.rep.needs_rotation() {
                drop(st);
                self.rotate()?;
                continue;
            }
            let pairs = match f(&st.rep) {
                Ok(o) if o.is_empty() => return Ok(Ok(vec![])),
                Ok(o) => o,
                Err(e) => return Ok(Err(e)),
            };
            let seen: Vec<(String, Vec<Dot>)> = pairs
                .iter()
                .map(|(op, _)| {
                    let id = match op {
                        Op::Put { id, .. } | Op::Delete { id } => id,
                    };
                    let r = st.rep.record(id).filter(|r| r.is_live());
                    (r.map(|r| r.kind.clone()).unwrap_or_default(), r.map(|r| r.vers.iter().map(|x| x.dot.clone()).collect()).unwrap_or_default())
                })
                .collect();
            let ops: Vec<Op> = pairs.iter().map(|(o, _)| o.clone()).collect();
            let (dev, n) = (st.rep.device().to_string(), st.rep.counter());
            // What this replica had seen before the commit: a delete's `known`.
            let known = st.rep.vector().clone();
            match st.rep.commit(&ops) {
                Ok(dots) => {
                    let mut log = vec![];
                    for (((op, plain), dot), (knd, seen)) in pairs.iter().zip(&dots).zip(&seen) {
                        let Some(dot) = dot else { continue };
                        if let Some(ops) = &plain.instead {
                            let (id, k) = match op {
                                Op::Put { id, kind, .. } => (id, kind.clone()),
                                Op::Delete { id } => (id, knd.clone()),
                            };
                            log.extend(ops.iter().map(|o| Edit { id: id.clone(), kind: k.clone(), dot: dot.clone(), op: o.clone() }));
                            continue;
                        }
                        match op {
                            Op::Put { id, kind, .. } => {
                                if let Some(after) = &plain.after {
                                    log.extend(carry::edits_of(id, kind, dot, plain.before.as_deref(), after));
                                }
                            }
                            Op::Delete { id } => log.push(carry::delete_edit(id, knd, dot, seen, &known)),
                        }
                    }
                    self.inner.append(&mut st, &UnitRef::Local { dev: &dev, n, ops: &ops, log: &log });
                    st.log.extend(log);
                    // Compaction is always safe (one entry per field I touched).
                    if st.log.len() > 64 && st.log.len() > 2 * st.log_compacted {
                        carry::compact(&mut st.log);
                        st.log_compacted = st.log.len();
                    }
                    drop(st);
                    let ids: Vec<String> = ops
                        .iter()
                        .zip(dots)
                        .filter(|(_, d)| d.is_some())
                        .map(|(op, _)| match op {
                            Op::Put { id, .. } | Op::Delete { id } => id.clone(),
                        })
                        .collect();
                    self.inner.emit(Event::Committed { ids: ids.clone() });
                    self.inner.clear_graves(&ids);
                    return Ok(Ok(ids));
                }
                Err(gleanash_core::Error::NeedRotation) => {
                    drop(st);
                    self.rotate()?;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Start the replica afresh in a key epoch (following a rekey, §13.4):
    /// a new replica under a new id of `start.epoch`, its cuts, the own-edit
    /// log carried over; previews and originals stay. Crash-safe: the new
    /// snapshot claims every journal unit so far (`seq`), so a crash before
    /// the journal is emptied replays nothing of the old replica. Subscribers
    /// get `Rotated` and `Applied` (everything changed).
    pub fn reset_replica(&self, start: Start) -> Result<String, Error> {
        Ok(self.switch_replica(start, None, None)?.device)
    }

    /// [`Store::reset_replica`] keeping what it leaves and taking back what was
    /// kept (§13.4, "기준을 버리지 않는다"). `freeze`: the id of the epoch left;
    /// if the replica holds that epoch's base it is written to
    /// `frozen/<id>.json` before anything changes. `thaw`: the id of the epoch
    /// entered; if a replica was frozen for it, that one (under a new id)
    /// instead of an empty one. A frozen file that does not read is ignored.
    pub fn switch_replica(&self, start: Start, freeze: Option<&str>, thaw: Option<&str>) -> Result<Switched, Error> {
        let _w = lock(&self.inner.writer);
        let mut st = self.inner.st_write()?;
        st.write_pending(&self.inner.dir)?;
        let lib = st.rep.lib_id().to_string();
        let mut ids: BTreeSet<String> = st.rep.records().map(|r| r.id.clone()).collect();
        let mut out = Switched::default();
        // Under the writer and state locks: nothing is committed in between.
        if let Some(id) = freeze {
            let name = frozen_name(id)?;
            if let Some(text) = st.rep.freeze() {
                let dir = self.inner.dir.join("frozen");
                std::fs::create_dir_all(&dir)?;
                disk::write_atomic(&dir, &name, text.as_bytes(), false, self.inner.opts.sync)?;
                if self.inner.opts.sync {
                    sync_dir(&dir);
                    sync_dir(&self.inner.dir);
                }
                out.froze = true;
            }
        }
        let dev = epoch_device_id(&new_id(), start.epoch, start.fps.get(&start.epoch).map_or("", String::as_str));
        let thawed = thaw.and_then(|id| match self.frozen_text(id) {
            Ok(text) => match Replica::thaw(&text, &dev, self.inner.opts.tomb_cap) {
                Ok((r, was)) if r.lib_id() == lib => Some((r, was)),
                Ok(_) => None,
                Err(e) => {
                    eprintln!("store: the frozen replica of epoch {id} does not read: {e}");
                    None
                }
            },
            Err(e) => {
                if !matches!(&e, Error::Io(x) if x.kind() == std::io::ErrorKind::NotFound) {
                    eprintln!("store: reading the frozen replica of epoch {id}: {e}");
                }
                None
            }
        });
        let mut rep = match thawed {
            Some((r, was)) => {
                out.thawed = Some((was, r.vector().clone()));
                r
            }
            None => Replica::new(lib.clone(), dev),
        };
        rep.set_epoch(start.epoch, start.fps.clone(), start.cuts.clone());
        ids.extend(rep.records().map(|r| r.id.clone()));
        // "Recently deleted" stays: it holds only what this device had.
        let snap = SnapFile { format: disk::FORMAT, seq: st.seq, rep: rep.snapshot(), epoch: start.epoch, cuts: start.cuts, fps: start.fps, log: start.log.clone(), kept: st.kept.to_vec() };
        let bytes = serde_json::to_vec(&snap).map_err(std::io::Error::other)?;
        disk::write_atomic(&self.inner.dir, "library.json", &bytes, true, self.inner.opts.sync)?;
        // Every unit is in the snapshot now: empty the journal.
        st.journal = None;
        let jpath = self.inner.dir.join("journal.jsonl");
        OpenOptions::new().create(true).write(true).truncate(false).open(&jpath)?.set_len(0)?;
        st.journal_bytes = 0;
        st.snapshot_bytes = bytes.len() as u64;
        st.unsynced = false;
        let host = self.inner.opts.host_of(&lib);
        let m = Marker { path: self.inner.path_key.clone(), lib, device: rep.device().into(), counter: rep.counter(), clean: false, host };
        disk::write_marker(&self.inner.app_data, &m, self.inner.opts.sync)?;
        st.marker = (m.device.clone(), m.counter);
        rep.set_gated(true);
        rep.track_durable_vector();
        rep.track_deaths(true);
        st.rep = rep;
        *lock(&self.inner.revived) = carry::Revived::default();
        st.log = start.log;
        st.log_compacted = st.log.len();
        out.device = st.rep.device().to_string();
        drop(st);
        let ids: Vec<String> = ids.into_iter().collect();
        self.inner.emit(Event::Rotated { device: out.device.clone() });
        self.inner.emit(Event::Applied { ids: ids.clone() });
        // Records that are alive again keep their files (A14).
        self.inner.clear_graves(&ids);
        Ok(out)
    }

    fn frozen_text(&self, id: &str) -> Result<String, Error> {
        Ok(std::fs::read_to_string(self.inner.dir.join("frozen").join(frozen_name(id)?))?)
    }

    /// The replica frozen for epoch `id`, to hand its base out (read only).
    pub fn frozen_replica(&self, id: &str) -> Result<Replica, Error> {
        Ok(Replica::frozen(&self.frozen_text(id)?, self.inner.opts.tomb_cap)?)
    }

    /// The epoch ids with a frozen replica here.
    pub fn frozen_ids(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(self.inner.dir.join("frozen")) else { return vec![] };
        let mut v: Vec<String> = rd.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(String::from)).collect();
        v.sort();
        v
    }

    /// Delete every frozen replica whose epoch id is not in `keep`.
    pub fn keep_frozen(&self, keep: &BTreeSet<String>) -> std::io::Result<()> {
        self.inner.ro_check()?;
        for id in self.frozen_ids().into_iter().filter(|id| !keep.contains(id)) {
            std::fs::remove_file(self.inner.dir.join("frozen").join(format!("{id}.json")))?;
        }
        Ok(())
    }

    /// This device's wall clock (ms; [`Options::clock`], the clock of the
    /// file grace): the sync engine dates its sightings of archives with it.
    pub fn clock_ms(&self) -> u64 {
        (self.inner.opts.clock)()
    }

    /// "Recently deleted" here: records that
    /// died on this device (deleted here or by another device) within the
    /// grace period and are still dead, newest first.
    pub fn recently_deleted(&self) -> Vec<Kept> {
        let now = (self.inner.opts.clock)();
        let grace = self.inner.opts.grace_ms;
        let st = self.inner.st();
        let mut v: Vec<Kept> = st.kept.to_vec().into_iter().filter(|e| now.saturating_sub(e.at) < grace && !st.rep.record(&e.id).is_some_and(|r| r.is_live())).collect();
        v.reverse();
        v
    }

    /// One entry of [`Store::recently_deleted`] (None: not kept, expired or
    /// alive again).
    pub fn kept(&self, id: &str) -> Option<Kept> {
        let now = (self.inner.opts.clock)();
        let st = self.inner.st();
        st.kept.get(id).filter(|e| now.saturating_sub(e.at) < self.inner.opts.grace_ms && !st.rep.record(id).is_some_and(|r| r.is_live())).cloned()
    }

    /// Entries the caps pushed out since this store was opened.
    pub fn kept_overflowed(&self) -> u64 {
        self.inner.st().kept.overflowed
    }

    /// "Delete now": these entries are no longer restorable here (journaled:
    /// a crash does not bring them back). Returns how many were kept.
    pub fn forget_deleted(&self, ids: &[String]) -> Result<usize, Error> {
        let mut st = self.inner.st_write()?;
        let n = ids.iter().filter(|id| st.kept.get(id).is_some()).count();
        if n > 0 {
            self.inner.append(&mut st, &UnitRef::Forget { ids });
            st.kept.forget(ids);
        }
        Ok(n)
    }

    /// Entries in the own-edit log (it is never pruned, only compacted).
    pub fn log_len(&self) -> usize {
        self.inner.st().log.len()
    }

    /// The own-edit log (compacted).
    pub fn log(&self) -> Vec<Edit> {
        let mut l = self.inner.st().log.clone();
        carry::compact(&mut l);
        l
    }

    /// The replica's key epoch and the cuts of the earlier ones.
    pub fn epoch(&self) -> (u32, BTreeMap<u32, VClock>) {
        self.with(|r| (r.epoch(), r.cuts().clone()))
    }

    /// The replica's epoch label: number and fingerprint ("" in epoch 0, and
    /// in a store from before fingerprints until [`Store::set_epoch`] gives
    /// it its path's).
    pub fn label(&self) -> (u32, String) {
        self.with(|r| (r.epoch(), r.fp_of(r.epoch()).to_string()))
    }

    /// The store was written before epoch labels carried fingerprints
    /// (VERIFY_FINDINGS G4) and is past epoch 0: the app upgrades it with
    /// [`Store::set_epoch`] (same epoch and cuts, its path's fingerprints).
    pub fn needs_fps(&self) -> bool {
        self.with(|r| r.epoch() > 0 && r.fps().is_empty())
    }

    /// Move the replica to key epoch `e` (the issuer of a rekey, §13.3) and
    /// continue under a new id of that epoch, both durable at once. Flushes
    /// first: the cut is the vector before this call. `fps`: the
    /// fingerprints of the new path (G4). Called with the store's own epoch
    /// and cuts it is the one-time upgrade of a store from before
    /// fingerprints: number-only labels are relabelled from the path,
    /// deletes under ids without a fingerprint are dropped
    /// (`Replica::set_epoch`), and the device continues under an id with
    /// one. The journal unit replays the same on every open.
    pub fn set_epoch(&self, e: u32, fps: BTreeMap<u32, String>, cuts: BTreeMap<u32, VClock>) -> Result<String, Error> {
        self.flush_now()?;
        let changed: Vec<String> = {
            let mut st = self.inner.st_write()?;
            let before: Vec<String> = st.rep.records().filter(|r| r.vers.iter().any(|x| x.e > 0 && x.ef.is_empty())).map(|r| r.id.clone()).collect();
            st.rep.set_epoch(e, fps.clone(), cuts.clone());
            let pairs: Vec<(u32, VClock)> = cuts.iter().map(|(k, v)| (*k, v.clone())).collect();
            let fpairs: Vec<(u32, String)> = fps.iter().map(|(k, v)| (*k, v.clone())).collect();
            self.inner.append(&mut st, &UnitRef::Epoch { e, cuts: &pairs, fps: &fpairs });
            before
        };
        if !changed.is_empty() {
            self.inner.emit(Event::Applied { ids: changed });
        }
        self.rotate()
    }

    /// Continue under a fresh device id (§2.6: a peer has seen more of my id
    /// than I wrote, or two devices share it). Everything is made durable
    /// first, and the rotation itself at once: after a power cut the old id
    /// must not come back.
    pub fn rotate(&self) -> Result<String, Error> {
        loop {
            self.flush_now()?;
            let mut st = self.inner.st_write()?;
            let new = st.rep.epoch_id_for(&new_id());
            match st.rep.rotate(new.clone()) {
                Ok(()) => {
                    self.inner.append(&mut st, &UnitRef::Rotate { dev: &new });
                    drop(st);
                    self.flush_now()?;
                    self.inner.emit(Event::Rotated { device: new.clone() });
                    return Ok(new);
                }
                Err(gleanash_core::Error::NotDurable) => continue, // a commit slipped in
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Hold off every commit and every applied remote write until the hold
    /// is dropped (they wait). For issuing a rekey: its cut is the
    /// vector, and the replica moved to the new epoch must be exactly the
    /// one the cut describes, so nothing may enter between taking the cut
    /// and [`Store::set_epoch`] (Lean `issue` is one
    /// step). Flushing, rotating and `set_epoch` do not wait for it. Stop
    /// the sync engine first: it would wait here while its stop waits for it.
    /// Never commit on the holding thread (it would wait for itself).
    pub fn hold_writes(&self) -> WriteHold<'_> {
        self.inner.gate.write().unwrap_or_else(|e| e.into_inner())
    }

    // ---------------------------------------------------------------- sync

    pub fn hello(&self) -> Hello {
        self.with(|r| Hello { lib: r.lib_id().into(), device: r.device().into(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() })
    }

    /// Run an exposing read; if own dots are not yet durable, flush at once
    /// (peers are waiting) and try again.
    fn exposed<T>(&self, f: impl Fn(&Replica) -> Result<T, gleanash_core::Error>) -> Result<T, Error> {
        for _ in 0..4 {
            let r = self.with(&f);
            match r {
                Err(gleanash_core::Error::NotDurable) => self.flush_now()?,
                r => return r.map_err(Into::into),
            }
        }
        Err(gleanash_core::Error::NotDurable.into())
    }

    /// The delta for a peer (`Err(Core(NeedFull))`: do a full reconcile).
    pub fn delta_for(&self, peer: &VClock) -> Result<Delta, Error> {
        self.exposed(|r| r.delta_for(peer))
    }
    pub fn listing(&self) -> Result<Listing, Error> {
        self.exposed(|r| r.listing())
    }
    pub fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, Error> {
        self.exposed(|r| r.fetch(dots))
    }
    pub fn full_wants(&self, l: &Listing) -> Vec<Dot> {
        self.with(|r| r.full_wants(l))
    }

    /// Apply a complete remote delta; it is journaled as one unit (records,
    /// vector and horizon together). Rotates afterwards if the delta showed
    /// that a peer has seen more of my device id (`Applied::rotate`).
    pub fn apply_delta(&self, d: &Delta) -> Result<Applied, Error> {
        let _gate = self.inner.gate_shared();
        let ap = {
            let mut st = self.inner.st_write()?;
            let (v, h) = (st.rep.vector().clone(), st.rep.horizon().clone());
            let ap = st.rep.apply_delta(d)?;
            if !d.records.is_empty() || st.rep.vector() != &v || st.rep.horizon() != &h {
                self.inner.append(&mut st, &UnitRef::Delta { d });
            }
            ap
        };
        self.after_apply(&ap)?;
        Ok(ap)
    }

    /// [`Store::apply_delta`] taking the delta by value: the journal unit is
    /// encoded first (same bytes, same unit), then the versions move into the
    /// replica instead of being copied. Under the lock throughout, as before.
    pub fn apply_delta_owned(&self, d: Delta) -> Result<Applied, Error> {
        let _gate = self.inner.gate_shared();
        let ap = {
            let mut st = self.inner.st_write()?;
            let (v, h) = (st.rep.vector().clone(), st.rep.horizon().clone());
            let has = !d.records.is_empty();
            let at = (self.inner.opts.clock)();
            let unit = disk::encode_at(st.seq + 1, at, &UnitRef::Delta { d: &d });
            let ap = st.rep.apply_delta_owned(d)?;
            if has || st.rep.vector() != &v || st.rep.horizon() != &h {
                self.inner.append_encoded(&mut st, unit, at);
            }
            ap
        };
        self.after_apply(&ap)?;
        Ok(ap)
    }

    /// Apply a full reconcile (listing + fetched versions) as one unit.
    pub fn apply_full(&self, l: &Listing, fetched: &[Record]) -> Result<Applied, Error> {
        let _gate = self.inner.gate_shared();
        let ap = {
            let mut st = self.inner.st_write()?;
            let ap = st.rep.apply_full(l, fetched)?;
            self.inner.append(&mut st, &UnitRef::Full { l, f: fetched });
            ap
        };
        self.after_apply(&ap)?;
        Ok(ap)
    }

    /// Versions of a peer's listing lost here (`Replica::lost_wants`).
    pub fn lost_wants(&self, l: &Listing) -> Vec<Dot> {
        self.with(|r| r.lost_wants(l))
    }

    /// The versions [`Store::restore_lost`] took back into this replica since
    /// it was made, with the local time of each: what a follow must
    /// not carry on the strength of a checkpoint older than that
    /// ([`carry::adopt`]). Held in memory; the session keeps its own copy in
    /// the membership file.
    pub fn revived(&self) -> carry::Revived {
        lock(&self.inner.revived).clone()
    }

    /// Take back versions lost here, at equal vectors, as one unit
    /// (`Replica::restore_lost`: a union, nothing dropped).
    pub fn restore_lost(&self, l: &Listing, fetched: &[Record]) -> Result<Applied, Error> {
        let _gate = self.inner.gate_shared();
        let ap = {
            let mut st = self.inner.st_write()?;
            let ap = st.rep.restore_lost(l, fetched)?;
            if !ap.changed.is_empty() {
                self.inner.append(&mut st, &UnitRef::Restore { l, f: fetched });
            }
            // Logged before the lock is let go: a follow that starts next
            // sees it.
            if !ap.revived.is_empty() {
                lock(&self.inner.revived).note(now_ms(), ap.revived.iter().cloned());
            }
            ap
        };
        self.after_apply(&ap)?;
        Ok(ap)
    }

    fn after_apply(&self, ap: &Applied) -> Result<(), Error> {
        if !ap.changed.is_empty() {
            self.inner.emit(Event::Applied { ids: ap.changed.clone() });
            self.inner.clear_graves(&ap.changed);
        }
        if ap.rotate {
            self.rotate()?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- durability

    /// fsync now, update the marker and expose what is durable (blocking;
    /// a few ms). For "peers are connected, send this commit quickly".
    pub fn flush_now(&self) -> Result<(), Error> {
        self.inner.flush()
    }
    /// Ask the background writer to flush now without waiting.
    pub fn flush_soon(&self) {
        let (m, cv) = &self.inner.wake;
        *lock(m) = true;
        cv.notify_one();
    }
    /// Write a snapshot and shorten the journal (the writer does this by itself).
    pub fn compact(&self) -> Result<(), Error> {
        let _w = lock(&self.inner.writer);
        self.inner.compact_locked()
    }

    // ---------------------------------------------------------------- keys

    pub fn keys(&self) -> Result<KeyBundle, Error> {
        let b = std::fs::read(self.inner.dir.join("keys.json"))?;
        serde_json::from_slice(&b).map_err(|e| Error::Damaged(format!("keys.json ({e}); a copy may be in keys.json.bak")))
    }
    /// Replace the key bundle (password change), keeping the old one as `.bak`.
    pub fn replace_keys(&self, k: &KeyBundle) -> Result<(), Error> {
        self.inner.ro_check()?;
        disk::write_atomic(&self.inner.dir, "keys.json", &serde_json::to_vec(k).unwrap_or_default(), true, self.inner.opts.sync)?;
        Ok(())
    }

    // ---------------------------------------------------------------- blobs (§6)

    fn check(&self, id: &str) -> std::io::Result<()> {
        if valid_id(id) {
            Ok(())
        } else {
            Err(bad_input("bad blob id"))
        }
    }

    /// Store a sealed original: streamed to `tmp/`, fsynced, moved into
    /// place. Call before committing the record that refers to it.
    pub fn put_original(&self, id: &str, src: &mut dyn Read) -> std::io::Result<u64> {
        self.check(id)?;
        self.inner.ro_check()?;
        let tmp = self.inner.dir.join("tmp").join(format!("up-{}", new_id()));
        let res = (|| -> std::io::Result<u64> {
            let mut f = File::create(&tmp)?;
            let n = std::io::copy(src, &mut space::Charged { w: &mut f, path: &tmp })?;
            self.inner.fsync(&f)?;
            Ok(n)
        })();
        let need = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
        match res.and_then(|n| self.inner.place_original(&tmp, id).map(|_| n)) {
            Ok(n) => self.inner.blob_result("original", n, Ok(n)),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                self.inner.blob_result("original", need, Err(e))
            }
        }
    }

    /// Store a sealed preview in the pack (flushed). Call before the commit.
    pub fn put_preview(&self, id: &str, bytes: &[u8]) -> std::io::Result<()> {
        self.check(id)?;
        self.inner.ro_check()?;
        self.inner.blob_result("preview", bytes.len() as u64, self.inner.pack.put(id, bytes, pack::SEALED))
    }

    /// Keep the sealed card picture of mood board `id`,
    /// replacing the last one. A cache of this computer: not in the
    /// preview pack, not a blob the peers hear of. Not flushed (a torn file
    /// does not open, and is drawn again).
    pub fn put_board_thumb(&self, id: &str, bytes: &[u8]) -> std::io::Result<()> {
        self.check(id)?;
        self.inner.ro_check()?;
        let tmp = self.inner.dir.join("tmp").join(format!("up-{}", new_id()));
        let res = (|| {
            std::fs::create_dir_all(self.inner.dir.join("boards"))?;
            std::fs::write(&tmp, bytes)?;
            disk::rename(&tmp, &board_thumb_path(&self.inner.dir, id))
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        self.inner.blob_result("preview", bytes.len() as u64, res)
    }

    pub fn board_thumb(&self, id: &str) -> Option<Vec<u8>> {
        valid_id(id).then(|| std::fs::read(board_thumb_path(&self.inner.dir, id)).ok()).flatten()
    }

    /// The ids of every original held here (`files/`), whatever its record.
    pub fn original_ids(&self) -> Vec<String> {
        lock(&self.inner.originals).iter().cloned().collect()
    }

    /// The original of `id` was opened: its file is dated now ([`Store::originals_by_use`]).
    pub fn touch_original(&self, id: &str) {
        if self.has_blob(id, BlobKind::Original) && self.check(id).is_ok() {
            let now = std::time::UNIX_EPOCH + Duration::from_millis((self.inner.opts.clock)());
            let _ = OpenOptions::new().write(true).open(original_path(&self.inner.dir, id)).and_then(|f| f.set_modified(now));
        }
    }

    /// Every original held here, the one not opened for the longest time first (stored, or [`Store::touch_original`]).
    pub fn originals_by_use(&self) -> Vec<HeldOriginal> {
        let ms = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let mut v: Vec<HeldOriginal> = self
            .original_ids()
            .into_iter()
            .filter_map(|id| {
                let m = std::fs::metadata(original_path(&self.inner.dir, &id)).ok()?;
                Some(HeldOriginal { len: m.len(), used: m.modified().map_or(0, ms), id })
            })
            .collect();
        v.sort_by(|a, b| a.used.cmp(&b.used).then_with(|| a.id.cmp(&b.id)));
        v
    }

    /// Bytes of the previews held here.
    pub fn previews_len(&self) -> u64 {
        self.inner.pack.ids().iter().filter_map(|id| self.inner.pack.len_of(id)).sum()
    }

    pub fn has_blob(&self, id: &str, kind: BlobKind) -> bool {
        match kind {
            BlobKind::Thumb => self.inner.pack.has(id),
            BlobKind::Original => lock(&self.inner.originals).contains(id),
        }
    }

    pub fn blob_len(&self, id: &str, kind: BlobKind) -> Option<u64> {
        match kind {
            BlobKind::Thumb => self.inner.pack.len_of(id),
            BlobKind::Original => {
                if !self.has_blob(id, kind) || !valid_id(id) {
                    return None;
                }
                std::fs::metadata(original_path(&self.inner.dir, id)).ok().map(|m| m.len())
            }
        }
    }

    /// Up to `max` bytes of a blob from `offset` (resumable transfer, §6).
    /// A preview whose checksum fails is reported as missing.
    pub fn read_blob(&self, id: &str, kind: BlobKind, offset: u64, max: usize) -> std::io::Result<Vec<u8>> {
        self.check(id)?;
        let missing = || std::io::Error::new(std::io::ErrorKind::NotFound, "no such blob");
        match kind {
            BlobKind::Thumb => {
                let b = self.inner.pack.get(id).ok_or_else(missing)?;
                let s = (offset as usize).min(b.len());
                Ok(b[s..(s + max).min(b.len())].to_vec())
            }
            BlobKind::Original => {
                let f = File::open(original_path(&self.inner.dir, id)).map_err(|_| missing())?;
                let len = f.metadata()?.len();
                let n = (len.saturating_sub(offset)).min(max as u64) as usize;
                let mut buf = vec![0u8; n];
                pack::read_at(&f, &mut buf, offset)?;
                Ok(buf)
            }
        }
    }

    /// A held blob for streaming reads: the original's file (read it at
    /// positions, never whole), or a preview's bytes (small, from the pack).
    pub fn open_blob(&self, id: &str, kind: BlobKind) -> std::io::Result<BlobData> {
        self.check(id)?;
        let missing = || std::io::Error::new(std::io::ErrorKind::NotFound, "no such blob");
        match kind {
            BlobKind::Thumb => self.inner.pack.get(id).map(BlobData::Mem).ok_or_else(missing),
            BlobKind::Original => File::open(original_path(&self.inner.dir, id)).map(BlobData::File).map_err(|_| missing()),
        }
    }

    /// Receive a blob from a peer, resumable: bytes go to
    /// `tmp/in-<kind>-<id>.part`; `offset()` says where to continue after an
    /// interruption (also across restarts, until the part is abandoned).
    ///
    /// The offset is only what is known to be on disk: the length recorded
    /// in `tmp/in-<kind>-<id>.len` after an fsync of the part (every
    /// [`PART_CHECKPOINT`] bytes and when the download is put down). Opening
    /// cuts the part back to it, so a tail a power cut damaged (zeros, stale
    /// sectors) is never built on; a missing or torn record means 0.
    pub fn incoming(&self, id: &str, kind: BlobKind) -> std::io::Result<Incoming> {
        self.check(id)?;
        self.inner.ro_check()?;
        let k = match kind {
            BlobKind::Thumb => "thumb",
            BlobKind::Original => "original",
        };
        let tmp = self.inner.dir.join("tmp");
        let path = tmp.join(format!("in-{k}-{id}.part"));
        let len_path = tmp.join(format!("in-{k}-{id}.len"));
        let mut file = OpenOptions::new().create(true).read(true).write(true).truncate(false).open(&path)?;
        let actual = file.metadata()?.len();
        let recorded = read_part_len(&len_path);
        let len = match recorded {
            Some(n) if n <= actual => n,
            _ => 0,
        };
        if actual != len {
            file.set_len(len)?;
        }
        file.seek(SeekFrom::Start(len))?;
        if recorded != Some(len) {
            // Durably (VERIFY_FINDINGS D6, Durable.lean `resume_prefix`): a
            // record left from an earlier part of this blob (a crash between
            // the removals of `finish_if` / `abort`, or a removal a power cut
            // undid) must not come back after the next checkpoint.
            write_part_len(&len_path, len)?;
            self.inner.fsync_path(&len_path)?;
        }
        Ok(Incoming { inner: self.inner.clone(), id: id.into(), kind, path, len_path, file: Some(file), len, unsynced: 0, verified: None })
    }

    /// Live items that lack this blob here (for `archive` back-fill). The
    /// store cannot read records: the caller skips items that have none
    /// (address-only items, no preview).
    pub fn missing_blobs(&self, kind: BlobKind) -> Vec<String> {
        // Checked under the store lock (then the originals / pack lock, the
        // usual order): only the missing ids are copied.
        self.with(|r| match kind {
            BlobKind::Original => {
                let have = lock(&self.inner.originals);
                r.records().filter(|x| x.kind == ITEM && x.is_live() && !have.contains(&x.id)).map(|x| x.id.clone()).collect()
            }
            BlobKind::Thumb => r.records().filter(|x| x.kind == ITEM && x.is_live() && !self.inner.pack.has(&x.id)).map(|x| x.id.clone()).collect(),
        })
    }

    /// Delete a held blob that turned out damaged or sealed with another file
    /// key than the item's current one, so it can be fetched again.
    pub fn drop_blob(&self, id: &str, kind: BlobKind) -> std::io::Result<()> {
        self.check(id)?;
        self.inner.ro_check()?;
        match kind {
            BlobKind::Thumb => {
                self.inner.pack.remove(id);
                self.inner.pack.sync();
            }
            BlobKind::Original => {
                lock(&self.inner.originals).remove(id);
                match std::fs::remove_file(original_path(&self.inner.dir, id)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Put aside a held blob that does not open with the item's current file
    /// key (VERIFY_FINDINGS A3): it is no longer served or counted as held,
    /// but kept (`files/<shard>/<id>.bin.bad` / `.thumb.bad`) until a
    /// replacement is stored: it may be the only copy under a key that lost
    /// the merge, or damaged where a replacement never comes.
    pub fn quarantine_blob(&self, id: &str, kind: BlobKind) -> std::io::Result<()> {
        self.check(id)?;
        self.inner.ro_check()?;
        let q = quarantine_path(&self.inner.dir, id, kind);
        if let Some(p) = q.parent() {
            std::fs::create_dir_all(p)?;
        }
        match kind {
            BlobKind::Thumb => {
                if let Some(b) = self.inner.pack.get(id) {
                    let tmp = q.with_extension("bad.tmp");
                    {
                        let mut f = File::create(&tmp)?;
                        space::write_all(&mut f, &tmp, &b)?;
                        self.inner.fsync(&f)?;
                    }
                    disk::rename(&tmp, &q)?;
                }
                self.inner.pack.remove(id);
                self.inner.pack.sync();
            }
            BlobKind::Original => {
                lock(&self.inner.originals).remove(id);
                match disk::rename(&original_path(&self.inner.dir, id), &q) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
                if self.inner.opts.sync {
                    if let Some(p) = q.parent() {
                        sync_dir(p);
                    }
                }
            }
        }
        Ok(())
    }

    /// Is a copy of this blob put aside (`quarantine_blob`)?
    pub fn quarantined(&self, id: &str, kind: BlobKind) -> bool {
        valid_id(id) && quarantine_path(&self.inner.dir, id, kind).exists()
    }

    /// Remove blobs whose record has been dead (deleted, or never committed)
    /// for longer than the grace period, and abandoned files in `tmp/`. The
    /// writer runs this every `sweep_every`.
    pub fn sweep(&self) -> std::io::Result<Swept> {
        self.inner.sweep(true)
    }

    /// This replica has caught up with another device since the open (the
    /// sync engine's `Status::caught_up`): edits made
    /// elsewhere while this device was off are here, so the background sweep
    /// may delete the files of records dead past the grace
    /// ([`Options::sweep_hold`]).
    pub fn caught_up(&self) {
        if !self.inner.caught_up.swap(true, Ordering::SeqCst) {
            self.flush_soon(); // the writer looks at the sweep again
        }
    }

    /// May the background sweep delete files now ([`Options::sweep_hold`])?
    pub fn sweep_released(&self) -> bool {
        self.inner.sweep_released()
    }

    // ---------------------------------------------------------------- shutdown

    /// Stop the writer, make everything durable and mark the folder closed
    /// cleanly (the next open here keeps the device id).
    pub fn close(mut self) -> Result<(), Error> {
        self.stop_writer();
        self.inner.close_clean()
    }

    /// [`Store::close`] for a store shared with other threads (the app's
    /// exit): from now on every write is refused. Without it (a kill, a
    /// power cut, a process that ends without dropping the store) the next
    /// open continues under a new device id.
    pub fn shut(&self) -> Result<(), Error> {
        self.inner.stop.store(true, Ordering::SeqCst);
        self.flush_soon();
        self.inner.close_clean()
    }

    /// Make everything durable and mark the folder closed cleanly while it stays open: for an app that goes
    /// to the background, where the system may end it at any moment without telling it (iOS). Ended like
    /// that, the next open keeps the device id. Reading goes on as before; the first change after this takes
    /// the mark back before it is written, so a kill from then on leads to a new id as always. To the rule
    /// for the marker (Identity.lean `cleanRule`) this is a close, and that first change an open: nothing is
    /// written in between, and the folder's lock is held throughout.
    pub fn rest(&self) -> Result<(), Error> {
        self.inner.rest()
    }

    /// Nothing was changed since [`Store::rest`].
    pub fn is_resting(&self) -> bool {
        self.inner.st().resting
    }

    /// Closed by [`Store::shut`].
    pub fn is_shut(&self) -> bool {
        self.inner.st().closed
    }

    fn stop_writer(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        self.flush_soon();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// Tests: stop as if the process were killed (nothing more is written
    /// or fsynced; what was written stays in the OS cache).
    #[doc(hidden)]
    pub fn crash(mut self) {
        self.inner.crashed.store(true, Ordering::SeqCst);
        self.stop_writer();
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let crashed = self.inner.crashed.load(Ordering::SeqCst);
        let closed = self.inner.st().closed;
        self.stop_writer();
        if !crashed && !closed {
            let _ = self.inner.close_clean();
        }
    }
}

fn writer_loop(inner: Arc<Inner>) {
    let mut last_sweep = Instant::now();
    let first_sweep = Duration::from_secs(5).min(inner.opts.sweep_every);
    let mut swept_once = false;
    let mut expired_once = false;
    loop {
        {
            let (m, cv) = &inner.wake;
            let mut g = lock(m);
            if !*g {
                g = cv.wait_timeout(g, inner.opts.fsync_every).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
            }
            *g = false;
        }
        if inner.stop.load(Ordering::SeqCst) {
            break;
        }
        if let Err(e) = inner.flush() {
            eprintln!("store: flush failed (will retry): {e}");
        }
        if inner.snapshot_due() {
            let _w = lock(&inner.writer);
            if let Err(e) = inner.compact_locked() {
                eprintln!("store: snapshot failed (will retry): {e}");
            }
        }
        let released = inner.sweep_released();
        // The first sweep that may delete runs soon after the hold ends.
        let due = if swept_once && (expired_once || !released) { inner.opts.sweep_every } else { first_sweep };
        if last_sweep.elapsed() >= due {
            expired_once |= released;
            if let Err(e) = inner.sweep(released) {
                eprintln!("store: sweep failed: {e}");
            }
            last_sweep = Instant::now();
            swept_once = true;
        }
    }
}

/// A library folder read into memory (snapshot + the journal's complete
/// units), nothing written.
struct Loaded {
    rep: Replica,
    log: Vec<Edit>,
    kept: KeepList,
    seq: u64,
    snap_len: u64,
    /// End of the last complete journal unit, and the journal's length.
    valid_end: u64,
    jlen: u64,
}

fn load(dir: &Path, opts: &Options) -> Result<Loaded, Error> {
    let bytes = match std::fs::read(dir.join("library.json")) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(std::io::Error::new(e.kind(), "no library in this folder").into()),
        Err(e) => return Err(e.into()),
    };
    let jbytes = match std::fs::read(dir.join("journal.jsonl")) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(e.into()),
    };
    load_bytes(bytes, jbytes, opts)
}

/// [`load`] from the two files' bytes (a backup's frozen copy, `backup.rs`).
fn load_bytes(bytes: Vec<u8>, jbytes: Vec<u8>, opts: &Options) -> Result<Loaded, Error> {
    let sf: SnapFile = serde_json::from_slice(&bytes).map_err(|e| Error::Damaged(format!("library.json ({e}); a copy may be in library.json.bak")))?;
    if sf.format != disk::FORMAT {
        return Err(Error::Damaged(format!("library.json has format {}, expected {}", sf.format, disk::FORMAT)));
    }
    let snap_len = bytes.len() as u64;
    drop(bytes); // parsed: not kept (the replica takes the records over)
    let snap_seq = sf.seq;
    let mut log = sf.log;
    let mut kept = KeepList::from_vec(sf.kept);
    let mut rep = Replica::restore_owned(sf.rep, opts.tomb_cap)?;
    rep.set_epoch(sf.epoch, sf.fps, sf.cuts);
    rep.track_deaths(true);
    let now = (opts.clock)();
    let parsed = disk::parse(&jbytes);
    let mut seq = snap_seq;
    for ((s, u), at) in parsed.units.into_iter().zip(parsed.ats) {
        if s <= seq {
            continue; // already in the snapshot (crash between snapshot and journal swap)
        }
        if s != seq + 1 {
            return Err(Error::Damaged(format!("journal skips from unit {seq} to {s}")));
        }
        let at = if at == 0 { now } else { at };
        disk::replay(&mut rep, &mut log, &mut kept, at, u).map_err(|e| Error::Damaged(format!("journal unit {s}: {e}")))?;
        seq = s;
    }
    kept.prune(now, opts.grace_ms, |_| false);
    // Tombs a journal from before G1 brought that the guard refuses now
    // (none in a library the apps made: their ids carry no tag in epoch 0).
    let dropped = rep.drop_inadmissible_tombs();
    if dropped > 0 {
        eprintln!("store: dropped {dropped} deletes under replica ids of another key epoch (VERIFY_FINDINGS G1)");
    }
    Ok(Loaded { rep, log, kept, seq, snap_len, valid_end: parsed.valid_end as u64, jlen: jbytes.len() as u64 })
}

/// Where a blob put aside by [`Store::quarantine_blob`] is kept.
pub fn quarantine_path(dir: &Path, id: &str, kind: BlobKind) -> PathBuf {
    let shard = id.get(..2).unwrap_or("__");
    let ext = match kind {
        BlobKind::Original => "bin.bad",
        BlobKind::Thumb => "thumb.bad",
    };
    dir.join("files").join(shard).join(format!("{id}.{ext}"))
}

/// Receiving resumes only when the drive has at least this much free (and
/// more than the write that failed needed).
pub const SPACE_MARGIN: u64 = 64 * 1024 * 1024;

/// A partial download is made durable (fsync, then its length recorded)
/// at least every this many bytes.
pub const PART_CHECKPOINT: u64 = 1 << 20;

/// The recorded durable length of a partial download: `<len> <check>`.
fn read_part_len(p: &Path) -> Option<u64> {
    let s = std::fs::read_to_string(p).ok()?;
    let (a, b) = s.trim().split_once(' ')?;
    let n: u64 = a.parse().ok()?;
    (u64::from_str_radix(b, 16).ok()? == n ^ 0x9e37_79b9_7f4a_7c15).then_some(n)
}

fn write_part_len(p: &Path, n: u64) -> std::io::Result<()> {
    let mut f = File::create(p)?;
    space::write_all(&mut f, p, format!("{n} {:x}\n", n ^ 0x9e37_79b9_7f4a_7c15).as_bytes())
}

/// An original held here ([`Store::originals_by_use`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldOriginal {
    pub id: String,
    /// Bytes of the sealed file.
    pub len: u64,
    /// When it was stored or last opened (ms since the epoch).
    pub used: u64,
}

/// A held blob opened for reading ([`Store::open_blob`]).
pub enum BlobData {
    Mem(Vec<u8>),
    File(File),
}

/// A blob arriving from a peer (see [`Store::incoming`]).
pub struct Incoming {
    inner: Arc<Inner>,
    id: String,
    kind: BlobKind,
    path: PathBuf,
    len_path: PathBuf,
    /// None once finished or aborted.
    file: Option<File>,
    len: u64,
    /// Written since the last checkpoint.
    unsynced: u64,
    /// The prefix known to be authentic (whole sealed segments that opened,
    /// docs/FILE_FORMAT.md §5), when the caller checks segments: then the
    /// durable record never goes past it. None: every byte on disk counts.
    verified: Option<u64>,
}

impl Incoming {
    /// Bytes already received: ask the peer to continue from here.
    pub fn offset(&self) -> u64 {
        self.len
    }
    pub fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        let f = self.file.as_mut().ok_or_else(|| bad_input("download closed"))?;
        if let Err(e) = space::write_all(f, &self.path, data) {
            // Back to what is known: a part never holds bytes beyond `len`
            // (the next write continues at `len`, not after the torn piece).
            let _ = f.set_len(self.len);
            let _ = f.seek(SeekFrom::Start(self.len));
            if space::is_full(&e) {
                self.inner.blob_full(Full::at(&self.inner.dir, "download", data.len() as u64));
            }
            return Err(e);
        }
        self.len += data.len() as u64;
        self.unsynced += data.len() as u64;
        if self.unsynced >= PART_CHECKPOINT {
            self.checkpoint()?;
        }
        Ok(())
    }
    /// Make what was received durable and record its length (the resume
    /// offset after a crash or power cut): with segment checks, only the
    /// verified prefix of it.
    pub fn checkpoint(&mut self) -> std::io::Result<()> {
        let Some(f) = &self.file else { return Ok(()) };
        space::check_fsync(&self.path)?;
        self.inner.fsync(f)?;
        self.inner.fsynced(&self.path);
        write_part_len(&self.len_path, self.durable_len())?;
        self.unsynced = 0;
        Ok(())
    }
    /// What a checkpoint records: the bytes on disk, or with segment checks
    /// only the verified prefix of them.
    pub fn durable_len(&self) -> u64 {
        self.verified.map_or(self.len, |v| v.min(self.len))
    }
    /// The caller checked the segments of what arrived: `Some(n)`, the first
    /// `n` bytes are authentic (only they become the resume offset after a
    /// crash); None: no segment rule (a legacy file, or the key is unknown).
    pub fn set_verified(&mut self, n: Option<u64>) {
        self.verified = n;
    }
    /// What [`Incoming::set_verified`] was last given (None: no segment
    /// rule). Never more than `offset()` once the write of those bytes is done.
    pub fn verified(&self) -> Option<u64> {
        self.verified
    }
    /// Read back `buf.len()` bytes of the part at `off` (checking a part
    /// again when a download resumes).
    pub fn read_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        let f = self.file.as_ref().ok_or_else(|| bad_input("download closed"))?;
        pack::read_at(f, buf, off)
    }
    /// Cut the part back to its first `n` bytes (a resumed part whose tail
    /// did not verify), durably recorded.
    pub fn truncate(&mut self, n: u64) -> std::io::Result<()> {
        if n >= self.len {
            return Ok(());
        }
        let f = self.file.as_mut().ok_or_else(|| bad_input("download closed"))?;
        f.set_len(n)?;
        f.seek(SeekFrom::Start(n))?;
        self.len = n;
        self.inner.fsync(f)?;
        write_part_len(&self.len_path, n)?;
        self.inner.fsync_path(&self.len_path)?;
        self.unsynced = 0;
        Ok(())
    }
    /// All bytes are here: fsync and move into place (originals) or append
    /// to the pack (previews). The caller verified the total length.
    pub fn finish(self) -> std::io::Result<()> {
        self.finish_if(|_, _| true).map(|_| ())
    }
    /// The same, but only if `keep` accepts the complete file (the sync
    /// engine checks it with the item's file key first, streaming: it gets
    /// the fsynced part to read at positions, and its length); otherwise the
    /// download is dropped. Returns whether it was kept.
    pub fn finish_if(mut self, keep: impl FnOnce(&File, u64) -> bool) -> std::io::Result<bool> {
        let f = self.file.take().ok_or_else(|| bad_input("download closed"))?;
        let res = (|| {
            self.inner.fsync(&f)?;
            drop(f);
            let r = File::open(&self.path)?;
            let n = r.metadata()?.len();
            if n != self.len {
                return Err(std::io::Error::other(format!("partial file has {n} bytes, expected {}", self.len)));
            }
            if !keep(&r, n) {
                return Ok(false);
            }
            match self.kind {
                BlobKind::Thumb => {
                    let mut bytes = vec![0u8; n as usize];
                    pack::read_at(&r, &mut bytes, 0)?;
                    drop(r);
                    self.inner.pack.put(&self.id, &bytes, pack::SEALED)?;
                    let _ = std::fs::remove_file(quarantine_path(&self.inner.dir, &self.id, BlobKind::Thumb));
                }
                BlobKind::Original => {
                    drop(r);
                    self.inner.place_original(&self.path, &self.id)?
                }
            }
            Ok(true)
        })();
        let _ = std::fs::remove_file(&self.len_path); // the record first: never a record without its part
        let _ = std::fs::remove_file(&self.path);
        self.inner.blob_result("download", self.len, res)
    }
    /// Give up and delete what was received.
    pub fn abort(mut self) {
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.len_path);
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for Incoming {
    /// Put down (driver stopped, kept for later): what arrived becomes the
    /// resume offset.
    fn drop(&mut self) {
        if self.file.is_some() && self.unsynced > 0 {
            let _ = self.checkpoint();
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod space_tests;
#[cfg(test)]
mod kept_tests;
#[cfg(test)]
mod backup_tests;

/// Library folders this process has open (by `disk::path_key`).
static OPEN_HERE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

struct Held(String);

impl Held {
    fn new(k: String) -> Held {
        lock(&OPEN_HERE).insert(k.clone());
        Held(k)
    }
    /// A read-only open: not registered (it does not keep a writer waiting).
    fn shared(_k: String) -> Held {
        Held(String::new())
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            lock(&OPEN_HERE).remove(&self.0);
        }
    }
}

/// Ids of the originals in `files/` (`<id>.bin`).
fn list_originals(dir: &Path) -> HashSet<String> {
    let mut originals = HashSet::new();
    if let Ok(shards) = std::fs::read_dir(dir.join("files")) {
        for s in shards.flatten() {
            if let Ok(rd) = std::fs::read_dir(s.path()) {
                for e in rd.flatten() {
                    if let Some(id) = e.file_name().to_string_lossy().strip_suffix(".bin") {
                        originals.insert(id.to_string());
                    }
                }
            }
        }
    }
    originals
}
