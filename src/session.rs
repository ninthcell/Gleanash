//! The open library: a local store on this computer,
//! with nothing between the window and the disk.
//!
//! [`Session`] is the one place that owns the [`Store`]. It holds the keys
//! (library key + folder passwords entered in this session), merges the
//! sealed sibling versions into the plain view the window shows
//! (`merge::view`), and turns every user action into one commit of new
//! versions made with the `merge` edit helpers (HLC-stamped), so concurrent
//! edits from other devices merge field by field instead of conflicting.
//!
//! Live sync (`sync.rs`): the engine (`gleanash_sync::native::Node`) works
//! on the same [`Store`] and applies remote deltas to it directly. The store
//! then reports `Event::Applied`; the watcher thread started with the session
//! re-merges once per burst and tells the window only what changed. Nothing
//! else applies remote changes, so nothing is applied twice. The watcher also
//! follows device-id rotations.
//!
//! Merging is incremental (P5): `merge::Merger` keeps each record's merged
//! document by its version set; a refresh decrypts and parses only the
//! records that commits and applied deltas reported, and tells the window
//! only the items that moved. A change of the folder structure, a lock, the
//! vaults or the open keys places every item again from the kept documents
//! (no decryption).

use crate::crypto::{self, Key, Keys};
use crate::member::Ring;
use crate::i18n::tr;
use gleanash_core::{board, clip, link};
use gleanash_core::cite::Cite;
use gleanash_core::dedupe;
use gleanash_core::member::carry;
use gleanash_core::merge::{self, kind, DeviceDoc, FileInfo, FolderDoc, ItemDoc, MetaDoc, Tree, VaultDoc, LIBRARY};
use gleanash_core::wire::Role;
use gleanash_core::{Clock, Dot, Op, Record, Replica, Version};
use gleanash_shared::{clean_tag, mime_for_ext, BatchRequest, Folder, FolderRequest, Item, ItemPatch, Library};
use gleanash_store::{now_ms, BlobKind, Event, KeyBundle, Options, Store};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::Duration;

pub type Res<T> = Result<T, String>;

/// The picture of a new clip ([`Session::add_clip`]): what it is, and its bytes (JPEG/PNG).
#[derive(Clone, Debug, Default)]
pub struct ClipPreview {
    pub width: u32,
    pub height: u32,
    pub palette: Vec<[u8; 3]>,
    /// The share of each palette colour, percent (empty = not known).
    pub palette_w: Vec<u8>,
    pub bytes: Vec<u8>,
}

/// Why [`Session::add_clip`] did nothing: the request is wrong, or the work failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipFail {
    Clip(clip::ClipError),
    Other(String),
}

impl From<clip::ClipError> for ClipFail {
    fn from(e: clip::ClipError) -> ClipFail {
        ClipFail::Clip(e)
    }
}

impl From<String> for ClipFail {
    fn from(e: String) -> ClipFail {
        ClipFail::Other(e)
    }
}

/// Why a board command did nothing: the request is wrong, or the work failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardFail {
    Board(board::BoardError),
    Other(String),
}

impl From<board::BoardError> for BoardFail {
    fn from(e: board::BoardError) -> BoardFail {
        BoardFail::Board(e)
    }
}

impl From<String> for BoardFail {
    fn from(e: String) -> BoardFail {
        BoardFail::Other(e)
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the person reads when another Gleanash (another build, another
/// profile or computer) has the library folder open: the
/// store's lock file (D8).
pub fn in_use_text() -> &'static str {
    tr("이 스크랩북 폴더는 다른 Gleanash(다른 창, 프로필 또는 컴퓨터)에서 이미 열려 있습니다. 그쪽을 닫은 뒤 다시 여세요")
}

fn store_err(e: gleanash_store::Error) -> String {
    match e {
        gleanash_store::Error::InUse => in_use_text().to_string(),
        gleanash_store::Error::Full(f) => crate::safety::full_text(&f, false),
        gleanash_store::Error::ReadOnly => tr("디스크 공간이 부족해 스크랩북을 읽기 전용으로 열었습니다. 공간을 비운 뒤 다시 여세요").to_string(),
        gleanash_store::Error::Unfinished => tr("이 폴더에는 만들다 멈춘 새 스크랩북이 있습니다. 폴더를 비우고 다시 만드세요").to_string(),
        e => e.to_string(),
    }
}

pub(crate) fn store_err_pub(e: gleanash_store::Error) -> String {
    store_err(e)
}

pub use crate::sync::PeerStatus;

/// In the library folder while a password change is between its commit and
/// keys.json (`Session::change_password_commit`).
const PENDING_KEYS: &str = "keys.json.new";

/// A password of a folder that is no longer current, still needed by some
/// items (another device sealed them with it before it saw the change).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OldKey {
    pub kid: String,
    pub folder: String,
    pub folder_name: String,
    pub items: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceRow {
    pub id: String,
    pub doc: DeviceDoc,
    pub this: bool,
    /// The member id the device record names (§13; field `member`).
    pub member: Option<String>,
    /// The relay the device record says this device syncs on (field `relay`);
    /// empty: not told (an old build, or no sync done yet).
    pub relay: String,
    /// The stamp of that field, to find a member's newest record.
    pub relay_stamp: String,
}

/// Everything besides items and folders the window shows about the library.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub dir: PathBuf,
    pub device: String,
    /// Items of locked folders whose password was not entered.
    pub hidden: usize,
    /// Records that cannot be opened although their key is open.
    pub broken: usize,
    pub needs_key: Vec<OldKey>,
    /// Folders whose current password is open in this session.
    pub unlocked: HashSet<String>,
    /// Items with concurrent versions shown merged (id → count).
    pub siblings: HashMap<String, usize>,
    pub devices: Vec<DeviceRow>,
}

/// One refresh of the window's model: changed items only, unless `full`.
#[derive(Clone, Debug, Default)]
pub struct Update {
    pub full: bool,
    pub name: String,
    pub folders: Vec<Folder>,
    pub items: Vec<Item>,
    pub removed: Vec<String>,
    /// Entries now shown under another id (merged with a smaller one, or
    /// their representative deleted): selection and open views follow.
    pub replaced: Vec<(String, String)>,
    pub info: Info,
}

/// Element operations on entries (`Session::edit`); absent = unchanged.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ItemEdit {
    pub name: Option<String>,
    pub star: Option<u8>,
    pub annotation: Option<String>,
    pub url: Option<String>,
    pub add_tags: Vec<String>,
    pub remove_tags: Vec<String>,
    pub add_folders: Vec<String>,
    pub remove_folders: Vec<String>,
    /// Only in this folder ("" = in none).
    pub move_folder: Option<String>,
    /// Into (true) or out of (false) the trash.
    pub trash: Option<bool>,
}

/// What the session tells the window (also from its own threads).
pub type Notify = Box<dyn Fn(crate::backend::Reply) + Send + Sync>;

#[derive(Default)]
struct Shown {
    /// The entries as shown (by entry id).
    items: HashMap<String, Item>,
    /// Records of merged entries other than the representative, each with
    /// its own file fields (blob checks and transfers are per record).
    members: HashMap<String, Item>,
    /// The open folder keys at the last update (shown as unlocked folders).
    keys: BTreeSet<String>,
    name: String,
    folders: Vec<Folder>,
    info: Info,
    sent: bool,
}

/// A library folder opened but not unlocked yet (password or remembered key).
pub struct Locked {
    pub store: Store,
    pub bundle: KeyBundle,
    pub app: PathBuf,
}

impl Locked {
    pub fn open(dir: &Path, app_data: &Path) -> Res<Locked> {
        // A drive too full to open for writing: open read-only, say so
        // nothing is written then.
        let store = match Store::open(dir, app_data, crate::hostid::store_options()) {
            Err(e) if e.is_full() => Store::open_read_only(dir, Options::default()).map_err(store_err)?,
            r => r.map_err(store_err)?,
        };
        let bundle = store.keys().map_err(store_err)?;
        // A move into another epoch cut short: the path that fits the store.
        crate::member::KeyRing::settle(dir, &store.label());
        Ok(Locked { store, bundle, app: app_data.to_path_buf() })
    }
    pub fn dir(&self) -> PathBuf {
        self.store.dir().to_path_buf()
    }
    pub fn lib_id(&self) -> String {
        self.store.lib_id()
    }
    /// The library keys from the password (slow: key derivation): the ring of
    /// every key epoch on this folder's path (§13.7: the bundle's base, then
    /// the forward links of `keyring.json`).
    pub fn key_for(&self, password: &str) -> Res<Ring> {
        crate::member::open_with_password(password, &self.lib_id(), &self.bundle, &crate::member::KeyRing::load(&self.dir())).map_err(|e| {
            // A password change here was cut short between its commit and
            // keys.json (VERIFY_FINDINGS D2, Keys.lean `crash_window`): say so.
            if self.dir().join(PENDING_KEYS).exists() {
                format!("{e}. {}", tr("이 기기에서 비밀번호를 바꾸던 중에 앱이 꺼졌습니다. 이번에는 예전 비밀번호로 여세요. 연 뒤에는 새 비밀번호가 쓰입니다"))
            } else {
                e
            }
        })
    }
    /// Open with a key ring (from the password, or remembered); older rings
    /// are completed from the rekeys this device holds.
    pub fn unlock(self, ring: Ring) -> Res<Arc<Session>> {
        let ring = crate::member::complete_ring(&self.app, &self.store, ring);
        let s = Session::new(self.store, ring, &self.app);
        // A remembered key that does not fit any more must not open a library
        // that then shows nothing: check it on the library record.
        let ok = s.store.with(|rep| rep.record(LIBRARY).map_or(true, |r| r.vers.iter().any(|v| s.open_ver(&s.keys(), r, v).is_some())));
        if !ok {
            return Err(tr("비밀번호가 틀렸습니다").into());
        }
        s.ensure_device();
        s.refresh();
        Ok(s)
    }
}

pub struct Session {
    pub(crate) store: Arc<Store>,
    pub(crate) me: Weak<Session>,
    /// App data (membership file, sync state).
    pub(crate) app: PathBuf,
    /// Membership (member.rs).
    pub(crate) member: crate::member::MemberState,
    keys: RwLock<Keys>,
    pub(crate) clock: Mutex<Clock>,
    /// The merged view, kept up to date record by record. Lock order: the
    /// store's lock, then this one (never the other way round).
    merger: Mutex<merge::Merger>,
    /// Records changed since the last refresh (`.1`: check every record).
    dirty: Mutex<(BTreeSet<String>, bool)>,
    /// The store's events, drained into `dirty` by every refresh: whoever
    /// committed or applied before a refresh, it merges that change.
    events: Mutex<Receiver<Event>>,
    shown: Mutex<Shown>,
    refreshing: Mutex<()>,
    out: Mutex<Option<Notify>>,
    /// The sync engine and what it reports (sync.rs).
    pub(crate) live: crate::sync::LiveState,
    pub(crate) device: Mutex<String>,
    /// The role a new device record of this device starts with: its last record's, else the one the person chose
    /// (`LibSync::role`), else archive. A follow starts with an empty replica, so the record alone cannot tell.
    own_role: Mutex<Role>,
    /// Lifted folders already told about, re-seals already tried.
    told: Mutex<HashSet<String>>,
    resealed: Mutex<HashSet<(String, Vec<Dot>)>>,
    /// Download in the background (off in tests): address-only items, link items
    /// whose address changed, and the better file of a picture that was dropped.
    pub auto_fill: AtomicBool,
    filling: AtomicBool,
    /// Records downloaded for here, each with the address tried (session_link.rs).
    fill_tried: Mutex<HashMap<String, String>>,
    /// Held while a download is written into its records.
    fill_writing: Mutex<()>,
    /// Dropped and pasted pictures to look for a better file for (session_upgrade.rs).
    upgrades: Mutex<session_upgrade::Upgrades>,
    /// Content hashes (and palette shares) of items without them: fill them
    /// in the background (session_dedupe.rs; off in tests).
    pub auto_backfill: AtomicBool,
    backfilling: AtomicBool,
    backfill_tried: Mutex<HashSet<String>>,
    /// Records whose original was not here at the last look, and when that was.
    backfill_absent: Mutex<(HashSet<String>, Option<std::time::Instant>)>,
    /// Palette shares of items without them, filled with `auto_backfill`
    /// (session_dedupe.rs).
    shares: session_dedupe::SharesState,
    /// Date taken of items without one, filled with `auto_backfill`
    /// (session_dedupe.rs).
    taken: session_dedupe::TakenState,
    /// Downloads a web address (replaceable in tests).
    pub fetcher: Mutex<session_link::Fetcher>,
    stop: AtomicBool,
    /// Out of space, backup (safety.rs).
    pub(crate) safety: crate::safety::SafetyState,
}

impl Session {
    fn new(store: Store, ring: Ring, app: &Path) -> Arc<Session> {
        let dev = store.device();
        let dk = *ring.last().expect("a key");
        let events = Mutex::new(store.subscribe());
        let s = Arc::new_cyclic(|me| Session {
            clock: Mutex::new(Clock::new(dev.clone())),
            device: Mutex::new(store.rotated_on_open().map(|s| s.to_string()).unwrap_or_else(|| dev.clone())),
            own_role: Mutex::new(crate::sync::LibSync::role_of(app, store.dir()).unwrap_or(Role::Archive)),
            store: Arc::new(store),
            me: me.clone(),
            app: app.to_path_buf(),
            member: Default::default(),
            keys: RwLock::new(Keys { dk, ring, ..Default::default() }),
            merger: Mutex::new(merge::Merger::new()),
            dirty: Mutex::new((BTreeSet::new(), true)),
            events,
            shown: Mutex::new(Shown::default()),
            refreshing: Mutex::new(()),
            live: Default::default(),
            out: Mutex::new(None),
            told: Mutex::new(HashSet::new()),
            resealed: Mutex::new(HashSet::new()),
            auto_fill: AtomicBool::new(false),
            filling: AtomicBool::new(false),
            fill_tried: Mutex::new(HashMap::new()),
            fill_writing: Mutex::new(()),
            upgrades: Default::default(),
            auto_backfill: AtomicBool::new(false),
            backfilling: AtomicBool::new(false),
            backfill_tried: Mutex::new(HashSet::new()),
            backfill_absent: Mutex::new((HashSet::new(), None)),
            shares: Default::default(),
            taken: Default::default(),
            fetcher: Mutex::new(Arc::new(|url, gate| crate::fetch::fetch_page_with(url, true, gate))),
            stop: AtomicBool::new(false),
            safety: Default::default(),
        });
        s.watch();
        crate::member::attach(&s);
        s
    }

    /// Make a new library in an empty folder (§5.1): library id, library key,
    /// password bundle, the library record and this device.
    pub fn create(dir: &Path, app_data: &Path, name: &str, password: &str) -> Res<Arc<Session>> {
        Session::create_as(dir, app_data, name, password, None)
    }

    /// [`Session::create`] on a device whose role the person chose (`None`: an archive).
    pub fn create_as(dir: &Path, app_data: &Path, name: &str, password: &str, role: Option<Role>) -> Res<Arc<Session>> {
        Session::create_with(dir, app_data, name, password, false, role)
    }

    /// [`Session::create`] for a library that is filled before it is used (`newlib`: a new library from a
    /// backup or from another library): the folder is no library until [`Session::finish_building`].
    pub(crate) fn create_building(dir: &Path, app_data: &Path, name: &str, password: &str) -> Res<Arc<Session>> {
        Session::create_with(dir, app_data, name, password, true, None)
    }

    /// The library is whole: take the mark off the folder.
    pub(crate) fn finish_building(&self) -> Res<()> {
        self.store.finish_building().map_err(store_err)
    }

    fn create_with(dir: &Path, app_data: &Path, name: &str, password: &str, building: bool, role: Option<Role>) -> Res<Arc<Session>> {
        let dk: Key = crypto::random();
        let bundle = crypto::new_bundle(password, &dk);
        // The library id names its root's signing key (§13.9: no member can
        // plant another root); this device's identity is made with it.
        let ident = crate::member::Ident::generate();
        let lib = gleanash_core::member::bound_lib_id(&ident.sign_public()).ok_or("identity")?;
        let store = if building {
            Store::create_building(dir, app_data, &lib, &bundle, crate::hostid::store_options())
        } else {
            Store::create(dir, app_data, &lib, &bundle, crate::hostid::store_options())
        }
        .map_err(store_err)?;
        crate::member::new_root(app_data, dir, &lib, &dk, &ident)?;
        // Before the first device record is made: a cache never says "archive", not even once.
        crate::sync::LibSync::set_role(app_data, dir, role);
        let s = Session::new(store, vec![dk], app_data);
        let b = serde_json::to_value(&bundle).unwrap_or_default();
        let n = if name.trim().is_empty() { tr("내 스크랩북").to_string() } else { name.trim().to_string() };
        s.edit_meta(LIBRARY, kind::META, &mut |m, c, now| {
            m.set("name", n.clone().into(), c, now);
            m.set("keys", b.clone(), c, now);
            Ok(())
        })?;
        s.ensure_device();
        s.refresh();
        Ok(s)
    }

    /// A library as made before §13 (tests of §13.9): a random id, no
    /// membership file (the first open makes a self-signed card).
    #[cfg(test)]
    pub fn create_legacy(dir: &Path, app_data: &Path, name: &str, password: &str) -> Res<Arc<Session>> {
        let dk: Key = crypto::random();
        let bundle = crypto::new_bundle(password, &dk);
        let store = Store::create(dir, app_data, &gleanash_store::new_id(), &bundle, crate::hostid::store_options()).map_err(store_err)?;
        let s = Session::new(store, vec![dk], app_data);
        let b = serde_json::to_value(&bundle).unwrap_or_default();
        s.edit_meta(LIBRARY, kind::META, &mut |m, c, now| {
            m.set("name", name.into(), c, now);
            m.set("keys", b.clone(), c, now);
            Ok(())
        })?;
        s.ensure_device();
        s.refresh();
        Ok(s)
    }

    /// The library keys `password` opens from what pairing brought. After a
    /// 연결 끊기 the library's bundle stops short of the path, and the offering
    /// device adds one of its epoch (`ring`).
    pub(crate) fn open_offer(offer: &crate::pairing::JoinOffer, password: &str) -> Res<crate::member::Ring> {
        let by = offer.extra.get("ring").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_else(|| offer.keys.clone());
        crate::member::open_with_password(password, &offer.lib, &by, &crate::member::KeyRing::from_offer(&offer.extra))
    }

    /// Join a library from another device (§5.2, after pairing): a new
    /// empty store with the library's id and password bundle. Everything
    /// else, the library record included, arrives from the peers.
    pub fn create_joined(dir: &Path, app_data: &Path, offer: &crate::pairing::JoinOffer, password: &str) -> Res<Arc<Session>> {
        Session::create_joined_as(dir, app_data, offer, password, None)
    }

    /// [`Session::create_joined`] on a device whose role the person chose (`None`: an archive).
    pub fn create_joined_as(dir: &Path, app_data: &Path, offer: &crate::pairing::JoinOffer, password: &str, role: Option<Role>) -> Res<Arc<Session>> {
        let ring = Session::open_offer(offer, password)?;
        let (e, cuts, fps) = crate::member::joined_epoch(&offer.extra);
        let start = gleanash_store::Start { epoch: e, cuts, fps, log: vec![] };
        let store = Store::create_in(dir, app_data, &offer.lib, &offer.keys, crate::hostid::store_options(), start).map_err(store_err)?;
        crate::member::joined(app_data, dir, &offer.lib, &ring, offer)?;
        crate::sync::LibSync::set_role(app_data, dir, role);
        let s = Session::new(store, ring, app_data);
        s.ensure_device();
        s.refresh();
        Ok(s)
    }

}

impl Session {
    /// The local store (the sync engine works on the same one). Its exposing
    /// calls may fsync: keep them off the window's thread.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// `Ok`: every change made here so far is on the disk for good. A change answers before that, and also when the disk had
    /// no room for it (it is in memory then and written once there is some): who deletes the source of an add asks here first.
    pub fn settle(&self) -> Res<()> {
        self.store.flush_now().map_err(|e| self.store.full().map_or_else(|| store_err(e), |f| crate::safety::full_text(&f, false)))
    }
}

impl Session {
    /// Start telling the window (replies wake it).
    pub fn attach(&self, notify: Notify) {
        *lock(&self.out) = Some(notify);
        self.refresh_full();
        self.publish_status(true);
    }

    /// Re-merge after every remote change (the engine's applies) and follow
    /// device-id rotations; runs from the start, window or not.
    fn watch(&self) {
        let rx = self.store.subscribe();
        let me = self.me.clone();
        std::thread::Builder::new()
            .name("session-watch".into())
            .spawn(move || loop {
                let ev = rx.recv_timeout(Duration::from_millis(500));
                let Some(s) = me.upgrade() else { return };
                if s.stop.load(Ordering::Relaxed) {
                    return;
                }
                let mut again = false;
                let mut applied = false;
                let mut handle = |e: Event| match e {
                    Event::Applied { ids } => {
                        s.mark(ids);
                        again = true;
                        applied = true;
                    }
                    Event::Rotated { device } => {
                        lock(&s.clock).set_device(device);
                        // A follow or an issue moves this device's entry
                        // itself, in order: after the new keys, and the old
                        // entry once the base is in (`move_device_entry`).
                        // Done here too, it raced with them (a blank entry
                        // of role cache, or a late delete of the old one).
                        if !s.member_moves_device() {
                            s.ensure_device();
                        }
                        again = true;
                    }
                    // Local commits are merged by their caller at once; one
                    // made elsewhere (none today) is caught here. Already
                    // merged ids cost a comparison of their versions.
                    Event::Committed { ids } => {
                        s.mark(ids);
                        again = true;
                    }
                    Event::Durable { .. } => {}
                };
                crate::safety::tick(&s);
                match ev {
                    Ok(e) => {
                        handle(e);
                        // Let the rest of a burst (a delta in many pieces) arrive.
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                // Coalesce a burst (a delta in many pieces) into one re-merge.
                while let Ok(e) = rx.try_recv() {
                    handle(e);
                }
                if again {
                    s.refresh();
                    if applied {
                        // What a later follow may carry.
                        s.note_seen();
                        // Own edits held after a follow may find their record now (G8).
                        s.retry_held();
                    }
                }
            })
            .ok();
    }

    /// The window goes away: stop syncing and telling it (the store is
    /// closed when the last owner lets go).
    pub fn detach(&self) {
        self.stop_sync();
        *lock(&self.out) = None;
    }

    pub fn emit(&self, r: crate::backend::Reply) {
        if let Some(f) = lock(&self.out).as_ref() {
            f(r);
        }
    }

    // ---------------------------------------------------------------- reading

    pub(crate) fn keys(&self) -> Keys {
        self.keys.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub(crate) fn keys_mut(&self) -> std::sync::RwLockWriteGuard<'_, Keys> {
        self.keys.write().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn edit_meta_pub(&self, id: &str, knd: &str, f: &mut dyn FnMut(&mut MetaDoc, &mut Clock, u64) -> Res<()>) -> Res<()> {
        self.edit_meta(id, knd, f)
    }
    pub fn dir(&self) -> PathBuf {
        self.store.dir().to_path_buf()
    }
    pub fn lib_id(&self) -> String {
        self.store.lib_id()
    }
    /// The library keys of every epoch on this device's path (remembered by DPAPI).
    pub fn data_key(&self) -> Ring {
        let k = self.keys();
        if k.ring.is_empty() {
            vec![k.dk]
        } else {
            k.ring
        }
    }
    /// The current library key.
    pub(crate) fn dk(&self) -> Key {
        self.keys().dk
    }

    pub(crate) fn open_ver(&self, keys: &Keys, rec: &Record, ver: &Version) -> Option<String> {
        let k = keys.for_version(ver.k.as_deref(), ver.e)?;
        crypto::open_record(k, &rec.kind, &rec.id, &ver.v)
    }

    /// The merged plaintext of a live record (the own-edit log diffs a
    /// commit against it). None: write-once kinds, or not readable here.
    pub(crate) fn merged_plain(&self, keys: &Keys, r: &Record) -> Option<String> {
        let mut open = |rec: &Record, v: &Version| self.open_ver(keys, rec, v);
        match r.kind.as_str() {
            kind::ITEM => serde_json::to_string(&merge::merge_item(&merge::decode::<ItemDoc>(r, &mut open)?)?).ok(),
            kind::FOLDER => serde_json::to_string(&merge::merge_folder(&merge::decode::<FolderDoc>(r, &mut open)?)?).ok(),
            kind::VAULT | gleanash_core::MEMBER => None,
            _ => serde_json::to_string(&merge::merge_meta(&merge::decode::<MetaDoc>(r, &mut open)?)?.0).ok(),
        }
    }

    /// The merged item (decrypted again: the merger keeps only its view).
    fn item_doc(&self, keys: &Keys, rep: &Replica, id: &str) -> Res<ItemDoc> {
        let r = rep.record(id).filter(|r| r.is_live()).ok_or(tr("항목이 없습니다"))?;
        let open: BTreeSet<String> = keys.vaults.keys().cloned().collect();
        if !merge::readable(&r.vers, &open) {
            return Err(tr("잠긴 폴더를 먼저 열어 주세요").into());
        }
        let sibs = merge::decode::<ItemDoc>(r, &mut |rec, v| self.open_ver(keys, rec, v)).ok_or(tr("잠긴 폴더를 먼저 열어 주세요"))?;
        merge::merge_item(&sibs).ok_or_else(|| tr("항목이 없습니다").to_string())
    }

    pub(crate) fn folder_docs_pub(&self, keys: &Keys, rep: &Replica) -> BTreeMap<String, (FolderDoc, usize)> {
        self.folder_docs(keys, rep)
    }

    pub(crate) fn clock_pub(&self) -> MutexGuard<'_, Clock> {
        lock(&self.clock)
    }

    fn folder_docs(&self, keys: &Keys, rep: &Replica) -> BTreeMap<String, (FolderDoc, usize)> {
        let m = lock(&self.merger);
        rep.records()
            .filter(|r| r.is_live() && r.kind == kind::FOLDER)
            .filter_map(|r| {
                let d = match m.folder(r) {
                    Some(d) => Some(d.clone()),
                    None => merge::decode::<FolderDoc>(r, &mut |rec, v| self.open_ver(keys, rec, v)).and_then(|s| merge::merge_folder(&s)),
                };
                d.map(|d| (r.id.clone(), (d, r.vers.len())))
            })
            .collect()
    }

    fn meta_doc(&self, keys: &Keys, rep: &Replica, id: &str) -> Option<MetaDoc> {
        let r = rep.record(id).filter(|r| r.is_live())?;
        if let Some(d) = lock(&self.merger).meta(r) {
            return Some(d.clone());
        }
        merge::decode::<MetaDoc>(r, &mut |rec, v| self.open_ver(keys, rec, v)).and_then(|s| merge::merge_meta(&s)).map(|m| m.0)
    }

    /// [`Self::meta_doc`] without the merger's cache: what is on disk now.
    fn meta_doc_disk(&self, keys: &Keys, rep: &Replica, id: &str) -> Option<MetaDoc> {
        let r = rep.record(id).filter(|r| r.is_live())?;
        merge::decode::<MetaDoc>(r, &mut |rec, v| self.open_ver(keys, rec, v)).and_then(|s| merge::merge_meta(&s)).map(|m| m.0)
    }

    /// The window's model right now (tests, the screenshot mode).
    pub fn library(&self) -> Library {
        let s = lock(&self.shown);
        let mut items: Vec<Item> = s.items.values().cloned().collect();
        items.sort_by(|a, b| a.added.cmp(&b.added).then(a.id.cmp(&b.id)));
        let mut lib = Library { name: s.name.clone(), folders: s.folders.clone(), items, ..Default::default() };
        lib.reindex();
        lib
    }
    /// The entry shown as `id`, or for a record merged into another entry,
    /// that record as it would show alone (its own id and file fields: the
    /// sync engine checks blobs per record).
    pub(crate) fn item_of(&self, id: &str) -> Option<Item> {
        let s = lock(&self.shown);
        s.items.get(id).or_else(|| s.members.get(id)).cloned()
    }
    /// Something of [`Session::item_of`], without a copy of the whole.
    pub(crate) fn peek<R>(&self, id: &str, f: impl FnOnce(&Item) -> R) -> Option<R> {
        let s = lock(&self.shown);
        s.items.get(id).or_else(|| s.members.get(id)).map(f)
    }
    pub(crate) fn info_devices(&self) -> Vec<DeviceRow> {
        lock(&self.shown).info.devices.clone()
    }
    #[allow(dead_code)]
    pub fn info(&self) -> Info {
        lock(&self.shown).info.clone()
    }
    #[allow(dead_code)]
    pub fn view(&self) -> merge::View {
        lock(&self.merger).view().clone()
    }
    /// The merged folder tree and the vaults (cheap; no items).
    fn tree(&self) -> (Tree, BTreeMap<String, VaultDoc>) {
        let m = lock(&self.merger);
        (m.view().tree.clone(), m.view().vaults.clone())
    }

    // ---------------------------------------------------------------- merging into the window's model

    /// Records changed (merged at the next refresh).
    pub(crate) fn mark(&self, ids: impl IntoIterator<Item = String>) {
        lock(&self.dirty).0.extend(ids);
    }

    pub fn refresh_full(&self) {
        lock(&self.shown).sent = false;
        lock(&self.dirty).1 = true;
        self.refresh();
    }

    /// Bring the merged view up to date with what changed and tell the window
    /// what moved. Runs the one automatic write (§3.4 re-seal) and adopts a
    /// password bundle changed on another device.
    pub fn refresh(&self) {
        let _g = lock(&self.refreshing);
        let mut ch = merge::Changes::default();
        let mut keys = self.keys();
        for _ in 0..3 {
            keys = self.keys();
            let open: BTreeSet<String> = keys.vaults.keys().cloned().collect();
            while let Ok(e) = lock(&self.events).try_recv() {
                if let Event::Committed { ids } | Event::Applied { ids } = e {
                    self.mark(ids);
                }
            }
            let (ids, all) = std::mem::take(&mut *lock(&self.dirty));
            let c = self.store.with(|rep| {
                let mut m = lock(&self.merger);
                if all {
                    m.update(rep, None, &open, |rec, ver| self.open_ver(&keys, rec, ver))
                } else {
                    m.update(rep, Some(&mut ids.iter().map(String::as_str)), &open, |rec, ver| self.open_ver(&keys, rec, ver))
                }
            });
            ch.full |= c.full;
            ch.tree |= c.tree;
            ch.meta |= c.meta;
            ch.items.extend(c.items);
            ch.entries.extend(c.entries);
            for (a, b) in c.replaced {
                // Chains within one refresh (a -> b, then b -> x) end at the last.
                for v in ch.replaced.values_mut().filter(|v| **v == a) {
                    *v = b.clone();
                }
                ch.replaced.insert(a, b);
            }
            let reseal: BTreeMap<String, Option<String>> = lock(&self.merger).view().reseal.clone();
            if !reseal.is_empty() && self.reseal(&reseal) {
                continue; // the re-sealed versions are merged once more
            }
            break;
        }
        let (sent, same_keys) = { let s = lock(&self.shown); (s.sent, s.keys.len() == keys.vaults.len() && s.keys.iter().all(|k| keys.vaults.contains_key(k))) };
        if !ch.is_empty() || !sent || !same_keys {
            self.show(&ch, &keys);
        }
        if ch.full || ch.meta {
            self.adopt_bundle();
            self.follow_relay();
        }
        if self.auto_fill.load(Ordering::Relaxed) && (ch.full || !ch.items.is_empty()) {
            self.fill_in_background();
        }
        if self.auto_backfill.load(Ordering::Relaxed) {
            self.backfill_in_background(&ch);
            self.backfill_shares_in_background(&ch);
            self.backfill_taken_in_background(&ch);
        }
    }

    /// Update the window's model with what moved (everything when the window
    /// has not had the library yet) and send it.
    fn show(&self, ch: &merge::Changes, keys: &Keys) {
        let dev = self.store.device();
        let devices: BTreeSet<String> = self.store.with(|r| r.records().filter(|x| x.kind == kind::DEVICE && x.is_live()).map(|x| x.id.clone()).collect());
        let m = lock(&self.merger);
        let view = m.view();
        let mut s = lock(&self.shown);
        let full = !s.sent || ch.full;
        // Items: the ones that moved (all of them the first time).
        let mut changed: Vec<Item> = vec![];
        let mut removed: Vec<String> = vec![];
        let mut rekeyed: Vec<String> = vec![];
        let mut sib = std::mem::take(&mut s.info.siblings);
        let sib_before = sib.len();
        let mut sib_changed = false;
        // The file key a record had (an entry's file fields are its representative's).
        let old_fk = |s: &Shown, id: &str| s.items.get(id).or_else(|| s.members.get(id)).map(|o| o.fk.clone());
        if full {
            let items: HashMap<String, Item> = view.entries().map(|v| (v.id.clone(), item_of(v))).collect();
            let members: HashMap<String, Item> = view.groups.values().flat_map(|g| g.item.members.iter().skip(1)).filter_map(|m| view.items.get(m).map(|v| (m.clone(), item_of(v)))).collect();
            // A new file key for a known item (e.g. two devices filled the same
            // address-only item at once): the blobs held may be the other ones.
            rekeyed = items.iter().chain(members.iter()).filter(|(id, it)| !it.fk.is_empty() && old_fk(&s, id).is_some_and(|o| o != it.fk)).map(|(id, _)| id.clone()).collect();
            let all: HashMap<String, usize> = view.entries().filter(|v| v.siblings > 1).map(|v| (v.id.clone(), v.siblings)).collect();
            sib_changed = all != sib;
            sib = all;
            self.live.index(&items);
            self.live.index_changes(members.iter().map(|(id, it)| (id.clone(), Some((it.has_original(), it.has_thumb && !it.fk.is_empty(), it.size)))).collect());
            s.items = items;
            s.members = members;
        } else {
            let mut kinds = vec![];
            let ids: BTreeSet<&String> = ch.entries.iter().chain(ch.items.iter()).collect();
            for id in ids {
                // Per record: blob kinds and file keys.
                let rec = view.items.get(id);
                kinds.push((id.clone(), rec.map(|v| (v.file.has_original(), v.file.has_preview(), v.file.size))));
                if let Some(v) = rec.filter(|v| !v.file.fk.is_empty()) {
                    if old_fk(&s, id).is_some_and(|o| o != v.file.fk) {
                        rekeyed.push(id.clone());
                    }
                }
                match view.rep_of.get(id).filter(|r| *r != id).and(rec) {
                    Some(v) => {
                        s.members.insert(id.clone(), item_of(v));
                    }
                    None => {
                        s.members.remove(id);
                    }
                }
                // The entry shown under this id.
                match view.entry(id) {
                    Some(v) => {
                        let it = item_of(v);
                        let was = if v.siblings > 1 { sib.insert(id.clone(), v.siblings) } else { sib.remove(id) };
                        sib_changed |= was != (v.siblings > 1).then_some(v.siblings);
                        if s.items.get(id) == Some(&it) {
                            continue;
                        }
                        s.items.insert(id.clone(), it.clone());
                        changed.push(it);
                    }
                    None => {
                        sib_changed |= sib.remove(id).is_some();
                        if s.items.remove(id).is_some() {
                            removed.push(id.clone());
                        }
                    }
                }
            }
            self.live.index_changes(kinds);
        }
        // Everything else (small): name, folders, counts, devices.
        let name = view.meta.get(LIBRARY).and_then(|m| m.get("name")).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| tr("내 스크랩북").into());
        let folders: Vec<Folder> = view
            .tree
            .folders
            .values()
            .map(|f| Folder {
                id: f.id.clone(),
                name: f.name.clone(),
                parent: f.parent.clone(),
                color: f.color.clone(),
                created: f.created,
                lock: f.lock.as_ref().map(|k| {
                    let l = view.vaults.get(k).map(|v| v.lock.clone()).unwrap_or_default();
                    gleanash_shared::FolderLock { salt: l.salt, iter: l.iter, check: l.check }
                }),
            })
            .collect();
        let mut info = Info {
            dir: self.dir(),
            device: dev.clone(),
            hidden: view.hidden.len(),
            broken: view.broken.len(),
            unlocked: view.tree.folders.values().filter(|f| f.lock.as_ref().is_some_and(|k| keys.vaults.contains_key(k))).map(|f| f.id.clone()).collect(),
            ..Default::default()
        };
        let mut old: BTreeMap<String, usize> = BTreeMap::new();
        for ks in view.needs_key.values() {
            for k in ks {
                *old.entry(k.clone()).or_default() += 1;
            }
        }
        info.needs_key = old
            .into_iter()
            .map(|(kid, n)| {
                let folder = view.vaults.get(&kid).map(|v| v.folder.clone()).unwrap_or_default();
                let folder_name = view.tree.folders.get(&folder).map(|f| f.name.clone()).unwrap_or_else(|| tr("삭제된 폴더").into());
                OldKey { kid, folder, folder_name, items: n }
            })
            .collect();
        info.devices = view.meta.iter().filter(|(id, _)| devices.contains(*id)).map(|(id, m)| DeviceRow { id: id.clone(), doc: DeviceDoc::from_meta(m), this: *id == dev, member: m.get("member").and_then(|v| v.as_str()).map(String::from), relay: m.get("relay").and_then(|v| v.as_str()).unwrap_or("").into(), relay_stamp: m.h.get("relay").cloned().unwrap_or_default() }).collect();
        info.devices.sort_by(|a, b| b.this.cmp(&a.this).then(a.doc.created.cmp(&b.doc.created)));
        let lifted: Vec<(String, String)> = {
            let mut told = lock(&self.told);
            view.tree.lifted.iter().filter(|f| told.insert((*f).clone())).map(|f| (f.clone(), view.tree.folders.get(f).map(|x| x.name.clone()).unwrap_or_default())).collect()
        };
        drop(m);
        // (`s.info.siblings` is taken out: compare the rest.)
        let info_changed = s.name != name || s.folders != folders || s.info != info || sib_changed || sib.len() != sib_before;
        info.siblings = sib;
        let replaced: Vec<(String, String)> = if full { vec![] } else { ch.replaced.iter().map(|(a, b)| (a.clone(), b.clone())).collect() };
        let mut up = Update { full, name: name.clone(), folders: folders.clone(), info: info.clone(), items: changed, removed, replaced };
        if full {
            up.items = s.items.values().cloned().collect();
        }
        let send = full || !up.items.is_empty() || !up.removed.is_empty() || !up.replaced.is_empty() || info_changed;
        s.name = name;
        s.folders = folders;
        s.info = info;
        s.sent = true;
        s.keys = keys.vaults.keys().cloned().collect();
        let has_out = lock(&self.out).is_some();
        if !has_out {
            s.sent = false;
        }
        drop(s);
        if send && has_out {
            self.emit(crate::backend::Reply::Update(Box::new(up)));
        }
        self.after_show(&rekeyed);
        for (_, n) in lifted {
            self.emit(crate::backend::Reply::Notice(trf!("두 기기에서 폴더를 서로의 안으로 옮겨서 '{0}' 폴더를 맨 위로 꺼냈습니다", n)));
        }
    }

    /// §3.4: items sealed with another key than their folder now needs are
    /// sealed once more with the right one. Returns whether anything was written.
    fn reseal(&self, reseal: &BTreeMap<String, Option<String>>) -> bool {
        let keys = self.keys();
        let want: Vec<(String, Option<String>, Vec<Dot>)> = self.store.with(|rep| {
            reseal.iter().filter_map(|(id, k)| rep.record(id).map(|r| (id.clone(), k.clone(), r.vers.iter().map(|v| v.dot.clone()).collect()))).collect()
        });
        let want: Vec<_> = {
            let mut tried = lock(&self.resealed);
            want.into_iter().filter(|(id, _, dots)| tried.insert((id.clone(), dots.clone()))).collect()
        };
        if want.is_empty() {
            return false;
        }
        let r = self.commit_with(|rep| -> Res<Vec<Op>> {
            let mut ops = vec![];
            for (id, k, dots) in &want {
                let Some(rec) = rep.record(id) else { continue };
                if rec.vers.iter().map(|v| &v.dot).ne(dots.iter()) {
                    continue; // changed meanwhile; the next merge decides again
                }
                let Ok(doc) = self.item_doc(&keys, rep, id) else { continue };
                if let Ok(op) = item_op(&keys, id, &doc, k.as_deref()) {
                    ops.push(op);
                }
            }
            Ok(ops)
        });
        matches!(r, Ok(Ok(ids)) if !ids.is_empty())
    }

    /// The password bundle in the library record is the one that counts
    /// (§5.4): a newer one from another device replaces keys.json.
    fn adopt_bundle(&self) {
        let synced = lock(&self.merger).view().meta.get(LIBRARY).and_then(|m| m.get("keys")).and_then(|v| serde_json::from_value::<KeyBundle>(v.clone()).ok());
        let Some(synced) = synced.filter(|b| !b.wrapped_dk.is_empty()) else { return };
        let pending = self.dir().join(PENDING_KEYS);
        let cur = self.store.keys().ok();
        if cur.as_ref() != Some(&synced) && self.store.replace_keys(&synced).is_ok() {
            // K1: my bundle's base is on a branch I left by following another
            // device's 연결 끊기; that branch's password is the one now.
            let path = crate::member::KeyRing::load(&self.dir()).path;
            let on_path = |b: &KeyBundle| path.iter().any(|e| e.n == b.e && e.id == b.eid);
            // Only the backup key changed (made by a backup, or by a device that rewrapped it): not a new password.
            let same_password = |a: &KeyBundle| (&a.salt, a.iter, &a.wrapped_dk, a.e, &a.eid) == (&synced.salt, synced.iter, &synced.wrapped_dk, synced.e, &synced.eid);
            if cur.as_ref().is_some_and(same_password) && !pending.exists() {
                return;
            }
            let msg = if pending.exists() {
                tr("끝나지 않았던 비밀번호 변경을 마쳤습니다. 다음에 열 때는 새 비밀번호를 쓰세요")
            } else if path.len() > 1 && cur.as_ref().is_some_and(|c| !on_path(c)) && on_path(&synced) {
                tr("다른 기기의 연결 끊기를 따르면서 스크랩북 비밀번호가 그 기기 쪽에서 쓰는 비밀번호로 돌아갔습니다. 다음에 열 때는 그 비밀번호를 쓰세요")
            } else {
                tr("다른 기기에서 스크랩북 비밀번호를 바꿨습니다. 다음에 열 때는 새 비밀번호를 쓰세요")
            };
            self.emit(crate::backend::Reply::Notice(msg.into()));
        }
        if self.store.keys().ok().as_ref() == Some(&synced) {
            let _ = std::fs::remove_file(pending);
        }
    }

    /// The relay this library uses, as its library record says (VERIFY_FINDINGS
    /// D1: with the folder and the password, also without this computer's app
    /// data, the library finds its relay). None: not set there.
    pub fn library_relay(&self) -> Option<String> {
        lock(&self.merger).view().meta.get(LIBRARY).and_then(|m| m.get("relay")).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// Record the library's relay in its library record (sealed, synced).
    pub fn set_library_relay(&self, relay: &str) -> Res<()> {
        let relay = relay.trim().to_string();
        if relay.is_empty() || self.library_relay().as_deref() == Some(relay.as_str()) {
            return Ok(());
        }
        self.edit_meta(LIBRARY, kind::META, &mut |m, c, now| {
            m.set("relay", relay.clone().into(), c, now);
            Ok(())
        })?;
        self.refresh();
        Ok(())
    }

    /// Commit through the store and note what it wrote for the next refresh.
    /// Every commit keeps the own-edit log (§13.4): the merged plaintext
    /// each op was built on and the one it writes go with it.
    pub(crate) fn commit_with<E>(&self, mut f: impl FnMut(&Replica) -> Result<Vec<Op>, E>) -> Result<Result<Vec<String>, E>, gleanash_store::Error> {
        self.commit_with_base(|rep| Ok((f(rep)?, HashMap::new())))
    }

    /// [`Session::commit_with`] where `f` may also say, per record, what the
    /// commit was built on (the plaintext the log diffs the write against)
    /// instead of the record's own merged document. Merged entries need it
    /// an edit writes the entry's merged state to
    /// every record, so against a record's own document the log would take
    /// fields (and stamps) the record got from the entry's other records,
    /// other devices' fields, among them a removed device's post-cut writes
    /// (§13.4: the log holds only what my commits changed). The base given is
    /// then the same write without the user's change (`dedupe::plan_edit`
    /// with no edit): the diff is exactly the user's change.
    pub(crate) fn commit_with_base<E>(&self, mut f: impl FnMut(&Replica) -> Result<(Vec<Op>, HashMap<String, String>), E>) -> Result<Result<Vec<String>, E>, gleanash_store::Error> {
        self.commit_with_log(|rep| f(rep).map(|(ops, base)| (ops, base, HashMap::new())))
    }

    /// [`Session::commit_with_base`] where `f` may also give, per record, the
    /// own-edit log entries to keep instead of the diff (an intent: the
    /// dedupe tidy, `carry::EditOp::Tidy`; an empty list logs nothing).
    pub(crate) fn commit_with_log<E>(&self, mut f: impl FnMut(&Replica) -> Result<(Vec<Op>, HashMap<String, String>, HashMap<String, Vec<carry::EditOp>>), E>) -> Result<Result<Vec<String>, E>, gleanash_store::Error> {
        let keys = self.keys();
        let r = self.store.commit_logged(|rep| {
            let (ops, base, mut instead) = f(rep)?;
            Ok(ops.into_iter().map(|op| {
                let plain = match &op {
                    Op::Put { id, kind, v, k } => gleanash_store::Plain {
                        before: rep.record(id).filter(|r| r.is_live()).and_then(|r| base.get(id).cloned().or_else(|| self.merged_plain(&keys, r))),
                        after: keys.get(k.as_deref()).and_then(|key| crypto::open_record(key, kind, id, v)),
                        instead: instead.remove(id),
                    },
                    Op::Delete { id } => gleanash_store::Plain { instead: instead.remove(id), ..Default::default() },
                };
                (op, plain)
            }).collect())
        });
        if let Ok(Ok(ids)) = &r {
            self.mark(ids.iter().cloned());
        }
        r
    }

    // ---------------------------------------------------------------- writing

    fn after_local(&self, _ids: &[String]) {
        self.refresh();
    }

    /// The records of the entry shown as (or containing) `id`; `[id]` if
    /// it is not shown (yet).
    pub(crate) fn entry_records(&self, id: &str) -> Vec<String> {
        let m = lock(&self.merger);
        let v = m.view();
        match v.shown_as(id) {
            Some(r) => v.members_of(r),
            None => vec![id.to_string()],
        }
    }

    /// Entries `ids` as lists of their records, each entry once.
    fn entry_groups(&self, ids: &[String]) -> Vec<Vec<String>> {
        let mut seen = HashSet::new();
        ids.iter().map(|id| self.entry_records(id)).filter(|g| g.first().is_some_and(|x| seen.insert(x.clone()))).collect()
    }

    /// Change entries (one commit). `f` edits the merged document of each
    /// once; the result goes to every record of the entry (`dedupe::plan_edit`).
    pub fn edit_items(&self, ids: &[String], f: &dyn Fn(&mut ItemDoc, &mut Clock, u64) -> Res<()>) -> Res<Vec<String>> {
        let keys = self.keys();
        let now = now_ms();
        let groups = self.entry_groups(ids);
        let r = self
            .commit_with_base(|rep| -> Res<(Vec<Op>, HashMap<String, String>)> {
                let tree = Tree::build(&self.folder_docs(&keys, rep));
                let mut clock = lock(&self.clock);
                let (mut ops, mut base) = (vec![], HashMap::new());
                for g in &groups {
                    let mut docs = vec![];
                    for id in g.iter().filter(|id| rep.record(id).is_some_and(|r| r.is_live() && r.kind == kind::ITEM)) {
                        docs.push((id.clone(), self.item_doc(&keys, rep, id)?));
                    }
                    if docs.is_empty() {
                        continue;
                    }
                    if docs.len() > 1 {
                        // The own-edit log diffs each record against the
                        // entry's state without the edit (commit_with_base).
                        let (b, _) = dedupe::plan_edit(&docs, &mut clock, now, |_, _, _| ());
                        base.extend(b.into_iter().filter_map(|(id, d)| serde_json::to_string(&d).ok().map(|s| (id, s))));
                    }
                    let (w, r) = dedupe::plan_edit(&docs, &mut clock, now, |d, c, n| f(d, c, n));
                    r?;
                    for (id, doc) in &w {
                        ops.push(item_op(&keys, id, doc, key_for(&tree, doc).as_deref())?);
                    }
                }
                Ok((ops, base))
            })
            .map_err(store_err)??;
        let items: Vec<String> = r.clone();
        self.after_local(&items);
        Ok(r)
    }

    /// Write a preview the window made for entry `id` (a video's frame,
    /// `set_preview` in docs/DESKTOP_IPC.md): sealed under the file key of the
    /// record that owns the entry's file group, and its fields into that
    /// record's own file group. One record, not the whole entry (the other
    /// records of a merged entry keep their own file groups: no record claims
    /// a preview it does not have). False when nothing was written: the entry
    /// already has one (another device may have made a better frame), has no
    /// file, or the record changed meanwhile.
    pub fn set_preview(&self, id: &str, width: u32, height: u32, palette: Vec<[u8; 3]>, palette_w: Vec<u8>, bytes: &[u8]) -> Res<bool> {
        let Some(it) = self.item_of(id) else { return Ok(false) };
        // A board has no synced preview: each device draws its card.
        if it.has_thumb || it.fk.is_empty() || it.board.is_some() {
            return Ok(false);
        }
        let keys = self.keys();
        let target = self
            .entry_records(id)
            .into_iter()
            .find(|rid| self.store.with(|rep| self.item_doc(&keys, rep, rid).is_ok_and(|d| d.file.fk == it.fk)))
            .unwrap_or_else(|| id.to_string());
        let Some(key) = crypto::b64d(&it.fk).and_then(|b| <Key>::try_from(b).ok()) else {
            return Err(tr("파일 키가 잘못되었습니다").into());
        };
        // The preview first: nothing advertises a file that is not durable yet.
        self.store.put_preview(&target, &crypto::seal_file(&key, &target, "thumb", bytes)).map_err(|e| e.to_string())?;
        let now = now_ms();
        let wrote = AtomicBool::new(false);
        self.commit_with(|rep| -> Res<Vec<Op>> {
            let mut d = match self.item_doc(&keys, rep, &target) {
                Ok(d) => d,
                Err(_) => return Ok(vec![]), // gone meanwhile
            };
            if d.file.has_thumb || d.file.fk.is_empty() || d.file.fk != it.fk {
                return Ok(vec![]);
            }
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            let mut f = d.file.clone();
            f.width = width.min(16384);
            f.height = height.min(16384);
            f.set_palette(palette.clone(), palette_w.clone());
            f.has_thumb = true;
            {
                let mut c = lock(&self.clock);
                d.set_file(f, &mut c, now);
            }
            wrote.store(true, Ordering::Relaxed);
            Ok(vec![item_op(&keys, &target, &d, key_for(&tree, &d).as_deref())?])
        })
        .map_err(store_err)??;
        let wrote = wrote.load(Ordering::Relaxed);
        if wrote {
            self.after_local(std::slice::from_ref(&target));
        }
        Ok(wrote)
    }

    /// Write record `id` as a link item: the web
    /// page at `url`, named `title` ("" keeps the name), with the picture `thumb`
    /// of the page (JPEG, PNG, WebP …) as its preview and no original. `id` is a
    /// new id, an address-only item or a link item (its address changed: a new
    /// preview under a new key). One record, one commit, after the preview is
    /// sealed. A new item is in no folder ([`Session::write_link`] takes them).
    /// False when nothing was written: the record holds a file (another device
    /// may have filled it meanwhile) or was deleted.
    pub fn set_link(&self, id: &str, url: &str, title: &str, thumb: Option<&[u8]>) -> Res<bool> {
        let preview = thumb.and_then(crate::backend::make_preview);
        self.write_link(id, LinkWrite { url, name: title, title, preview, ..Default::default() })
    }

    /// [`Session::set_link`] with everything said ([`LinkWrite`]).
    pub(crate) fn write_link(&self, id: &str, w: LinkWrite) -> Res<bool> {
        let LinkWrite { url, name, title, preview, folders, expect, expect_fk, cite } = w;
        let fk: Key = crypto::random();
        let fk_b64 = crypto::b64e(&fk);
        let now = now_ms();
        let made = preview.as_ref().map(|(_, width, height, palette, palette_w)| clip::Preview { width: *width, height: *height, palette: palette.clone(), palette_w: palette_w.clone() });
        let new = link::NewLink { url, name, title, fk: &fk_b64, preview: made, now };
        let keys = self.keys();
        // The record as a link item, or None when it takes none (`link::write`; a deleted one stays deleted).
        let planned = |rep: &Replica| -> Res<Option<ItemDoc>> {
            let old = match rep.record(id) {
                None => None,
                Some(r) if r.is_live() && r.kind == kind::ITEM => Some(self.item_doc(&keys, rep, id)?),
                Some(_) => return Ok(None),
            };
            if expect.is_some_and(|e| old.as_ref().is_none_or(|d| d.url != e)) || expect_fk.is_some_and(|k| old.as_ref().is_none_or(|d| d.file.fk != k)) {
                return Ok(None);
            }
            let into: &[String] = if old.is_none() { folders } else { &[] };
            let mut c = lock(&self.clock);
            Ok(link::write(old, &new, &mut c).map(|mut d| {
                for f in into {
                    d.add_folder(f, &mut c, now);
                }
                if let Some(cite) = cite {
                    if d.cite.as_ref() != Some(cite) {
                        d.set_cite(Some(cite.clone()), &mut c, now);
                    }
                }
                d
            }))
        };
        // Asked first: the preview of a record that takes none must not be overwritten.
        if self.store.with(&planned)?.is_none() {
            return Ok(false);
        }
        // The preview first: nothing advertises a file that is not durable yet.
        if let Some((bytes, ..)) = &preview {
            self.store.put_preview(id, &crypto::seal_file(&fk, id, "thumb", bytes)).map_err(|e| e.to_string())?;
        }
        let wrote = AtomicBool::new(false);
        self.commit_with(|rep| -> Res<Vec<Op>> {
            let Some(d) = planned(rep)? else { return Ok(vec![]) };
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            wrote.store(true, Ordering::Relaxed);
            Ok(vec![item_op(&keys, id, &d, key_for(&tree, &d).as_deref())?])
        })
        .map_err(store_err)??;
        let wrote = wrote.load(Ordering::Relaxed);
        if wrote {
            if preview.is_none() {
                // A preview of the record's former address: nothing opens or asks for it now.
                let _ = self.store.drop_blob(id, BlobKind::Thumb);
            }
            self.after_local(&[id.to_string()]);
        } else {
            // Filled by another device in between: its preview is fetched again.
            self.check_blobs(id);
        }
        Ok(wrote)
    }

    /// A clip of the video `src` (any record of its entry; a clip there makes a
    /// clip of the same original): the span `a`–`b` in ms on the original's
    /// timeline, with the picture made for it (the frame at `a`), or none (a
    /// preview can be set later). One commit writes the clip's record; its
    /// preview is sealed under the clip's own new file key before. Tags and
    /// folders are copied once from `src`. The same span of the same original
    /// again makes no record: the entry that is there is returned (and put back
    /// out of the trash if it was in it), flagged `true`.
    pub fn add_clip(&self, src: &str, a: u64, b: u64, preview: Option<ClipPreview>) -> Result<(Item, bool), ClipFail> {
        let fk: Key = crypto::random();
        let fk_b64 = crypto::b64e(&fk);
        let now = now_ms();
        let made = preview.as_ref().map(|p| clip::Preview { width: p.width, height: p.height, palette: p.palette.clone(), palette_w: p.palette_w.clone() });
        let planned = clip::plan(&lock(&self.merger), &clip::NewClip { src, a, b, fk: &fk_b64, preview: made, now })?;
        let shown = |id: &str| -> Result<Item, ClipFail> {
            let id = lock(&self.merger).view().shown_as(id).unwrap_or(id).to_string();
            self.item_of(&id).ok_or_else(|| ClipFail::Other(tr("항목이 없습니다").into()))
        };
        let new = match planned {
            clip::Planned::Existing(id) => {
                if self.item_of(&id).is_some_and(|it| it.deleted) {
                    self.edit_items(&[id.clone()], &|d, c, now| {
                        dedupe::apply_add(d, &[], &[], "", c, now);
                        Ok(())
                    })?;
                }
                return Ok((shown(&id)?, true));
            }
            clip::Planned::New(n) => n,
        };
        let id = gleanash_store::new_id();
        if let Some(p) = &preview {
            self.store.put_preview(&id, &crypto::seal_file(&fk, &id, "thumb", &p.bytes)).map_err(|e| e.to_string())?;
        }
        let doc = new.doc(&mut lock(&self.clock));
        if let Err(e) = self.new_item(&id, &doc) {
            let _ = self.store.drop_blob(&id, BlobKind::Thumb);
            return Err(e.into());
        }
        // Shown as another entry if the same clip arrived meanwhile.
        Ok((shown(&id)?, false))
    }

    /// A frame of the video `src` (any record of its entry, or a clip of it) as an ordinary picture named `name`: `bytes`
    /// (PNG/JPEG) is its original, and nothing in it points to the video. It goes into the folders `src` is in, all in the
    /// one commit (a video in a locked folder: the picture is sealed under that lock from the start), with its tags.
    /// The very same picture already there gets them instead (flagged `true`). `None`: no such video is shown here.
    pub fn add_frame(&self, src: &str, name: &str, bytes: &[u8]) -> Res<Option<(Item, bool)>> {
        let from = {
            let m = lock(&self.merger);
            let v = m.view();
            v.entry(v.shown_as(src).unwrap_or(src)).filter(|e| e.file.mime.starts_with("video/")).map(|e| (e.folders.clone(), e.tags.clone()))
        };
        let Some((mut folders, tags)) = from else { return Ok(None) };
        let tree = self.tree().0;
        folders.retain(|f| tree.folders.contains_key(f));
        let ch = crypto::content_hash(bytes);
        let existing = lock(&self.merger).find(tree.scope_of(&folders).as_deref(), &ch).map(String::from);
        if let Some(rep) = existing {
            self.edit_items(&[rep.clone()], &|d, c, now| {
                dedupe::apply_add(d, &folders, &tags, "", c, now);
                Ok(())
            })?;
            let id = lock(&self.merger).view().shown_as(&rep).unwrap_or(&rep).to_string();
            return self.item_of(&id).map(|it| Some((it, true))).ok_or_else(|| tr("항목이 없습니다").into());
        }
        let id = gleanash_store::new_id();
        let (stem, file) = self.store_blobs_hashed(&id, bytes, "frame", ch)?;
        let name = Some(name.trim()).filter(|n| !n.is_empty()).map_or(stem, String::from);
        self.commit_new_file_inner(&id, name, file, None, &folders, &tags, "").map(|it| Some((it, false)))
    }

    /// The entry a clip was made from, as the
    /// window shows it; `None` when `id` is not a clip or its original is gone.
    pub fn original_of_clip(&self, id: &str) -> Option<Item> {
        let oid = {
            let m = lock(&self.merger);
            let v = m.view();
            let e = v.entry(v.shown_as(id).unwrap_or(id))?;
            let c = e.file.clip.as_ref()?;
            clip::find_original(&m, c, e.scope.as_deref())?.id.clone()
        };
        self.item_of(&oid)
    }

    /// The clips that lose their original when the entries `ids` (or, with `trash`, every
    /// entry in the trash) are deleted for good: their entry ids, without the clips that
    /// go with the deletion anyway (they are in `ids`, or in the trash when `trash`).
    /// An entry with the same content that stays keeps its clips playable, so those are
    /// not counted.
    pub fn clips_of(&self, ids: &[String], trash: bool) -> Vec<String> {
        let m = lock(&self.merger);
        let v = m.view();
        let going: BTreeSet<&str> = if trash {
            v.entries().filter(|e| e.deleted > 0).map(|e| e.id.as_str()).collect()
        } else {
            ids.iter().filter_map(|i| v.entry(v.shown_as(i).unwrap_or(i))).map(|e| e.id.as_str()).collect()
        };
        let mut out = vec![];
        for e in v.entries().filter(|e| e.file.clip.is_some() && !going.contains(e.id.as_str())) {
            let Some(c) = e.file.clip.as_ref() else { continue };
            let Some(o) = clip::find_original(&m, c, e.scope.as_deref()) else { continue };
            if !going.contains(o.id.as_str()) {
                continue;
            }
            // Another entry of the same content that stays: the clip still finds its original.
            let stays = !c.sch.is_empty() && v.entries().any(|x| x.file.clip.is_none() && x.file.ch == c.sch && !going.contains(x.id.as_str()));
            if !stays {
                out.push(e.id.clone());
            }
        }
        out
    }

    /// How many boards lose a picture when the entries `ids` (with `trash`, also every entry in the
    /// trash) are deleted for good: the confirmation says so.
    /// A board that goes with them is not counted, nor a picture another entry of the same content
    /// keeps showing, nor a board that cannot be read here (a locked folder not opened).
    pub fn boards_using(&self, ids: &[String], trash: bool) -> usize {
        let (going, boards): (BTreeSet<String>, Vec<String>) = {
            let m = lock(&self.merger);
            let v = m.view();
            let mut going: BTreeSet<String> = ids.iter().filter_map(|i| v.entry(v.shown_as(i).unwrap_or(i))).map(|e| e.id.clone()).collect();
            if trash {
                going.extend(v.entries().filter(|e| e.deleted > 0).map(|e| e.id.clone()));
            }
            let boards = v.entries().filter(|e| e.file.board.is_some() && !going.contains(&e.id)).map(|e| e.id.clone()).collect();
            (going, boards)
        };
        let keys = self.keys();
        boards
            .into_iter()
            .filter(|id| {
                let Ok(doc) = self.store.with(|rep| self.item_doc(&keys, rep, id)) else { return false };
                let m = lock(&self.merger);
                let v = m.view();
                let Ok(c) = board::content(v, id, &doc) else { return false };
                // The content hashes that stay in the library: such a picture is found again by `sch`.
                let stays = |sch: &str| !sch.is_empty() && v.entries().any(|x| x.file.board.is_none() && x.file.ch == sch && !going.contains(&x.id));
                c.refs.iter().any(|(eid, at)| going.contains(at) && !c.elements.get(eid).is_some_and(|e| stays(&e.sch)))
            })
            .count()
    }

    /// A new mood board: in `folder`, with the items
    /// `items` laid out in rows. One commit; the board as the list shows it.
    pub fn board_new(&self, name: &str, folder: Option<&str>, items: &[String]) -> Result<Item, BoardFail> {
        let keys = self.keys();
        let fk = crypto::b64e(&crypto::random::<32>());
        let n = board::NewBoard { name, folder, items, fk: &fk, now: now_ms() };
        let id = gleanash_store::new_id();
        self.commit_with(|rep| -> Result<Vec<Op>, BoardFail> {
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            let m = lock(&self.merger);
            let doc = board::new_board(m.view(), &n, &mut lock(&self.clock))?;
            Ok(vec![item_op(&keys, &id, &doc, key_for(&tree, &doc).as_deref())?])
        })
        .map_err(store_err)??;
        self.after_local(std::slice::from_ref(&id));
        self.item_of(&id).ok_or_else(|| BoardFail::Other(tr("항목이 없습니다").into()))
    }

    /// The id of the shown board `id`.
    fn shown_board(&self, id: &str) -> Result<String, BoardFail> {
        let m = lock(&self.merger);
        let v = m.view();
        let e = v.shown_as(id).and_then(|id| v.entry(id)).ok_or(board::BoardError::NoBoard)?;
        if e.file.board.is_none() {
            return Err(board::BoardError::NotBoard.into());
        }
        Ok(e.id.clone())
    }

    /// Put and remove elements of a board (one commit). False: nothing changed.
    pub fn board_edit(&self, id: &str, change: &board::Edit) -> Result<bool, BoardFail> {
        let id = self.shown_board(id)?;
        let keys = self.keys();
        let now = now_ms();
        let r = self
            .commit_with(|rep| -> Result<Vec<Op>, BoardFail> {
                let tree = Tree::build(&self.folder_docs(&keys, rep));
                let mut doc = self.item_doc(&keys, rep, &id)?;
                let m = lock(&self.merger);
                if !board::edit(m.view(), &mut doc, change, &mut lock(&self.clock), now)? {
                    return Ok(vec![]);
                }
                Ok(vec![item_op(&keys, &id, &doc, key_for(&tree, &doc).as_deref())?])
            })
            .map_err(store_err)??;
        if !r.is_empty() {
            self.after_local(&r);
        }
        Ok(!r.is_empty())
    }

    /// A board's elements and what each shows here.
    pub fn board_get(&self, id: &str) -> Result<board::Content, BoardFail> {
        let id = self.shown_board(id)?;
        let keys = self.keys();
        let doc = self.store.with(|rep| self.item_doc(&keys, rep, &id))?;
        let m = lock(&self.merger);
        Ok(board::content(m.view(), &id, &doc)?)
    }

    /// Where this computer keeps the card picture of board `id` drawn from the
    /// entries `refs`, and its key: the board's file key and theirs, so it
    /// opens only while each of them does (a lock closed: not). None: not a
    /// board here, or one of them is not.
    fn board_thumb_slot(&self, id: &str, refs: &[String]) -> Option<(String, Key)> {
        let id = self.shown_board(id).ok()?;
        let mut text = format!("gleanash:boardthumb\n{}", self.item_of(&id).map(|i| i.fk).filter(|k| !k.is_empty())?);
        for r in refs.iter().collect::<std::collections::BTreeSet<_>>() {
            text.push_str(&format!("\n{r} {}", self.item_of(r)?.fk));
        }
        Some((id, crypto::sha256(text.as_bytes())))
    }

    /// The card picture kept for this board and these entries, opened.
    pub fn board_thumb(&self, id: &str, refs: &[String]) -> Option<Vec<u8>> {
        let (id, key) = self.board_thumb_slot(id, refs)?;
        let sealed = self.store.board_thumb(&id)?;
        gleanash_fileseal::open_bytes(&key, &crypto::file_aad(&id, "board"), &sealed).ok()
    }

    /// Keep a card picture the window drew. False: the board or one of `refs` is not here.
    pub fn set_board_thumb(&self, id: &str, refs: &[String], bytes: &[u8]) -> Res<bool> {
        let Some((id, key)) = self.board_thumb_slot(id, refs) else { return Ok(false) };
        self.store.put_board_thumb(&id, &crypto::seal_file(&key, &id, "board", bytes)).map_err(|e| e.to_string())?;
        Ok(true)
    }

    fn new_item(&self, id: &str, doc: &ItemDoc) -> Res<()> {
        let keys = self.keys();
        self
            .commit_with(|rep| -> Res<Vec<Op>> {
                let tree = Tree::build(&self.folder_docs(&keys, rep));
                Ok(vec![item_op(&keys, id, doc, key_for(&tree, doc).as_deref())?])
            })
            .map_err(store_err)??;
        self.after_local(&[id.to_string()]);
        Ok(())
    }

    /// Delete entries for good: every record of each.
    fn delete_items(&self, ids: &[String]) -> Res<()> {
        let ops: Vec<Op> = self.entry_groups(ids).into_iter().flatten().map(|id| Op::Delete { id }).collect();
        self.commit_with(|_| -> Res<Vec<Op>> { Ok(ops.clone()) }).map_err(store_err)??;
        self.refresh();
        Ok(())
    }

    /// Change folders (one commit): `f` edits the merged folder documents,
    /// may remove some (pushing their `Delete`) and add ops (vault records)
    /// and keys (new passwords). Items whose key changes with the tree are
    /// re-sealed in the same commit; that needs their new key open.
    fn edit_folders(&self, f: &mut dyn FnMut(&mut BTreeMap<String, (FolderDoc, usize)>, &mut Vec<Op>, &mut HashMap<String, Key>, &mut Clock, u64) -> Res<()>) -> Res<()> {
        let keys = self.keys();
        let now = now_ms();
        let mut added: HashMap<String, Key> = HashMap::new();
        self
            .commit_with_base(|rep| -> Res<(Vec<Op>, HashMap<String, String>)> {
                let mut fs = self.folder_docs(&keys, rep);
                let before = fs.clone();
                let mut ops = vec![];
                added.clear();
                f(&mut fs, &mut ops, &mut added, &mut lock(&self.clock), now)?;
                for (id, (d, _)) in &fs {
                    if before.get(id).map(|b| &b.0) != Some(d) {
                        ops.push(Op::Put { id: id.clone(), kind: kind::FOLDER.into(), v: crypto::seal_record(&keys.dk, kind::FOLDER, id, &serde_json::to_vec(d).unwrap_or_default()), k: None });
                    }
                }
                let (t0, t1) = (Tree::build(&before), Tree::build(&fs));
                let ids: BTreeSet<&String> = before.keys().chain(fs.keys()).collect();
                if ids.iter().all(|id| t0.key_of(&[(*id).clone()]) == t1.key_of(&[(*id).clone()])) {
                    return Ok((ops, HashMap::new()));
                }
                let mut all = keys.clone();
                all.vaults.extend(added.iter().map(|(k, v)| (k.clone(), *v)));
                let open: BTreeSet<String> = all.vaults.keys().cloned().collect();
                // Merged entries move as one (all their records get the merged folders).
                let (grouped, more, base) = self.reseal_groups(&all, rep, &t1, &open)?;
                ops.extend(more);
                for rec in rep.records().filter(|r| r.is_live() && r.kind == kind::ITEM && !grouped.contains(&r.id)) {
                    if !merge::readable(&rec.vers, &open) {
                        continue; // someone with that password re-seals it later
                    }
                    let doc = self.item_doc(&all, rep, &rec.id)?;
                    let k = key_for(&t1, &doc);
                    if rec.vers.iter().any(|v| v.k != k) {
                        ops.push(item_op(&all, &rec.id, &doc, k.as_deref())?);
                    }
                }
                Ok((ops, base))
            })
            .map_err(store_err)??;
        if !added.is_empty() {
            self.keys.write().unwrap_or_else(|e| e.into_inner()).vaults.extend(added);
        }
        self.refresh();
        Ok(())
    }

    fn edit_meta(&self, id: &str, knd: &str, f: &mut dyn FnMut(&mut MetaDoc, &mut Clock, u64) -> Res<()>) -> Res<()> {
        let keys = self.keys();
        let now = now_ms();
        self
            .commit_with(|rep| -> Res<Vec<Op>> {
                let mut m = self.meta_doc(&keys, rep, id).unwrap_or_default();
                let before = m.clone();
                f(&mut m, &mut lock(&self.clock), now)?;
                if m == before && rep.record(id).is_some_and(|r| r.vers.len() == 1) {
                    return Ok(vec![]);
                }
                Ok(vec![Op::Put { id: id.into(), kind: knd.into(), v: crypto::seal_record(&keys.dk, knd, id, &serde_json::to_vec(&m).unwrap_or_default()), k: None }])
            })
            .map_err(store_err)??;
        Ok(())
    }

    /// This device in the device list (§5.3), once per logical device; after a
    /// rotation the old entry moves to the new id. The local platform is
    /// authoritative for `kind`: a stale record must not make this device
    /// show as a web client.
    pub(crate) fn ensure_device(&self) {
        let dev = self.store.device();
        let prev = std::mem::replace(&mut *lock(&self.device), dev.clone());
        let keys = self.keys();
        let now = now_ms();
        let _ = self.commit_with(|rep| -> Res<Vec<Op>> {
            let mut ops = vec![];
            let live = rep.record(&dev).is_some_and(|r| r.is_live());
            let cur = self.meta_doc(&keys, rep, &dev);
            if live && cur.is_none() {
                // Not readable here: leave it alone (the old behaviour).
                if prev != dev && rep.record(&prev).is_some_and(|r| r.is_live()) {
                    ops.push(Op::Delete { id: prev.clone() });
                }
                return Ok(ops);
            }
            // Never temporary: the public-PC mode is the web app's.
            let mut d = DeviceDoc { name: computer_name(), kind: DEVICE_KIND.into(), role: self.own_role(), created: now as i64, temp: 0 };
            let mut base = MetaDoc::default();
            if let Some(m) = cur.clone() {
                d = DeviceDoc { kind: DEVICE_KIND.into(), ..DeviceDoc::from_meta(&m) };
                base = m;
            } else if prev != dev {
                if let Some(old) = self.meta_doc(&keys, rep, &prev) {
                    let o = DeviceDoc::from_meta(&old);
                    d = DeviceDoc { name: o.name, role: o.role, created: o.created, ..d };
                }
            }
            if prev != dev && rep.record(&prev).is_some_and(|r| r.is_live()) {
                ops.push(Op::Delete { id: prev.clone() });
            }
            *lock(&self.own_role) = d.role;
            let m = d.to_meta(&base, &mut lock(&self.clock), now);
            if cur.as_ref() != Some(&m) {
                ops.push(Op::Put { id: dev.clone(), kind: kind::DEVICE.into(), v: crypto::seal_record(&keys.dk, kind::DEVICE, &dev, &serde_json::to_vec(&m).unwrap_or_default()), k: None });
            }
            Ok(ops)
        });
        crate::member::ensure_member_record(self);
        self.cleanup_device_records();
    }

    /// The end of a follow (§13.4): this device's entry moves from its id
    /// before the follow, `prev` (its record came back with the base), to the
    /// current one, name, role and creation time kept, and the old record
    /// goes; as the web's `moveDevice`. Then any other old record of mine.
    pub(crate) fn move_device_entry(&self, prev: &str) {
        let dev = self.store.device();
        if !prev.is_empty() && prev != dev {
            let keys = self.keys();
            let now = now_ms();
            let _ = self.commit_with(|rep| -> Res<Vec<Op>> {
                let Some(old) = rep.record(prev).filter(|r| r.is_live()).and_then(|_| self.meta_doc(&keys, rep, prev)) else { return Ok(vec![]) };
                let cur = self.meta_doc(&keys, rep, &dev);
                if cur.is_none() && rep.record(&dev).is_some_and(|r| r.is_live()) {
                    return Ok(vec![]); // not readable here: leave both alone
                }
                let base = cur.unwrap_or_default();
                let (o, c) = (DeviceDoc::from_meta(&old), DeviceDoc::from_meta(&base));
                let d = DeviceDoc { name: if o.name.is_empty() { c.name } else { o.name }, kind: DEVICE_KIND.into(), role: o.role, created: if o.created != 0 { o.created } else { c.created }, temp: 0 };
                let m = d.to_meta(&base, &mut lock(&self.clock), now);
                let mut ops = vec![Op::Delete { id: prev.to_string() }];
                if m != base {
                    ops.push(Op::Put { id: dev.clone(), kind: kind::DEVICE.into(), v: crypto::seal_record(&keys.dk, kind::DEVICE, &dev, &serde_json::to_vec(&m).unwrap_or_default()), k: None });
                }
                Ok(ops)
            });
        }
        crate::member::ensure_member_record(self);
        self.cleanup_device_records();
    }

    /// Delete this logical device's old `d` records after a rotation. They are
    /// the same member (the identity in app data), and their `msig` proves this
    /// identity wrote them; records of other members are never touched.
    fn cleanup_device_records(&self) {
        let me = self.member_file().me();
        if me.is_empty() {
            return;
        }
        let Some(id) = self.identity() else { return };
        let sign = id.sign_public();
        let lib = self.lib_id();
        let dev = self.store.device();
        let keys = self.keys();
        let online: std::collections::BTreeSet<String> = self.sync_status().peers.into_iter().map(|p| p.device).collect();
        let old = self.store.with(|rep| {
            rep.records()
                .filter(|r| r.kind == kind::DEVICE && r.is_live() && r.id != dev && !online.contains(&r.id))
                .filter(|r| {
                    let Some(m) = self.meta_doc_disk(&keys, rep, &r.id) else { return false };
                    if m.get("member").and_then(|v| v.as_str()) != Some(me.as_str()) {
                        return false;
                    }
                    let Some(msig) = m.get("msig").and_then(|v| v.as_str()) else { return false };
                    gleanash_ident::verify(&sign, &gleanash_core::member::device_input(&lib, &r.id, &me), msig)
                })
                .map(|r| r.id.clone())
                .collect::<Vec<_>>()
        });
        if old.is_empty() {
            return;
        }
        let _ = self.commit_with(|rep| -> Result<Vec<Op>, String> {
            Ok(old
                .iter()
                .filter(|id| rep.record(id.as_str()).is_some_and(|r| r.is_live()))
                .map(|id| Op::Delete { id: (*id).clone() })
                .collect())
        });
    }

    pub fn set_device(&self, name: &str, role: Option<Role>) -> Res<()> {
        let dev = self.store.device();
        self.edit_meta(&dev, kind::DEVICE, &mut |m, c, now| {
            let mut d = DeviceDoc::from_meta(m);
            if !name.trim().is_empty() {
                d.name = name.trim().into();
            }
            if let Some(r) = role {
                d.role = r;
            }
            d.kind = DEVICE_KIND.into();
            *m = d.to_meta(m, c, now);
            Ok(())
        })?;
        self.refresh();
        Ok(())
    }

    /// The role of this device as far as its own records and files tell (see `own_role`).
    pub(crate) fn own_role(&self) -> Role {
        *lock(&self.own_role)
    }

    /// Change this device's role, where the person chooses it (`control::Options::roles`). The engine follows the device
    /// record (`Session::after_show`): a new archive starts to fetch every original; an archive that becomes a cache keeps
    /// what it holds until another archive has it (`Machine::pin_on_demotion`).
    pub fn set_role(&self, role: Role) -> Res<()> {
        crate::sync::LibSync::set_role(&self.app, &self.dir(), Some(role));
        *lock(&self.own_role) = role;
        self.set_device("", Some(role))
    }

    // ---------------------------------------------------------------- user actions

    /// Seal and store one file (preview and original first, §6), then commit its item.
    pub fn add_file(&self, bytes: &[u8], file_name: &str, folder: Option<&str>, url: &str) -> Res<Item> {
        self.add_file_ex(bytes, file_name, folder, url).map(|x| x.0)
    }

    /// [`Session::add_file`], and whether the file was already in the
    /// library (no new record; the add's folder and
    /// address go to the existing entry, which leaves the trash).
    pub fn add_file_ex(&self, bytes: &[u8], file_name: &str, folder: Option<&str>, url: &str) -> Res<(Item, bool)> {
        self.add_file_named(bytes, file_name, "", folder, url)
    }

    /// [`Session::add_file_ex`], a new item named `name` (a page's title; "" =
    /// from the file name).
    pub fn add_file_named(&self, bytes: &[u8], file_name: &str, name: &str, folder: Option<&str>, url: &str) -> Res<(Item, bool)> {
        let ch = crypto::content_hash(bytes);
        let tree = self.tree().0;
        let folder = folder.filter(|f| tree.folders.contains_key(*f));
        let scope = folder.and_then(|f| tree.scope_of(&[f.to_string()]));
        let existing = lock(&self.merger).find(scope.as_deref(), &ch).map(String::from);
        if let Some(rep) = existing {
            let folders: Vec<String> = folder.map(String::from).into_iter().collect();
            self.edit_items(&[rep.clone()], &|d, c, now| {
                dedupe::apply_add(d, &folders, &[], url, c, now);
                Ok(())
            })?;
            let id = lock(&self.merger).view().shown_as(&rep).unwrap_or(&rep).to_string();
            return self.item_of(&id).map(|it| (it, true)).ok_or_else(|| tr("항목이 없습니다").into());
        }
        let id = gleanash_store::new_id();
        let (stem, file) = self.store_blobs_hashed(&id, bytes, file_name, ch)?;
        let name = Some(name.trim()).filter(|n| !n.is_empty()).map_or(stem, String::from);
        self.commit_new_file(&id, name, file, folder, url).map(|it| (it, false))
    }

    /// A new item with a given id (fetched for a peer that chose the id, §7).
    pub(crate) fn add_file_as(&self, id: &str, bytes: &[u8], file_name: &str, url: &str) -> Res<Item> {
        self.add_file_inner(id, bytes, file_name, None, url)
    }

    /// A PDF item for a paper: original, name (the paper title, else the file
    /// name), address and `cite` in one record and one commit. The same PDF
    /// already in the lock scope is merged like any add (folder, out of trash).
    pub(crate) fn add_paper_pdf(&self, bytes: &[u8], file_name: &str, cite: &Cite, folder: Option<&str>, url: &str) -> Res<(Item, bool)> {
        let ch = crypto::content_hash(bytes);
        let tree = self.tree().0;
        let folder = folder.filter(|f| tree.folders.contains_key(*f));
        let scope = folder.and_then(|f| tree.scope_of(&[f.to_string()]));
        let existing = lock(&self.merger).find(scope.as_deref(), &ch).map(String::from);
        if let Some(rep) = existing {
            let folders: Vec<String> = folder.map(String::from).into_iter().collect();
            self.edit_items(&[rep.clone()], &|d, c, now| {
                dedupe::apply_add(d, &folders, &[], url, c, now);
                Ok(())
            })?;
            let id = lock(&self.merger).view().shown_as(&rep).unwrap_or(&rep).to_string();
            return self.item_of(&id).map(|it| (it, true)).ok_or_else(|| tr("항목이 없습니다").into());
        }
        let id = gleanash_store::new_id();
        let (stem, file) = self.store_blobs_hashed(&id, bytes, file_name, ch)?;
        let name = if cite.title.trim().is_empty() { stem } else { cite.title.trim().to_string() };
        self.commit_new_file_inner(&id, name, file, Some(cite), folder.map(String::from).as_slice(), &[], url).map(|it| (it, false))
    }

    /// [`Session::add_paper_pdf`] under a chosen id (fetched for a peer, §7).
    pub(crate) fn add_paper_file_as(&self, id: &str, bytes: &[u8], file_name: &str, cite: &Cite, url: &str) -> Res<Item> {
        let (stem, file) = self.store_blobs(id, bytes, file_name)?;
        let name = if cite.title.trim().is_empty() { stem } else { cite.title.trim().to_string() };
        self.commit_new_file_inner(id, name, file, Some(cite), &[], &[], url)
    }

    fn add_file_inner(&self, id: &str, bytes: &[u8], file_name: &str, folder: Option<&str>, url: &str) -> Res<Item> {
        let (name, file) = self.store_blobs(id, bytes, file_name)?;
        self.commit_new_file(id, name, file, folder, url)
    }

    fn commit_new_file(&self, id: &str, name: String, file: FileInfo, folder: Option<&str>, url: &str) -> Res<Item> {
        self.commit_new_file_inner(id, name, file, None, folder.map(String::from).as_slice(), &[], url)
    }

    fn commit_new_file_inner(&self, id: &str, name: String, file: FileInfo, cite: Option<&Cite>, folders: &[String], tags: &[String], url: &str) -> Res<Item> {
        let id = id.to_string();
        let mut c = lock(&self.clock);
        let now = now_ms();
        let mut doc = ItemDoc::new(&name, file, &mut c, now);
        for f in folders {
            doc.add_folder(f, &mut c, now);
        }
        for t in tags {
            doc.add_tag(t, &mut c, now);
        }
        if !url.is_empty() {
            doc.set_url(url, &mut c, now);
        }
        if let Some(cite) = cite {
            doc.set_cite(Some(cite.clone()), &mut c, now);
        }
        drop(c);
        if let Err(e) = self.new_item(&id, &doc) {
            // Its files are stored already (§6), and no record will ever name them.
            if self.store.with(|rep| rep.record(&id).is_none()) {
                let _ = self.store.drop_blob(&id, BlobKind::Original);
                let _ = self.store.drop_blob(&id, BlobKind::Thumb);
            }
            return Err(e);
        }
        // Shown as another entry if a copy arrived meanwhile.
        let shown = lock(&self.merger).view().shown_as(&id).unwrap_or(&id).to_string();
        self.item_of(&shown).ok_or_else(|| tr("항목이 없습니다").into())
    }

    /// An item with only a web address (§7): the picture is downloaded
    /// later, by this desktop or another one.
    pub fn add_address(&self, url: &str, folder: Option<&str>) -> Res<Item> {
        let url = &link::tidy_url(url);
        let id = gleanash_store::new_id();
        let mut c = lock(&self.clock);
        let now = now_ms();
        let name = session_link::address_name(url);
        let mut doc = ItemDoc::new(&name, FileInfo { added: now as i64, ..Default::default() }, &mut c, now);
        doc.set_url(url, &mut c, now);
        if let Some(f) = folder {
            doc.add_folder(f, &mut c, now);
        }
        drop(c);
        self.new_item(&id, &doc)?;
        self.library().item(&id).cloned().ok_or_else(|| tr("항목이 없습니다").into())
    }

    /// [`Session::add_address`], or the entry outside locked folders that is this address already, as an add of a file that is
    /// there: put into `folder` too, and out of the trash.
    pub fn add_address_once(&self, url: &str, folder: Option<&str>) -> Res<Item> {
        let url = link::tidy_url(url);
        let tree = self.tree().0;
        let folders: Vec<String> = folder.filter(|f| tree.folders.contains_key(*f)).map(String::from).into_iter().collect();
        let same = |i: &&Item| i.vault.is_none() && i.url == url && crate::export::is_address(i);
        let there = lock(&self.shown).items.values().find(same).map(|i| i.id.clone());
        let Some(id) = there.filter(|_| tree.scope_of(&folders).is_none()) else { return self.add_address(&url, folders.first().map(String::as_str)) };
        self.edit_items(&[id.clone()], &|d, c, now| {
            dedupe::apply_add(d, &folders, &[], &url, c, now);
            Ok(())
        })?;
        self.item_of(&id).ok_or_else(|| tr("항목이 없습니다").into())
    }

    /// Write the sealed preview and original of item `id`; the file fields.
    pub(crate) fn store_blobs(&self, id: &str, bytes: &[u8], file_name: &str) -> Res<(String, FileInfo)> {
        self.store_blobs_hashed(id, bytes, file_name, crypto::content_hash(bytes))
    }

    /// [`Session::store_blobs`] with the content hash already computed.
    fn store_blobs_hashed(&self, id: &str, bytes: &[u8], file_name: &str, ch: String) -> Res<(String, FileInfo)> {
        let (name, f, fk, thumb) = self.describe_file(bytes, file_name, ch);
        if let Some(thumb) = thumb {
            self.store.put_preview(id, &crypto::seal_file(&fk, id, "thumb", &thumb)).map_err(|e| e.to_string())?;
        }
        self.seal_original_from(id, &fk, &mut &bytes[..])?;
        Ok((name, f))
    }

    /// The name and file fields of a file, a new key for it and its preview;
    /// nothing is written.
    fn describe_file(&self, bytes: &[u8], file_name: &str, ch: String) -> (String, FileInfo, Key, Option<Vec<u8>>) {
        let fk: Key = crypto::random();
        let fname = crate::names::composed(file_name.rsplit(['/', '\\']).next().unwrap_or(""));
        let (stem, mut ext) = match fname.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && !e.is_empty() && e.len() <= 5 => (s.to_string(), e.to_ascii_lowercase()),
            _ => (fname.clone(), String::new()),
        };
        if ext.is_empty() {
            ext = image::guess_format(bytes).ok().and_then(|g| g.extensions_str().first().copied()).unwrap_or("").to_string();
        }
        if ext == "jpeg" {
            ext = "jpg".into();
        }
        let now = now_ms() as i64;
        let taken = taken_of_bytes(bytes, now);
        let mut f = FileInfo {
            mime: image::guess_format(bytes).map(|g| g.to_mime_type().to_string()).unwrap_or_else(|_| mime_for_ext(&ext).to_string()),
            ext,
            size: bytes.len() as u64,
            added: now,
            taken: taken.map_or(0, |t| t.taken),
            taken_off: taken.and_then(|t| t.taken_off),
            fk: crypto::b64e(&fk),
            ch,
            ..Default::default()
        };
        let thumb = crate::backend::make_preview(bytes).map(|(thumb, w, h, pal, pal_w)| {
            f.width = w;
            f.height = h;
            f.set_palette(pal, pal_w);
            f.has_thumb = true;
            thumb
        });
        let name = if stem.trim().is_empty() { format!("image-{}", now / 1000) } else { stem.trim().to_string() };
        (name, f, fk, thumb)
    }

    pub fn patch(&self, id: &str, p: &ItemPatch) -> Res<()> {
        let exists: HashSet<String> = lock(&self.merger).view().tree.folders.keys().cloned().collect();
        self.edit_items(&[id.to_string()], &|d, c, now| {
            if let Some(n) = &p.name {
                if !n.trim().is_empty() && n.trim() != d.name {
                    d.set_name(n.trim(), c, now);
                }
            }
            if let Some(t) = &p.tags {
                let want: Vec<String> = t.iter().map(|x| clean_tag(x)).filter(|x| !x.is_empty()).collect();
                for x in d.tag_list() {
                    if !want.contains(&x) {
                        d.remove_tag(&x, c, now);
                    }
                }
                let have = d.tag_list();
                for x in &want {
                    if !have.contains(x) {
                        d.add_tag(x, c, now);
                    }
                }
            }
            if let Some(fs) = &p.folders {
                for x in d.folder_list() {
                    if !fs.contains(&x) {
                        d.remove_folder(&x, c, now);
                    }
                }
                let have = d.folder_list();
                for x in fs.iter().filter(|x| exists.contains(*x)) {
                    if !have.contains(x) {
                        d.add_folder(x, c, now);
                    }
                }
            }
            if let Some(a) = &p.annotation {
                if *a != d.annotation {
                    d.set_annotation(a, c, now);
                }
            }
            if let Some(u) = &p.url {
                set_address(d, u, c, now)?;
            }
            if let Some(s) = p.star {
                if s.min(5) != d.star {
                    d.set_star(s, c, now);
                }
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Element operations on several entries in one commit (the web app's
    /// vocabulary, `wasm` `edit_items`): only what is named changes, so
    /// concurrent edits of other tags or folders on other devices survive.
    pub fn edit(&self, ids: &[String], e: &ItemEdit) -> Res<()> {
        let exists: HashSet<String> = lock(&self.merger).view().tree.folders.keys().cloned().collect();
        let add_tags: Vec<String> = e.add_tags.iter().map(|t| clean_tag(t)).filter(|t| !t.is_empty()).collect();
        if let Some(f) = e.move_folder.as_deref().filter(|f| !f.is_empty() && !exists.contains(*f)) {
            return Err(format!("{}: {f}", tr("폴더가 없습니다")));
        }
        self.edit_items(ids, &|d, c, now| {
            if let Some(n) = &e.name {
                if !n.trim().is_empty() && n.trim() != d.name {
                    d.set_name(n.trim(), c, now);
                }
            }
            if let Some(s) = e.star {
                if s.min(5) != d.star {
                    d.set_star(s, c, now);
                }
            }
            if let Some(a) = &e.annotation {
                if *a != d.annotation {
                    d.set_annotation(a, c, now);
                }
            }
            if let Some(u) = &e.url {
                set_address(d, u, c, now)?;
            }
            for t in &add_tags {
                if !d.tag_list().contains(t) {
                    d.add_tag(t, c, now);
                }
            }
            for t in &e.remove_tags {
                d.remove_tag(t, c, now);
            }
            if let Some(f) = &e.move_folder {
                for x in d.folder_list() {
                    if x != *f {
                        d.remove_folder(&x, c, now);
                    }
                }
                if !f.is_empty() && !d.folder_list().contains(f) {
                    d.add_folder(f, c, now);
                }
            }
            for f in e.add_folders.iter().filter(|f| exists.contains(*f)) {
                if !d.folder_list().contains(f) {
                    d.add_folder(f, c, now);
                }
            }
            for f in &e.remove_folders {
                d.remove_folder(f, c, now);
            }
            if let Some(t) = e.trash {
                d.set_trashed(t, c, now);
            }
            Ok(())
        })?;
        Ok(())
    }

    pub fn batch(&self, b: &BatchRequest) -> Res<()> {
        if b.action == "delete" {
            return self.delete_items(&b.ids);
        }
        let tags: Vec<String> = b.tags.iter().map(|t| clean_tag(t)).filter(|t| !t.is_empty()).collect();
        self.edit_items(&b.ids, &|d, c, now| {
            match b.action.as_str() {
                "trash" => d.set_trashed(true, c, now),
                "restore" => d.set_trashed(false, c, now),
                "add_tags" => tags.iter().for_each(|t| d.add_tag(t, c, now)),
                "remove_tags" => b.tags.iter().for_each(|t| d.remove_tag(t, c, now)),
                "add_folder" => {
                    if let Some(f) = &b.folder {
                        d.add_folder(f, c, now)
                    }
                }
                "remove_folder" => {
                    if let Some(f) = &b.folder {
                        d.remove_folder(f, c, now)
                    }
                }
                "move_folder" => {
                    for x in d.folder_list() {
                        if Some(&x) != b.folder.as_ref() {
                            d.remove_folder(&x, c, now);
                        }
                    }
                    if let Some(f) = &b.folder {
                        d.add_folder(f, c, now);
                    }
                }
                a => return Err(format!("unknown action {a}")),
            }
            Ok(())
        })?;
        Ok(())
    }

    pub fn empty_trash(&self) -> Res<()> {
        let ids: Vec<String> = lock(&self.merger).view().entries().filter(|v| v.deleted > 0).map(|v| v.id.clone()).collect();
        self.delete_items(&ids)
    }

    pub fn rename_library(&self, name: &str) -> Res<()> {
        let n = name.trim().to_string();
        if n.is_empty() {
            return Ok(());
        }
        self.edit_meta(LIBRARY, kind::META, &mut |m, c, now| {
            m.set("name", n.clone().into(), c, now);
            Ok(())
        })?;
        self.refresh();
        Ok(())
    }

    pub fn create_folder(&self, name: &str, parent: Option<&str>) -> Res<Folder> {
        let id = gleanash_store::new_id();
        let n = name.trim().to_string();
        self.edit_folders(&mut |fs, _, _, c, now| {
            if let Some(p) = parent {
                if !fs.contains_key(p) {
                    return Err(tr("상위 폴더가 없습니다").into());
                }
            }
            fs.insert(id.clone(), (FolderDoc::new(&n, parent, c, now), 1));
            Ok(())
        })?;
        self.library().folder(&id).cloned().ok_or_else(|| tr("폴더가 없습니다").into())
    }

    pub fn update_folder(&self, id: &str, r: &FolderRequest) -> Res<()> {
        let tree = self.tree().0;
        if let Some(Some(p)) = &r.parent {
            let mut cur = Some(p.clone());
            while let Some(x) = cur {
                if x == id {
                    return Err(tr("폴더를 자기 안으로 옮길 수 없습니다").into());
                }
                cur = tree.folders.get(&x).and_then(|f| f.parent.clone());
            }
        }
        self.edit_folders(&mut |fs, _, _, c, now| {
            let (d, _) = fs.get_mut(id).ok_or(tr("폴더가 없습니다"))?;
            if let Some(n) = &r.name {
                if !n.trim().is_empty() && n.trim() != d.name {
                    d.set_name(n.trim(), c, now);
                }
            }
            if let Some(col) = &r.color {
                if *col != d.color {
                    d.set_color(col, c, now);
                }
            }
            if let Some(p) = &r.parent {
                // The parent as shown (a lifted folder's stored parent may differ).
                let shown = tree.folders.get(id).and_then(|f| f.parent.clone());
                if *p != shown || *p != d.parent {
                    d.set_parent(p.as_deref(), c, now);
                }
            }
            Ok(())
        })
    }

    /// Delete a folder: its sub-folders move one level up; its pictures stay
    /// in the library (their membership points at nothing and is ignored).
    pub fn delete_folder(&self, id: &str) -> Res<()> {
        let (tree, keys) = (self.tree().0, self.keys());
        if let Some(k) = tree.folders.get(id).and_then(|f| f.lock.clone()) {
            if !keys.vaults.contains_key(&k) {
                return Err(tr("잠긴 폴더는 먼저 열어야 지울 수 있습니다").into());
            }
        }
        let up = tree.folders.get(id).and_then(|f| f.parent.clone());
        self.edit_folders(&mut |fs, ops, _, c, now| {
            fs.remove(id).ok_or(tr("폴더가 없습니다"))?;
            for (cid, (d, _)) in fs.iter_mut() {
                if tree.folders.get(cid).and_then(|f| f.parent.as_deref()) == Some(id) {
                    d.set_parent(up.as_deref(), c, now);
                }
            }
            ops.push(Op::Delete { id: id.to_string() });
            Ok(())
        })
    }

    /// Set (or, if the folder is open, change) a folder password: a new vault
    /// record + the folder naming it + its items re-sealed, in one commit.
    pub fn lock_folder(&self, id: &str, pw: &str) -> Res<()> {
        let (tree, keys) = (self.tree().0, self.keys());
        if let Some(k) = tree.folders.get(id).and_then(|f| f.lock.clone()) {
            if !keys.vaults.contains_key(&k) {
                return Err(tr("먼저 폴더를 열어 주세요").into());
            }
        }
        let kid = gleanash_store::new_id();
        let (lk, key) = crypto::new_lock(&kid, pw);
        let vault = VaultDoc { folder: id.into(), lock: lk, created: now_ms() as i64 };
        let sealed = crypto::seal_record(&keys.dk, kind::VAULT, &kid, &serde_json::to_vec(&vault).unwrap_or_default());
        self.edit_folders(&mut |fs, ops, added, c, now| {
            let (d, _) = fs.get_mut(id).ok_or(tr("폴더가 없습니다"))?;
            d.set_lock(Some(&kid), c, now);
            ops.push(Op::Put { id: kid.clone(), kind: kind::VAULT.into(), v: sealed.clone(), k: None });
            added.insert(kid.clone(), key);
            Ok(())
        })
    }

    pub fn remove_lock(&self, id: &str) -> Res<()> {
        let (tree, keys) = (self.tree().0, self.keys());
        let k = tree.folders.get(id).and_then(|f| f.lock.clone()).ok_or(tr("잠긴 폴더가 아닙니다"))?;
        if !keys.vaults.contains_key(&k) {
            return Err(tr("먼저 폴더를 열어 주세요").into());
        }
        self.edit_folders(&mut |fs, _, _, c, now| {
            let (d, _) = fs.get_mut(id).ok_or(tr("폴더가 없습니다"))?;
            d.set_lock(None, c, now);
            Ok(())
        })
    }

    /// Open a locked folder for this session.
    pub fn unlock_folder(&self, id: &str, pw: &str) -> Res<()> {
        let v = self.tree();
        let k = v.0.folders.get(id).and_then(|f| f.lock.clone()).ok_or(tr("잠긴 폴더가 아닙니다"))?;
        self.open_key(&k, pw, &v).ok_or_else(|| tr("폴더 비밀번호가 틀렸습니다").to_string())
    }

    /// Is `pw` the password of locked folder `id`? Nothing is opened (an export checks the passwords it was
    /// given before it starts).
    pub fn folder_password_ok(&self, id: &str, pw: &str) -> bool {
        let v = self.tree();
        let Some(k) = v.0.folders.get(id).and_then(|f| f.lock.clone()) else { return false };
        v.1.get(&k).is_some_and(|vault| crypto::open_lock(&k, &vault.lock, pw).is_some())
    }

    /// Enter an old password of a folder (items another device sealed with
    /// it); they are re-sealed with their current key at once.
    pub fn open_old_key(&self, kid: &str, pw: &str) -> Res<()> {
        let v = self.tree();
        self.open_key(kid, pw, &v).ok_or_else(|| tr("폴더 비밀번호가 틀렸습니다").to_string())
    }

    fn open_key(&self, kid: &str, pw: &str, v: &(Tree, BTreeMap<String, VaultDoc>)) -> Option<()> {
        let vault = v.1.get(kid)?;
        let key = crypto::open_lock(kid, &vault.lock, pw)?;
        self.keys.write().unwrap_or_else(|e| e.into_inner()).vaults.insert(kid.to_string(), key);
        self.refresh();
        // Own edits held after a follow for this folder's key (G8).
        self.retry_held();
        Some(())
    }

    /// Close an opened locked folder again (its keys, and what they opened, are forgotten).
    pub fn relock(&self, id: &str) {
        let v = self.tree();
        let kids: Vec<String> = v.1.iter().filter(|(_, d)| d.folder == id).map(|(k, _)| k.clone()).collect();
        self.keys.write().unwrap_or_else(|e| e.into_inner()).vaults.retain(|k, _| !kids.contains(k));
        self.refresh();
    }

    /// §5.4: the same library key wrapped for the new password, kept locally
    /// and published in the library record for the other devices.
    pub fn change_password(&self, old: &str, new: &str) -> Res<()> {
        let cur = self.store.keys().map_err(store_err)?;
        let kr = crate::member::KeyRing::load(&self.dir());
        if crate::member::open_with_password(old, &self.lib_id(), &cur, &kr).ok().and_then(|r| r.last().copied()) != Some(self.dk()) {
            return Err(tr("지금 비밀번호가 틀렸습니다").into());
        }
        // The ring of the current epoch under the new password (§13.7: the base moves up), and the
        // backup key under it too, in the same commit.
        let nb = self.with_backup_key(self.password_bundle_for(new), new);
        self.commit_bundle(&nb)
    }

    /// Publish `nb` as the library's password bundle and keep it as keys.json.
    pub(crate) fn commit_bundle(&self, nb: &KeyBundle) -> Res<()> {
        {
            // No refresh in between: the commit wakes the merging thread, whose
            // `adopt_bundle` would write keys.json through the same temp file
            // (this call then failed with "file not found").
            let _g = lock(&self.refreshing);
            self.change_password_commit(nb)?;
            self.store.replace_keys(nb).map_err(store_err)?;
            let _ = std::fs::remove_file(self.dir().join(PENDING_KEYS));
        }
        self.refresh();
        Ok(())
    }

    /// The merged library record (name, password bundle, forward links, backup keys).
    pub(crate) fn library_doc(&self) -> Option<MetaDoc> {
        lock(&self.merger).view().meta.get(LIBRARY).cloned()
    }

    /// The first half of a password change: the new bundle into the library
    /// record, with a note in the folder (`keys.json.new`) until keys.json
    /// follows (D2: a crash in between leaves the old password working until
    /// the next open adopts the new bundle; the note lets the prompt say so).
    pub(crate) fn change_password_commit(&self, nb: &KeyBundle) -> Res<()> {
        let v = serde_json::to_value(nb).unwrap_or_default();
        std::fs::write(self.dir().join(PENDING_KEYS), serde_json::to_vec(nb).unwrap_or_default()).map_err(|e| e.to_string())?;
        self.edit_meta(LIBRARY, kind::META, &mut |m, c, now| {
            m.set("keys", v.clone(), c, now);
            Ok(())
        })
    }

    /// The decrypted preview or original of an item (of a merged entry:
    /// of whichever of its records has it here).
    pub fn read_file(&self, id: &str, which: &str) -> Res<Vec<u8>> {
        let kind = if which == "thumb" { BlobKind::Thumb } else { BlobKind::Original };
        let id = &self.blob_source(id, kind);
        // Damaged, or sealed with another file key: put aside and fetched again.
        let r = self.open_record_file(id, which)?;
        r.read_all().map_err(|e| self.file_failed(id, kind, e).into())
    }
}

#[path = "session_link.rs"]
mod session_link;
#[path = "session_upgrade.rs"]
mod session_upgrade;
pub(crate) use session_link::LinkWrite;

#[path = "session_dedupe.rs"]
mod session_dedupe;

#[path = "session_relay.rs"]
pub mod session_relay;
pub(crate) use session_dedupe::{HashWriter, TAKEN_BATCH};
#[path = "session_files.rs"]
pub mod session_files;

#[path = "session_import.rs"]
pub(crate) mod session_import;

#[path = "session_cache.rs"]
pub mod session_cache;

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop_sync();
    }
}

/// Run the date-taken explorer to its end, answering its range reads with
/// `read` and its offset question with the computer's local offset. `Err`:
/// a read failed (the file could not be read); `Ok(None)`: the file has no
/// usable date.
fn run_taken(
    mut ex: gleanash_core::taken::Explorer,
    mut read: impl FnMut(u64, u32) -> Result<Vec<u8>, ()>,
) -> Result<Option<gleanash_core::taken::Taken>, ()> {
    use gleanash_core::taken::Step;
    loop {
        match ex.step() {
            Step::Need { offset, len } => ex.feed(read(offset, len)?),
            Step::NeedOffset { utc_ms } => ex.feed_offset(local_offset_minutes(utc_ms)),
            Step::Done(t) => return Ok(t),
        }
    }
}

/// The date taken from a file's own metadata, with its bytes in memory.
fn taken_of_bytes(bytes: &[u8], now_ms: i64) -> Option<gleanash_core::taken::Taken> {
    use gleanash_core::taken::{Explorer, PREFIX};
    let prefix_len = bytes.len().min(PREFIX);
    let ex = Explorer::new(&bytes[..prefix_len], bytes.len() as u64, now_ms);
    run_taken(ex, |offset, len| {
        let start = offset as usize;
        let end = start.saturating_add(len as usize).min(bytes.len());
        Ok(bytes.get(start..end).unwrap_or(&[]).to_vec())
    })
    .ok()
    .flatten()
}

/// [`taken_of_bytes`] for a file on disk, reading only the ranges the
/// explorer asks for.
fn taken_of_path(path: &Path, now_ms: i64) -> Option<gleanash_core::taken::Taken> {
    use gleanash_core::taken::{Explorer, PREFIX};
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let prefix_len = len.min(PREFIX as u64) as usize;
    let mut prefix = vec![0u8; prefix_len];
    if prefix_len > 0 {
        f.read_exact(&mut prefix).ok()?;
    }
    let ex = Explorer::new(&prefix, len, now_ms);
    run_taken(ex, |offset, len| {
        let mut buf = vec![0u8; len as usize];
        f.seek(SeekFrom::Start(offset)).map_err(|_| ())?;
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(()),
            }
        }
        buf.truncate(n);
        Ok(buf)
    })
    .ok()
    .flatten()
}

/// [`taken_of_bytes`] for a sealed original held in the store, reading only
/// the ranges the explorer asks for through its opener (at most 64 KiB at a
/// time, never the whole file). `Err`: a range could not be read.
fn taken_of_sealed<R: gleanash_fileseal::ReadAt>(
    opener: &gleanash_fileseal::Opener<R>,
    now_ms: i64,
) -> Result<Option<gleanash_core::taken::Taken>, ()> {
    use gleanash_core::taken::{Explorer, PREFIX};
    let len = opener.len();
    let prefix_len = len.min(PREFIX as u64) as usize;
    let prefix = if prefix_len > 0 { opener.read_range(0, prefix_len as u64).map_err(|_| ())? } else { Vec::new() };
    let ex = Explorer::new(&prefix, len, now_ms);
    run_taken(ex, |offset, len| opener.read_range(offset, len as u64).map_err(|_| ()))
}

/// The computer's UTC offset in minutes east at `utc_ms` (the date's DST
/// rules apply). Non-Windows builds have no offset yet (0).
fn local_offset_minutes(utc_ms: i64) -> i16 {
    let Some(dt) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(utc_ms) else { return 0 };
    #[cfg(windows)]
    {
        use chrono::{Datelike, Timelike};
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
        let utc = SYSTEMTIME {
            wYear: dt.year().clamp(1, 9999) as u16,
            wMonth: dt.month() as u16,
            wDayOfWeek: dt.weekday().num_days_from_sunday() as u16,
            wDay: dt.day() as u16,
            wHour: dt.hour() as u16,
            wMinute: dt.minute() as u16,
            wSecond: dt.second() as u16,
            wMilliseconds: dt.timestamp_subsec_millis() as u16,
        };
        let mut local = SYSTEMTIME::default();
        let ok = unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) };
        if ok == 0 {
            return 0;
        }
        let secs = |t: &SYSTEMTIME| -> Option<i64> {
            let d = chrono::NaiveDate::from_ymd_opt(i32::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay))?;
            let dt = d.and_hms_milli_opt(u32::from(t.wHour), u32::from(t.wMinute), u32::from(t.wSecond), u32::from(t.wMilliseconds))?;
            Some(dt.and_utc().timestamp())
        };
        let Some(local_s) = secs(&local) else { return 0 };
        let Some(utc_s) = secs(&utc) else { return 0 };
        ((local_s - utc_s) / 60).clamp(i16::MIN as i64, i16::MAX as i64) as i16
    }
    #[cfg(not(windows))]
    {
        let _ = dt;
        0
    }
}

/// The key an item with these folders must be sealed with.
pub(crate) fn key_for(tree: &Tree, doc: &ItemDoc) -> Option<String> {
    let fs: Vec<String> = doc.folder_list().into_iter().filter(|f| tree.folders.contains_key(f)).collect();
    tree.key_of(&fs)
}

pub(crate) fn item_op(keys: &Keys, id: &str, doc: &ItemDoc, kid: Option<&str>) -> Res<Op> {
    let key = keys.get(kid).ok_or(tr("잠긴 폴더를 먼저 열어 주세요"))?;
    let v = crypto::seal_record(key, kind::ITEM, id, &serde_json::to_vec(doc).map_err(|e| e.to_string())?);
    Ok(Op::Put { id: id.into(), kind: kind::ITEM.into(), v, k: kid.map(Into::into) })
}

/// A person's edit of an item's address. For a link item (or an address-only
/// one) the address is the content: only a web address is taken, never none
/// A media item's is where it came from.
fn set_address(d: &mut ItemDoc, url: &str, c: &mut Clock, now: u64) -> Res<()> {
    let mut url = url.trim().to_string();
    if url == d.url {
        return Ok(());
    }
    if link::is_link(d) {
        url = link::tidy_url(&url);
        if !crate::embedlink::web_url(&url) {
            return Err(tr("http:// 또는 https://로 시작하는 주소를 넣어 주세요").into());
        }
    }
    if url != d.url {
        d.set_url(&url, c, now);
    }
    Ok(())
}

/// The window's form of a merged item. A link item shows as a link, and so
/// does an item with an address but no file yet (until it is downloaded).
fn item_of(v: &merge::ItemView) -> Item {
    let f = &v.file;
    let link = f.link || (f.fk.is_empty() && !v.url.is_empty());
    Item {
        id: v.id.clone(),
        name: v.name.clone(),
        ext: if link { "url".into() } else { f.ext.clone() },
        mime: f.mime.clone(),
        size: f.size,
        width: f.width,
        height: f.height,
        tags: v.tags.clone(),
        folders: v.folders.clone(),
        annotation: v.annotation.clone(),
        cite: v.cite.as_ref().map(|c| gleanash_shared::Cite {
            r#type: c.r#type.clone(),
            title: c.title.clone(),
            author: c.author.iter().map(|a| gleanash_shared::CiteName { family: a.family.clone(), given: a.given.clone(), literal: a.literal.clone() }).collect(),
            more: c.more,
            issued: c.issued.clone(),
            container: c.container.clone(),
            volume: c.volume.clone(),
            issue: c.issue.clone(),
            page: c.page.clone(),
            publisher: c.publisher.clone(),
            doi: c.doi.clone(),
            arxiv: c.arxiv.clone(),
            pmcid: c.pmcid.clone(),
            r#abstract: c.r#abstract.clone(),
            pdf: c.pdf.clone(),
            src: c.src.clone(),
        }),
        url: v.url.clone(),
        star: v.star,
        palette: f.palette.clone(),
        palette_w: f.palette_w.clone(),
        added: if f.added > 0 { f.added } else { v.modified as i64 },
        modified: v.modified as i64,
        taken: f.taken,
        taken_off: f.taken_off,
        deleted: v.deleted > 0,
        has_thumb: f.has_thumb,
        fk: f.fk.clone(),
        clip: f.clip.as_ref().map(|c| gleanash_shared::Clip { src: c.src.clone(), sch: c.sch.clone(), a: c.a, b: c.b }),
        board: v.board.as_ref().map(|b| gleanash_shared::Board { n: b.n, bbox: b.bbox, rev: b.rev.clone() }),
        link: f.link,
        ch: if f.link { f.ch.clone() } else { String::new() },
        vault: v.vault.clone(),
        members: v.members.clone(),
    }
}

/// What this app is to the other devices: the `kind` of its device record and of its connections. (The web app's is "web".)
pub const DEVICE_KIND: &str = if cfg!(target_os = "ios") { "ios" } else { "desktop" };

pub fn computer_name() -> String {
    #[cfg(target_os = "ios")]
    return crate::ios::device_name();
    #[cfg(not(target_os = "ios"))]
    std::env::var("COMPUTERNAME").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| tr("이 컴퓨터").into())
}

