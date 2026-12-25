//! The decrypted temporary copies of originals:
//! "open original", copy (Ctrl+C) and dragging out write an original as a
//! plain file in `%TEMP%` (macOS: `NSTemporaryDirectory()`, [`temp_base`]). This module is the only place that writes them, and
//! it keeps a ledger of what it wrote, so they can be found and removed again.
//!
//! - **Root:** `<temp>\gleanash-plain\<instance key>\<purpose>\<item id>\<name>`.
//!   The instance key is a short hash of the app data folder, so the release,
//!   the Beta and a test instance never touch each other's copies.
//!   Purposes: `open`, `copy`, `drag`. A `drag` copy may instead be written in
//!   the person's keep folder (`<dir>\<name>`), as an `external` entry in the
//!   ledger until the drop ends; a file dropped on another app is then kept
//!   ([`PlainCopies::keep_drag`]: out of the ledger, never removed by the app).
//! - **Ledger:** `plain-copies.json` in the app data folder (replaced
//!   atomically), one entry per copy: path (relative to the root, or absolute
//!   for a keep-folder entry), item and library id, purpose, created / last
//!   used time, size, modified time and BLAKE3 right after writing, the locked
//!   folder the item belongs to. It holds file names, so an entry goes when its
//!   copy goes.
//! - **`open` copies** get a random file name (only the extension is kept, so
//!   no trace the OS keeps names the picture) and the read-only attribute (the
//!   default app cannot "save" over it). `copy` and `drag` copies keep the
//!   item's name (`demo::safe_file_name`) and are not read-only: the person's
//!   own copy made from them would inherit the attribute.
//! - **Reuse** only while the file is what was written (size and modified
//!   time of the ledger; a changed time with the same content hash counts too).
//!   Otherwise it is somebody's edit: kept as a *foreign* file, and the item is
//!   decrypted again next to it.
//! - **Removal** (never decided here: the caller says what and when) opens the
//!   file exclusively first (another app has it open: deferred, retried later),
//!   keeps a file that differs from the ledger or one the ledger does not know
//!   in the same folder (an app saved it there: shown as foreign, never
//!   deleted by [`PlainCopies::clear_where`]), otherwise clears the read-only
//!   attribute, deletes the file and the empty folders above it.
//!
//! The clock and the "somebody has it open" probe can be replaced, for tests.

use crate::i18n::tr;
use crate::session::Session;
use gleanash_shared::Item;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::UNIX_EPOCH;

type Res<T> = Result<T, String>;

/// The folder in `%TEMP%` that holds every instance's copies.
pub const ROOT_NAME: &str = "gleanash-plain";
/// The ledger's file name, in the app data folder.
pub const LEDGER_NAME: &str = "plain-copies.json";
/// The folders earlier versions used (no ledger): swept at start (§9).
const LEGACY_NAMES: [&str; 2] = ["gleanash-open", "gleanash-copy"];
/// How many `<id>~n` folders one item may use for copies side by side.
const MAX_SIBLINGS: usize = 50;

/// What a copy is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// "Open original": random file name, read-only.
    Open,
    /// Ctrl+C: the clipboard holds the path.
    Copy,
    /// Dragging out of the window (and its preparation).
    Drag,
}

impl Purpose {
    pub const ALL: [Purpose; 3] = [Purpose::Open, Purpose::Copy, Purpose::Drag];
    /// The folder under the instance root.
    pub fn dir_name(self) -> &'static str {
        match self {
            Purpose::Open => "open",
            Purpose::Copy => "copy",
            Purpose::Drag => "drag",
        }
    }
    fn from_dir_name(s: &str) -> Option<Purpose> {
        Purpose::ALL.into_iter().find(|p| p.dir_name() == s)
    }
}

/// One line of the ledger.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    /// Relative to the instance root, `/`-separated: `<purpose>/<folder>/<name>`; for an `external` entry,
    /// the absolute path in the person's keep folder.
    path: String,
    item: String,
    #[serde(default)]
    lib: String,
    purpose: Purpose,
    /// Unix milliseconds.
    created: u64,
    used: u64,
    size: u64,
    /// Modified time, nanoseconds since the Unix epoch.
    mtime: u64,
    /// BLAKE3 (hex) right after writing; empty for a foreign file.
    #[serde(default)]
    hash: String,
    /// The locked folder the item belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vault: Option<String>,
    /// Not ours any more: another app saved this file (or changed ours).
    #[serde(default, skip_serializing_if = "is_false")]
    foreign: bool,
    /// A removal was asked for and put off (the file is open elsewhere).
    #[serde(default, skip_serializing_if = "is_false")]
    pending: bool,
    /// Being written (an entry left like this after a crash is ours, and goes).
    #[serde(default, skip_serializing_if = "is_false")]
    writing: bool,
    /// The file is in the person's keep folder (dragged out with "keep" on): `path` is absolute and outside
    /// the instance root. While undecided it is still the app's; once kept it leaves the ledger.
    #[serde(default, skip_serializing_if = "is_false")]
    external: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Default, Serialize, Deserialize)]
struct Ledger {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: Vec<Entry>,
}

/// What the app may know about a copy (not its path on screen: the person is
/// not shown where copies are).
#[derive(Clone, Debug, PartialEq)]
pub struct CopyInfo {
    /// A name for this ledger line that is not its path (the page points at a foreign file with it): stable
    /// while the line exists.
    pub id: String,
    pub item: String,
    pub lib: String,
    pub purpose: Purpose,
    /// Unix milliseconds: written, and last asked for (§4 "unused for 15 minutes" counts from `used`).
    pub created: u64,
    pub used: u64,
    pub size: u64,
    /// The locked folder the item belongs to, if any.
    pub vault: Option<String>,
    /// "Saved by another app": kept, never deleted by a clear.
    pub foreign: bool,
    /// A removal was put off because another app has the file open.
    pub pending: bool,
    /// The file's own name (shown only for a foreign file: the name the other app saved it under).
    pub file_name: String,
    /// Internal use only (opening it, telling the shell): never shown.
    pub path: PathBuf,
}

/// The outcome of a removal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Copies deleted.
    pub deleted: usize,
    /// Copies kept because another app has them open (retry later).
    pub deferred: usize,
    /// Files kept because another app saved or changed them.
    pub foreign: usize,
}

impl Report {
    pub fn add(&mut self, o: Report) {
        self.deleted += o.deleted;
        self.deferred += o.deferred;
        self.foreign += o.foreign;
    }
}

/// What a copy is made from.
pub struct Source<'a> {
    pub id: &'a str,
    pub lib: &'a str,
    /// The item's file name with its extension.
    pub file_name: &'a str,
    pub ext: &'a str,
    /// The locked folder it belongs to.
    pub vault: Option<&'a str>,
    /// An internet shortcut the app writes itself from a checked web address ([`PlainCopies::create_link`]):
    /// `file_name` (`<name>.url`) is kept as it is, not given `.txt` as a shell-read name otherwise is.
    pub link: bool,
}

pub struct PlainCopies {
    root: PathBuf,
    ledger: PathBuf,
    legacy: Vec<PathBuf>,
    clock: Box<dyn Fn() -> u64 + Send + Sync>,
    in_use: Box<dyn Fn(&Path) -> bool + Send + Sync>,
    /// The Recent folder whose shortcuts to deleted copies go (`recentlinks`, §8 row 4); `None`: not touched.
    recent: Option<PathBuf>,
}

/// The instances made by [`PlainCopies::for_app`], by app data folder.
static REGISTRY: Mutex<Vec<(PathBuf, Arc<PlainCopies>)>> = Mutex::new(Vec::new());

/// One writer of the ledger at a time (its file is read, changed and replaced as a whole).
static LEDGER_LOCK: Mutex<()> = Mutex::new(());
/// Copies being written right now: (root, item id, purpose). A second request
/// for the same copy waits for the first, then reuses its file.
static INFLIGHT: Mutex<BTreeSet<(PathBuf, String, Purpose)>> = Mutex::new(BTreeSet::new());
static INFLIGHT_DONE: Condvar = Condvar::new();

struct Flight(Option<(PathBuf, String, Purpose)>);

impl Flight {
    fn take(root: &Path, item: &str, purpose: Purpose) -> Flight {
        let key = (root.to_path_buf(), item.to_string(), purpose);
        let mut g = INFLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        while g.contains(&key) {
            g = INFLIGHT_DONE.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        g.insert(key.clone());
        Flight(Some(key))
    }
    fn busy(root: &Path, item: &str, purpose: Purpose) -> bool {
        INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).contains(&(root.to_path_buf(), item.to_string(), purpose))
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        if let Some(k) = self.0.take() {
            INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
            INFLIGHT_DONE.notify_all();
        }
    }
}

fn lock_ledger() -> std::sync::MutexGuard<'static, ()> {
    LEDGER_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn mtime_ns(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

/// The id of a ledger line: a short hash of its relative path (no path leaves the app).
fn entry_id(rel: &str) -> String {
    blake3::hash(rel.as_bytes()).to_hex()[..16].to_string()
}

fn hash_file(p: &Path) -> std::io::Result<String> {
    let mut h = blake3::Hasher::new();
    h.update_reader(std::fs::File::open(p)?)?;
    Ok(h.finalize().to_hex().to_string())
}

/// Whether another program has `p` open: it cannot be opened with sharing
/// refused. (Where there is no share mode, nothing is ever reported open.)
#[cfg(windows)]
fn default_in_use(p: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    match std::fs::OpenOptions::new().read(true).share_mode(0).open(p) {
        Ok(_) => false,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}
/// macOS: **unknown, so never "open"**. A sandboxed app cannot see which files other
/// processes have open (`proc_listpids` lists none of them, `lsof` is refused), and there is
/// no share mode to try. So a copy is only ever removed by the idle rule (15 minutes unused) and never put off
/// because somebody holds it. Deleting a file another app holds open is harmless to that app: the holder keeps its
/// descriptor (an unlinked file lives until it is closed).
#[cfg(not(windows))]
fn default_in_use(_: &Path) -> bool {
    false
}

/// The temp folder the copies' root lives in: `NSTemporaryDirectory()` on macOS (a sandboxed app's container `tmp/`,
/// where other apps may read the copies), else `std::env::temp_dir()`.
pub fn temp_base() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        crate::macclip::temp_dir()
    }
    #[cfg(not(target_os = "macos"))]
    std::env::temp_dir()
}

#[allow(clippy::permissions_set_readonly_false)]
fn set_readonly(p: &Path, on: bool) -> std::io::Result<()> {
    let mut perm = std::fs::metadata(p)?.permissions();
    if perm.readonly() == on {
        return Ok(());
    }
    perm.set_readonly(on);
    std::fs::set_permissions(p, perm)
}

/// The extension an `open` copy of an item with the record extension `ext` gets (letters and digits only, at most
/// 10 of them, lower case; empty: none). What the shell decides by (`backend::openable`).
pub fn open_ext(ext: &str) -> String {
    ext.chars().filter(|c| c.is_ascii_alphanumeric()).take(10).collect::<String>().to_ascii_lowercase()
}

/// `a8f3k2…` + the extension ([`open_ext`]).
fn random_name(ext: &str) -> String {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        b = (now_ms() ^ std::process::id() as u64).to_le_bytes();
    }
    let stem: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let ext = open_ext(ext);
    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

/// Every file (not following links) and folder below `dir`, folders deepest last-visited first.
fn walk(dir: &Path, files: &mut Vec<PathBuf>, dirs: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(&e.path(), files, dirs);
            dirs.push(e.path());
        } else if t.is_file() {
            files.push(e.path());
        }
    }
}

/// Remove the half-written files (`*.part`) in a copy's folder.
fn remove_parts(dir: &Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if f.path().extension().is_some_and(|e| e == "part") && f.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Remove the half-written files the app wrote in a folder it shares with the person (the keep folder):
/// only `gl-<id>.part` of [`crate::export::create_part`], never a file the person named.
fn remove_our_parts(dir: &Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_prefix("gl-").and_then(|r| r.strip_suffix(".part")) else { continue };
        if id.len() == 14 && gleanash_store::valid_id(id) && f.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// A relative ledger path is only plain names (nothing that leaves the root).
fn rel_ok(rel: &str) -> bool {
    !rel.is_empty() && Path::new(rel).components().all(|c| matches!(c, Component::Normal(_)))
}

/// A ledger path is usable: a plain relative path under the root, or an absolute file path for an `external`
/// entry in the keep folder.
fn entry_ok(e: &Entry) -> bool {
    if !e.external {
        return rel_ok(&e.path);
    }
    let p = Path::new(&e.path);
    p.is_absolute() && p.file_name().is_some() && p.components().all(|c| !matches!(c, Component::ParentDir))
}

/// Whether two folders are the same one (the keep folder may be written with either separator or case on Windows).
fn same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// `name.ext` -> (`name`, `.ext`); `name` -> (`name`, ""), as `name (2).ext` is made from it.
fn split_name(file: &str) -> (String, String) {
    match file.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (file.to_string(), String::new()),
    }
}

enum Verdict {
    Intact,
    Edited,
    Missing,
}

#[derive(PartialEq)]
enum Outcome {
    Gone,
    Deferred,
    Foreign,
    /// Being written (or reused) at this moment: not touched now, marked `pending`.
    Busy,
}

impl PlainCopies {
    /// The copies of the instance that keeps its data in `app_dir`, below `temp`.
    pub fn new(app_dir: &Path, temp: &Path) -> PlainCopies {
        // Created first: the key is the hash of the canonical path, and that
        // changes once the folder exists.
        let _ = std::fs::create_dir_all(app_dir);
        let key: String = crate::dpapi::path_hash(app_dir).chars().take(10).collect();
        // macOS: a folder whose name ends in `.noindex` is left out of the Spotlight index (measured: a copy in a
        // container's `tmp/` is otherwise found by name, picture attributes and all). Below `gleanash-plain/` and
        // before the purpose folders, so the page's and the shell's check for the app's own files (`gleanash-plain/<key>/drag|copy`) still holds.
        #[cfg(target_os = "macos")]
        let key = format!("{key}.noindex");
        PlainCopies {
            root: temp.join(ROOT_NAME).join(key),
            ledger: app_dir.join(LEDGER_NAME),
            legacy: LEGACY_NAMES.iter().map(|n| temp.join(n)).collect(),
            clock: Box::new(now_ms),
            in_use: Box::new(default_in_use),
            recent: None,
        }
    }

    /// The instance of the app data folder `app`: the one registered for it
    /// ([`PlainCopies::register`], tests), else a new one below the user's temp
    /// folder, kept for the next call. Every user of the copies of one profile
    /// (the dispatcher and its jobs) goes through here, so they share the clock
    /// and the probe. The folders of earlier versions are swept only for the
    /// real profile (they belong to the user, not to a test's app folder).
    pub fn for_app(app: &Path) -> Arc<PlainCopies> {
        let mut reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, pc)) = reg.iter().find(|(a, _)| a == app) {
            return pc.clone();
        }
        let mut pc = PlainCopies::new(app, &temp_base());
        // Only Windows had an earlier version that wrote `gleanash-open` / `gleanash-copy`: elsewhere nothing to sweep.
        if !cfg!(windows) || crate::dpapi::app_dir().as_deref() != Some(app) {
            pc.legacy.clear();
        } else {
            // The real profile: the shortcuts Windows made to its copies go with them.
            pc = pc.with_recent(crate::recentlinks::default_dir());
        }
        let pc = Arc::new(pc);
        reg.push((app.to_path_buf(), pc.clone()));
        pc
    }

    /// Make `pc` the instance [`PlainCopies::for_app`] gives for `app` (tests: a clock and a probe of their own).
    pub fn register(app: &Path, pc: PlainCopies) -> Arc<PlainCopies> {
        let pc = Arc::new(pc);
        let mut reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|(a, _)| a != app);
        reg.push((app.to_path_buf(), pc.clone()));
        pc
    }

    /// The clock now (Unix milliseconds).
    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// The clock (Unix milliseconds).
    pub fn with_clock(mut self, f: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        self.clock = Box::new(f);
        self
    }
    /// The "does another program have this file open" probe.
    pub fn with_in_use(mut self, f: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        self.in_use = Box::new(f);
        self
    }
    /// The folders of earlier versions that [`PlainCopies::startup`] sweeps.
    pub fn with_legacy(mut self, dirs: Vec<PathBuf>) -> Self {
        self.legacy = dirs;
        self
    }

    /// The Recent folder to clean after copies were deleted (`None`: leave it alone; the default).
    pub fn with_recent(mut self, dir: Option<PathBuf>) -> Self {
        self.recent = dir;
        self
    }

    /// This instance's folder of copies.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn abs(&self, e: &Entry) -> PathBuf {
        if e.external {
            PathBuf::from(&e.path)
        } else {
            self.at(&e.path)
        }
    }

    /// The file at a ledger path (`drag/<id>/<name>`, always `/`): joined part by part, so the path has the
    /// system's separators only. A `/` in a Windows path is taken by the file calls but refused by the shell's
    /// parser (`SHParseDisplayName`: E_INVALIDARG), so a drag out of such a path never started.
    fn at(&self, rel: &str) -> PathBuf {
        rel.split('/').fold(self.root.clone(), |p, c| p.join(c))
    }

    // -------------------------------------------------------------- ledger

    /// The ledger, or `None` when it is unreadable (or gone while copies are on disk).
    fn load(&self) -> Option<Ledger> {
        match std::fs::read(&self.ledger) {
            Ok(b) => serde_json::from_slice::<Ledger>(&b).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let (mut files, mut dirs) = (vec![], vec![]);
                walk(&self.root, &mut files, &mut dirs);
                files.is_empty().then(Ledger::default)
            }
            Err(_) => None,
        }
    }

    /// macOS: the root is made before its first copy and left out of Time Machine's backups and local snapshots
    /// (`NSURLIsExcludedFromBackupKey`, allowed in the sandbox), so no backup keeps a copy that was there when it ran.
    /// A failure leaves the copy as it would have been.
    #[cfg(target_os = "macos")]
    fn prepare_root(&self) {
        if !self.root.exists() && std::fs::create_dir_all(&self.root).is_ok() {
            let _ = crate::apple::exclude_from_backup(&self.root);
        }
    }

    fn save(&self, l: &Ledger) -> Res<()> {
        let mut l2 = Ledger { version: 1, entries: vec![] };
        l2.entries.clone_from(&l.entries);
        let bytes = serde_json::to_vec(&l2).map_err(|e| e.to_string())?;
        if let Some(d) = self.ledger.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let tmp = self.ledger.with_extension("tmp");
        let w = (|| {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, &self.ledger)
        })();
        w.map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }

    /// The ledger to work with. An unreadable one is replaced after a sweep of
    /// the root alone ([`PlainCopies::sweep_unknown`]). Call with the ledger lock held.
    fn open_ledger(&self) -> Ledger {
        self.open_ledger_counted().0
    }

    /// [`PlainCopies::open_ledger`], and how many files the repair sweep deleted.
    fn open_ledger_counted(&self) -> (Ledger, Report) {
        match self.load() {
            Some(l) => (l, Report::default()),
            None => {
                let mut l = Ledger::default();
                let rep = self.sweep_unknown(&mut l);
                let _ = self.save(&l);
                (l, rep)
            }
        }
    }

    /// The ledger is lost: the root is all there is. Without the ledger a file
    /// that an app saved cannot be told from our own copy, except one thing: an
    /// `open` copy is read-only, so a writable file there was written by an
    /// app (kept as foreign). Everything else that no app has open goes; what
    /// is open is entered as ours, to be removed later.
    fn sweep_unknown(&self, l: &mut Ledger) -> Report {
        let mut rep = Report::default();
        let (mut files, mut dirs) = (vec![], vec![]);
        walk(&self.root, &mut files, &mut dirs);
        let now = (self.clock)();
        for f in files {
            let Some((purpose, item, rel)) = self.locate(&f) else { continue };
            if Flight::busy(&self.root, &item, purpose) {
                continue;
            }
            if f.extension().is_some_and(|e| e == "part") {
                let _ = std::fs::remove_file(&f);
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&f) else { continue };
            if !meta.is_file() {
                continue;
            }
            let foreign = purpose == Purpose::Open && !meta.permissions().readonly();
            if !foreign {
                if !(self.in_use)(&f) {
                    let _ = set_readonly(&f, false);
                    if std::fs::remove_file(&f).is_ok() {
                        rep.deleted += 1;
                        continue;
                    }
                }
            }
            l.entries.push(Entry {
                path: rel,
                item,
                lib: String::new(),
                purpose,
                created: now,
                used: now,
                size: meta.len(),
                mtime: mtime_ns(&meta),
                hash: if foreign { String::new() } else { hash_file(&f).unwrap_or_default() },
                vault: None,
                foreign,
                pending: !foreign,
                writing: false,
                external: false,
            });
        }
        self.prune_all(&dirs);
        rep
    }

    /// Purpose, item id and ledger path of a file below the root (`None` outside the layout or a non-UTF-8 name).
    fn locate(&self, f: &Path) -> Option<(Purpose, String, String)> {
        let rel = f.strip_prefix(&self.root).ok()?;
        let comps: Vec<&str> = rel.components().map(|c| c.as_os_str().to_str()).collect::<Option<_>>()?;
        if comps.len() < 3 {
            return None;
        }
        let purpose = Purpose::from_dir_name(comps[0])?;
        let item = comps[1].split('~').next()?.to_string();
        Some((purpose, item, comps.join("/")))
    }

    /// Enter every file below `dir` that the ledger does not know as a foreign file.
    fn adopt_foreign(&self, l: &mut Ledger, dir: &Path) {
        let (mut files, mut dirs) = (vec![], vec![]);
        walk(dir, &mut files, &mut dirs);
        let known: HashSet<String> = l.entries.iter().map(|e| e.path.clone()).collect();
        let now = (self.clock)();
        for f in files {
            let Some((purpose, item, rel)) = self.locate(&f) else { continue };
            // A half-written copy of a request in progress, or what a crash left (removed at start).
            if known.contains(&rel) || f.extension().is_some_and(|e| e == "part") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&f) else { continue };
            let sibling = l.entries.iter().find(|e| e.item == item);
            let (lib, vault) = sibling.map(|e| (e.lib.clone(), e.vault.clone())).unwrap_or_default();
            l.entries.push(Entry {
                path: rel,
                item,
                lib,
                purpose,
                created: now,
                used: now,
                size: meta.len(),
                mtime: mtime_ns(&meta),
                hash: String::new(),
                vault,
                foreign: true,
                pending: false,
                writing: false,
                external: false,
            });
        }
    }

    // -------------------------------------------------------------- making a copy

    /// The decrypted original of `it` as a file for `purpose`: written once
    /// (through a `.part` file, so a half-written file is never used), then
    /// used again while it is unchanged. Brings the original from another
    /// device first if needed.
    pub fn create(&self, s: &Session, it: &Item, purpose: Purpose, progress: &dyn Fn(String)) -> Res<PathBuf> {
        self.create_in(s, it, purpose, None, progress)
    }

    /// [`PlainCopies::create`] with `keep`: for a `drag` copy, the folder the person chose to keep dragged-out files in
    /// (the file goes there directly, named after the item; `None`: the temp folder).
    pub fn create_in(&self, s: &Session, it: &Item, purpose: Purpose, keep: Option<&Path>, progress: &dyn Fn(String)) -> Res<PathBuf> {
        let lib = s.lib_id();
        let src = Source { id: &it.id, lib: &lib, file_name: &it.full_name(), ext: &it.ext, vault: it.vault.as_deref(), link: false };
        self.create_with_keep(&src, purpose, keep, &|path| {
            // A merged entry: whichever of its records has the original here.
            let from = s.original_source(&it.id);
            s.ensure_original(&from, progress).and_then(|_| s.write_original_to(&from, path)).map(|_| ())
        })
    }

    /// A link item (a web address, no file) as an internet shortcut `<name>.url` for `purpose` (drag out):
    /// only for an address the shell may get (the export's check), and the file holds
    /// that address alone. Marked as from the internet, as the export's.
    pub fn create_link(&self, s: &Session, it: &Item, purpose: Purpose) -> Res<PathBuf> {
        self.create_link_in(s, it, purpose, None)
    }

    /// [`PlainCopies::create_link`] with `keep` as in [`PlainCopies::create_in`].
    pub fn create_link_in(&self, s: &Session, it: &Item, purpose: Purpose, keep: Option<&Path>) -> Res<PathBuf> {
        let bytes = crate::export::shortcut(&it.url).ok_or_else(|| tr("웹 주소가 아닙니다").to_string())?;
        let lib = s.lib_id();
        let stem = crate::demo::safe_name(&it.name);
        let file = format!("{}.url", if stem.is_empty() { "link" } else { &stem });
        let src = Source { id: &it.id, lib: &lib, file_name: &file, ext: "url", vault: it.vault.as_deref(), link: true };
        self.create_with_keep(&src, purpose, keep, &|path| {
            std::fs::write(path, &bytes).map_err(|e| e.to_string())?;
            crate::export::mark_from_internet(path);
            Ok(())
        })
    }

    /// [`PlainCopies::create`] with the writing of the file given: `write(path)`
    /// puts the decrypted bytes at `path` (its folder exists).
    pub fn create_with(&self, src: &Source, purpose: Purpose, write: &dyn Fn(&Path) -> Res<()>) -> Res<PathBuf> {
        self.create_with_keep(src, purpose, None, write)
    }

    fn create_with_keep(&self, src: &Source, purpose: Purpose, keep: Option<&Path>, write: &dyn Fn(&Path) -> Res<()>) -> Res<PathBuf> {
        // Ids come from records any device may write: only well-formed ones become folder names.
        if !gleanash_store::valid_id(src.id) {
            return Err(tr("이 항목은 열 수 없습니다").into());
        }
        let keep_dir = if purpose == Purpose::Drag { keep } else { None };
        let external = keep_dir.is_some();
        let _flight = Flight::take(&self.root, src.id, purpose);
        let now = (self.clock)();
        // Reuse, or choose a new place and enter it before anything is written.
        let (path, rel) = {
            let _g = lock_ledger();
            let mut l = self.open_ledger();
            let mut hit = None;
            let mut gone = vec![];
            for (i, e) in l.entries.iter_mut().enumerate() {
                if e.item != src.id || e.lib != src.lib || e.purpose != purpose || e.foreign || e.writing || !entry_ok(e) || e.external != external {
                    continue;
                }
                if let Some(dir) = keep_dir {
                    if !Path::new(&e.path).parent().is_some_and(|p| same_dir(p, dir)) {
                        continue;
                    }
                }
                match self.verify(e) {
                    Verdict::Intact => {
                        hit = Some(i);
                        break;
                    }
                    Verdict::Edited => {
                        e.foreign = true;
                        e.hash.clear();
                    }
                    Verdict::Missing => gone.push(i),
                }
            }
            if let Some(i) = hit {
                let e = &mut l.entries[i];
                e.used = now;
                e.pending = false;
                let p = self.abs(e);
                self.save(&l)?;
                return Ok(p);
            }
            for i in gone.into_iter().rev() {
                l.entries.remove(i);
            }
            let name = if purpose == Purpose::Open {
                None
            } else if src.link {
                Some(src.file_name.to_string())
            } else {
                Some(crate::demo::safe_file_name(src.file_name))
            };
            let mut chosen = None;
            if let Some(dir) = keep_dir {
                let file = name.clone().unwrap_or_else(|| random_name(src.ext));
                let (stem, ext) = split_name(&file);
                for n in 1..=MAX_SIBLINGS {
                    let dest = if n == 1 { dir.join(&file) } else { dir.join(format!("{stem} ({n}){ext}")) };
                    if !dest.exists() && !l.entries.iter().any(|e| e.external && entry_ok(e) && Path::new(&e.path) == dest.as_path()) {
                        chosen = Some((dest.clone(), dest.to_string_lossy().into_owned()));
                        break;
                    }
                }
            } else {
                for n in 1..=MAX_SIBLINGS {
                    let folder = if n == 1 { src.id.to_string() } else { format!("{}~{n}", src.id) };
                    let file = name.clone().unwrap_or_else(|| random_name(src.ext));
                    let rel = format!("{}/{folder}/{file}", purpose.dir_name());
                    let p = self.at(&rel);
                    if !p.exists() && !l.entries.iter().any(|e| e.path == rel) {
                        chosen = Some((p, rel));
                        break;
                    }
                }
            }
            let (path, rel) = chosen.ok_or_else(|| tr("이 항목은 열 수 없습니다").to_string())?;
            l.entries.push(Entry {
                path: rel.clone(),
                item: src.id.to_string(),
                lib: src.lib.to_string(),
                purpose,
                created: now,
                used: now,
                size: 0,
                mtime: 0,
                hash: String::new(),
                vault: src.vault.map(String::from),
                foreign: false,
                pending: false,
                writing: true,
                external,
            });
            // Nowhere to record it: no copy.
            self.save(&l)?;
            (path, rel)
        };
        // The write itself, outside the lock (a video takes a while).
        let made = (|| -> Res<(u64, u64, String)> {
            #[cfg(target_os = "macos")]
            if !external {
                self.prepare_root();
            }
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            write(&path)?;
            let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
            let hash = hash_file(&path).map_err(|e| e.to_string())?;
            if purpose == Purpose::Open {
                set_readonly(&path, true).map_err(|e| e.to_string())?;
            }
            Ok((meta.len(), mtime_ns(&std::fs::metadata(&path).map_err(|e| e.to_string())?), hash))
        })();
        let _g = lock_ledger();
        let mut l = self.open_ledger();
        // A clear that came while the file was written (a locked folder shut, "remove all copies") marked the line
        // `pending`: the file goes now, and nobody gets its path.
        let cleared = l.entries.iter().any(|e| e.path == rel && e.pending);
        if let (true, Ok((size, mtime, hash))) = (cleared, &made) {
            if let Some(i) = l.entries.iter().position(|e| e.path == rel) {
                // An ordinary pending line now: when the file cannot be deleted at once, the timer tries again.
                let e = &mut l.entries[i];
                e.writing = false;
                (e.size, e.mtime, e.hash) = (*size, *mtime, hash.clone());
                if self.delete_file(e) == Outcome::Gone {
                    l.entries.remove(i);
                }
            }
            if let Some(d) = path.parent() {
                self.prune(d);
            }
            let _ = self.save(&l);
            return Err(tr("이 항목은 열 수 없습니다").into());
        }
        match made {
            Ok((size, mtime, hash)) => {
                match l.entries.iter_mut().find(|e| e.path == rel) {
                    Some(e) => {
                        e.writing = false;
                        e.size = size;
                        e.mtime = mtime;
                        e.hash = hash;
                    }
                    None => l.entries.push(Entry {
                        path: rel,
                        item: src.id.to_string(),
                        lib: src.lib.to_string(),
                        purpose,
                        created: now,
                        used: now,
                        size,
                        mtime,
                        hash,
                        vault: src.vault.map(String::from),
                        foreign: false,
                        pending: false,
                        writing: false,
                        external,
                    }),
                }
                self.save(&l)?;
                Ok(path)
            }
            Err(e) => {
                l.entries.retain(|x| x.path != rel);
                let _ = set_readonly(&path, false);
                let _ = std::fs::remove_file(&path);
                if let Some(d) = path.parent() {
                    if !external {
                        remove_parts(d);
                    }
                    self.prune(d);
                }
                let _ = self.save(&l);
                Err(e)
            }
        }
    }

    /// The `drag` copies of `ids` in the keep folder are kept: out of the ledger, left on disk; the app never
    /// removes them (an app drop with the setting on). Returns how many files were kept.
    pub fn keep_drag(&self, ids: &[String]) -> usize {
        let _g = lock_ledger();
        let mut l = self.open_ledger();
        let mut kept = 0;
        let mut rest = Vec::with_capacity(l.entries.len());
        for e in l.entries.drain(..) {
            let mine = e.external && e.purpose == Purpose::Drag && !e.writing && !e.foreign && entry_ok(&e) && ids.iter().any(|i| i == &e.item);
            if mine {
                if self.abs(&e).is_file() {
                    kept += 1;
                }
            } else {
                rest.push(e);
            }
        }
        l.entries = rest;
        let _ = self.save(&l);
        kept
    }

    /// Is the file what was written? (Refreshes the stored time when only the time changed.)
    fn verify(&self, e: &mut Entry) -> Verdict {
        let p = self.abs(e);
        let m = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Verdict::Missing,
            Err(_) => return Verdict::Edited,
        };
        if !m.is_file() {
            return Verdict::Edited;
        }
        if m.len() == e.size && mtime_ns(&m) == e.mtime {
            return Verdict::Intact;
        }
        if m.len() == e.size && !e.hash.is_empty() && hash_file(&p).is_ok_and(|h| h == e.hash) {
            e.mtime = mtime_ns(&m);
            return Verdict::Intact;
        }
        e.size = m.len();
        e.mtime = mtime_ns(&m);
        Verdict::Edited
    }

    // -------------------------------------------------------------- what exists

    /// The copies that exist (not the ones being written now), oldest first.
    pub fn list(&self) -> Vec<CopyInfo> {
        let _g = lock_ledger();
        let l = self.open_ledger();
        self.infos(&l)
    }

    fn infos(&self, l: &Ledger) -> Vec<CopyInfo> {
        let mut v: Vec<CopyInfo> = l.entries.iter().filter(|e| !e.writing && entry_ok(e)).map(|e| self.info(e)).collect();
        v.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| a.path.cmp(&b.path)));
        v
    }

    fn info(&self, e: &Entry) -> CopyInfo {
        CopyInfo {
            id: entry_id(&e.path),
            item: e.item.clone(),
            lib: e.lib.clone(),
            purpose: e.purpose,
            created: e.created,
            used: e.used,
            size: e.size,
            vault: e.vault.clone(),
            foreign: e.foreign,
            pending: e.pending,
            file_name: Path::new(&e.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            path: self.abs(e),
        }
    }

    // -------------------------------------------------------------- removing

    /// Remove the copies `pick` chooses. A copy another app has open stays
    /// (and is marked for a retry); a file that is not what was written, or one
    /// the ledger does not know in the folder of a copy, stays and is marked
    /// foreign.
    pub fn clear_where(&self, pick: impl Fn(&CopyInfo) -> bool) -> Report {
        let _g = lock_ledger();
        let mut l = self.open_ledger();
        let r = self.clear_inner(&mut l, &pick);
        let _ = self.save(&l);
        drop(_g);
        if r.deleted > 0 {
            self.forget_recent();
        }
        r
    }

    /// Every copy of the item (all its purposes).
    pub fn clear_item(&self, item: &str) -> Report {
        self.clear_where(|c| c.item == item)
    }
    /// Every copy of the items of a library (closing it, disconnecting, wiping).
    pub fn clear_library(&self, lib: &str) -> Report {
        self.clear_where(|c| c.lib == lib)
    }
    /// Every copy for a purpose.
    pub fn clear_purpose(&self, purpose: Purpose) -> Report {
        self.clear_where(|c| c.purpose == purpose)
    }
    /// The copies of items in one locked folder (locking it again).
    pub fn clear_vault(&self, folder: &str) -> Report {
        self.clear_where(|c| c.vault.as_deref() == Some(folder))
    }
    /// The copies of items in any locked folder.
    pub fn clear_vaults(&self) -> Report {
        self.clear_where(|c| c.vault.is_some())
    }
    pub fn clear_all(&self) -> Report {
        self.clear_where(|_| true)
    }
    /// Try again what was put off.
    pub fn retry_pending(&self) -> Report {
        self.clear_where(|c| c.pending)
    }
    /// Whether anything waits for a retry (to run a timer only then).
    pub fn has_pending(&self) -> bool {
        self.list().iter().any(|c| c.pending)
    }

    /// Whether the minute timer has anything to do: a copy that expires when
    /// unused (`open`, `drag`) or one whose removal was put off. A `copy` copy
    /// goes only at a trigger, a foreign file never.
    pub fn timer_needed(&self) -> bool {
        self.list().iter().any(|c| !c.foreign && (c.pending || c.purpose != Purpose::Copy))
    }

    /// One round of the minute timer (§4): `open` and `drag` copies that another
    /// app has open now count as used now; those unused for `idle_ms` are
    /// removed, and so is whatever was put off before (tried again). `copy`
    /// copies are not looked at here.
    pub fn tick(&self, idle_ms: u64) -> Report {
        let _g = lock_ledger();
        let mut l = self.open_ledger();
        let now = (self.clock)();
        for e in l.entries.iter_mut() {
            if e.writing || e.foreign || e.purpose == Purpose::Copy || !entry_ok(e) {
                continue;
            }
            if (self.in_use)(&self.abs(e)) {
                e.used = now;
            }
        }
        let r = self.clear_inner(&mut l, &|c| c.pending || (!c.foreign && c.purpose != Purpose::Copy && now.saturating_sub(c.used) >= idle_ms));
        let _ = self.save(&l);
        r
    }

    /// The foreign file the page named by `id` (see [`CopyInfo::id`]).
    pub fn foreign(&self, id: &str) -> Option<CopyInfo> {
        self.list().into_iter().find(|c| c.foreign && c.id == id)
    }

    /// Whether another app has the file open now.
    pub fn is_open(&self, p: &Path) -> bool {
        p.exists() && (self.in_use)(p)
    }

    /// Move a foreign file into `dir` (a folder the person chose), under its own name (`name (2).ext` when that
    /// is taken), and take it out of the ledger. Returns the file name it got.
    pub fn export_foreign(&self, id: &str, dir: &Path) -> Res<String> {
        let c = self.foreign(id).ok_or_else(|| tr("이 항목은 열 수 없습니다").to_string())?;
        if !dir.is_dir() {
            return Err(tr("폴더를 찾을 수 없습니다").into());
        }
        if self.is_open(&c.path) {
            return Err(tr("다른 앱이 열고 있어 지금은 옮길 수 없습니다").into());
        }
        let (stem, ext) = match c.file_name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
            _ => (c.file_name.clone(), String::new()),
        };
        let mut dest = dir.join(&c.file_name);
        let mut n = 1;
        while dest.exists() {
            n += 1;
            dest = dir.join(format!("{stem} ({n}){ext}"));
        }
        std::fs::copy(&c.path, &dest).map_err(|e| e.to_string())?;
        // A copy of a read-only file would be read-only: the person's own file is not.
        let _ = set_readonly(&dest, false);
        // If this fails the file is where the person wanted it and the old one stays (it is listed again).
        self.discard_foreign(&c.path)?;
        Ok(dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
    }

    /// Delete a foreign file the person chose to discard (never one another app has open).
    pub fn discard_foreign(&self, path: &Path) -> Res<()> {
        let _g = lock_ledger();
        let mut l = self.open_ledger();
        let i = l.entries.iter().position(|e| e.foreign && entry_ok(e) && self.abs(e) == path).ok_or_else(|| tr("이 항목은 열 수 없습니다").to_string())?;
        let p = self.abs(&l.entries[i]);
        if p.exists() && (self.in_use)(&p) {
            return Err("another app has this file open".into());
        }
        let _ = set_readonly(&p, false);
        match std::fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        l.entries.remove(i);
        if let Some(d) = p.parent() {
            self.prune(d);
        }
        self.save(&l)
    }

    fn clear_inner(&self, l: &mut Ledger, pick: &dyn Fn(&CopyInfo) -> bool) -> Report {
        let mut rep = Report::default();
        // Files in the folders of the chosen copies that the ledger does not
        // know were saved by an app: entered first (they take their item's
        // library from the copy beside them), and never deleted.
        let dirs: BTreeSet<PathBuf> = l.entries.iter().filter(|e| !e.external && entry_ok(e) && pick(&self.info(e))).filter_map(|e| self.abs(e).parent().map(Path::to_path_buf)).collect();
        for d in dirs.iter().filter(|d| d.exists()) {
            self.adopt_foreign(l, d);
        }
        let mut touched: BTreeSet<PathBuf> = BTreeSet::new();
        let mut kept = Vec::with_capacity(l.entries.len());
        for mut e in std::mem::take(&mut l.entries) {
            // A line that points out of the root is not ours: dropped, never followed.
            if !entry_ok(&e) {
                continue;
            }
            if !pick(&self.info(&e)) {
                kept.push(e);
                continue;
            }
            if let Some(d) = self.abs(&e).parent() {
                touched.insert(d.to_path_buf());
            }
            match self.delete_one(&mut e) {
                Outcome::Gone => rep.deleted += 1,
                Outcome::Deferred => {
                    rep.deferred += 1;
                    kept.push(e);
                }
                Outcome::Foreign => {
                    rep.foreign += 1;
                    kept.push(e);
                }
                Outcome::Busy => kept.push(e),
            }
        }
        l.entries = kept;
        for d in touched {
            self.prune(&d);
        }
        rep
    }

    fn delete_one(&self, e: &mut Entry) -> Outcome {
        if Flight::busy(&self.root, &e.item, e.purpose) {
            // Asked for while it is written (or just reused): the writer deletes it before giving its path
            // ([`PlainCopies::create_with`]), else the timer tries again.
            e.pending = true;
            return Outcome::Busy;
        }
        self.delete_file(e)
    }

    /// [`PlainCopies::delete_one`] for a copy nobody writes now (or the writer itself).
    fn delete_file(&self, e: &mut Entry) -> Outcome {
        let p = self.abs(e);
        let meta = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                p.parent().inspect(|d| {
                    if e.external {
                        if e.writing {
                            remove_our_parts(d);
                        }
                    } else {
                        remove_parts(d);
                    }
                });
                return Outcome::Gone;
            }
            Err(_) => {
                e.pending = true;
                return Outcome::Deferred;
            }
        };
        if e.foreign || !meta.is_file() {
            e.foreign = true;
            return Outcome::Foreign;
        }
        if (self.in_use)(&p) {
            e.pending = true;
            return Outcome::Deferred;
        }
        if !e.writing {
            let same = meta.len() == e.size && mtime_ns(&meta) == e.mtime;
            let same_content = same || (meta.len() == e.size && !e.hash.is_empty() && hash_file(&p).is_ok_and(|h| h == e.hash));
            if !same_content {
                e.foreign = true;
                e.size = meta.len();
                e.mtime = mtime_ns(&meta);
                e.hash.clear();
                return Outcome::Foreign;
            }
        }
        let was_readonly = meta.permissions().readonly();
        if was_readonly {
            let _ = set_readonly(&p, false);
        }
        match std::fs::remove_file(&p) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                if was_readonly {
                    let _ = set_readonly(&p, true);
                }
                e.pending = true;
                return Outcome::Deferred;
            }
        }
        if !e.external {
            p.parent().inspect(|d| remove_parts(d));
        }
        Outcome::Gone
    }

    /// Remove `d` and the folders above it while they are empty, up to (not including) the root.
    fn prune(&self, d: &Path) {
        let mut d = d;
        while d != self.root && d.starts_with(&self.root) {
            if std::fs::remove_dir(d).is_err() {
                break;
            }
            match d.parent() {
                Some(p) => d = p,
                None => break,
            }
        }
    }

    fn prune_all(&self, dirs: &[PathBuf]) {
        // `walk` lists a folder after the ones inside it.
        for d in dirs {
            self.prune(d);
        }
    }

    // -------------------------------------------------------------- at start

    /// At the start of the app: remove what the last run left (copies in the
    /// ledger, a copy that was being written when it crashed, a lost ledger's
    /// files) and the folders of earlier versions, which have no ledger: what
    /// no app has open goes, what is open stays for the next start. Files
    /// that an app saved are entered as foreign and kept.
    pub fn startup(&self) -> Report {
        let _g = lock_ledger();
        let (mut l, mut rep) = self.open_ledger_counted();
        rep.add(self.clear_inner(&mut l, &|_| true));
        // What a crash left half-written.
        let (mut files, mut dirs) = (vec![], vec![]);
        walk(&self.root, &mut files, &mut dirs);
        for f in files {
            if let Some((purpose, item, _)) = self.locate(&f) {
                if f.extension().is_some_and(|e| e == "part") && !Flight::busy(&self.root, &item, purpose) {
                    let _ = std::fs::remove_file(&f);
                }
            }
        }
        self.adopt_foreign(&mut l, &self.root);
        self.prune_all(&dirs);
        let _ = self.save(&l);
        rep.add(self.sweep_legacy());
        self.forget_recent();
        rep
    }

    /// After copies were deleted: the Recent shortcuts that point into the copy folders go too (§8 row 4).
    fn forget_recent(&self) {
        if let Some(d) = &self.recent {
            let roots: Vec<PathBuf> = std::iter::once(self.root.clone()).chain(self.legacy.iter().cloned()).collect();
            crate::recentlinks::clean(d, &roots);
        }
    }

    /// `gleanash-open` and `gleanash-copy` of earlier versions (§9): files
    /// that open exclusively are deleted (read-only or not), the rest stay.
    fn sweep_legacy(&self) -> Report {
        let mut rep = Report::default();
        for root in &self.legacy {
            let (mut files, mut dirs) = (vec![], vec![]);
            walk(root, &mut files, &mut dirs);
            for f in files {
                if (self.in_use)(&f) {
                    rep.deferred += 1;
                    continue;
                }
                let _ = set_readonly(&f, false);
                if std::fs::remove_file(&f).is_ok() {
                    rep.deleted += 1;
                } else {
                    rep.deferred += 1;
                }
            }
            for d in dirs {
                let _ = std::fs::remove_dir(d);
            }
            let _ = std::fs::remove_dir(root);
        }
        rep
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    struct Fx {
        base: PathBuf,
        app: PathBuf,
        temp: PathBuf,
        now: Arc<AtomicU64>,
        open: Arc<Mutex<HashSet<PathBuf>>>,
        pc: PlainCopies,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            // Tests may leave read-only files.
            let (mut files, mut dirs) = (vec![], vec![]);
            walk(&self.base, &mut files, &mut dirs);
            for f in files {
                let _ = set_readonly(&f, false);
            }
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn fx(name: &str) -> Fx {
        let base = std::env::temp_dir().join("gleanash-plaincopies-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        let (app, temp) = (base.join("app"), base.join("temp"));
        std::fs::create_dir_all(&temp).unwrap();
        let now = Arc::new(AtomicU64::new(1_000));
        let open: Arc<Mutex<HashSet<PathBuf>>> = Default::default();
        let pc = instance(&app, &temp, &now, &open);
        Fx { base, app, temp, now, open, pc }
    }

    fn instance(app: &Path, temp: &Path, now: &Arc<AtomicU64>, open: &Arc<Mutex<HashSet<PathBuf>>>) -> PlainCopies {
        let (n, o) = (now.clone(), open.clone());
        PlainCopies::new(app, temp).with_clock(move || n.load(Ordering::SeqCst)).with_in_use(move |p| o.lock().unwrap().contains(p))
    }

    fn src<'a>(id: &'a str, name: &'a str) -> Source<'a> {
        Source { id, lib: "lib1", file_name: name, ext: name.rsplit_once('.').map(|x| x.1).unwrap_or(""), vault: None, link: false }
    }

    fn put(bytes: &'static [u8]) -> impl Fn(&Path) -> Res<()> {
        move |p| std::fs::write(p, bytes).map_err(|e| e.to_string())
    }

    #[test]
    fn root_is_per_instance_and_ledger_in_app_dir() {
        let f = fx("root");
        let p = f.pc.create_with(&src("abcd1234", "pic.jpg"), Purpose::Copy, &put(b"x")).unwrap();
        assert!(p.starts_with(f.temp.join(ROOT_NAME)), "{p:?}");
        let rel = p.strip_prefix(f.pc.root()).unwrap().to_string_lossy().replace('\\', "/");
        assert_eq!(rel, "copy/abcd1234/pic.jpg");
        assert!(f.app.join(LEDGER_NAME).exists());
        // The key is part of the root: a second instance has its own.
        let other = PlainCopies::new(&f.base.join("app2"), &f.temp);
        assert_ne!(other.root(), f.pc.root());
        assert_eq!(other.root().parent(), f.pc.root().parent());
    }

    #[test]
    fn ledger_records_what_was_written() {
        let f = fx("ledger");
        let mut s = src("abcd1234", "pic.jpg");
        s.vault = Some("vault9");
        f.now.store(5_000, Ordering::SeqCst);
        let p = f.pc.create_with(&s, Purpose::Drag, &put(b"hello")).unwrap();
        let l: Ledger = serde_json::from_slice(&std::fs::read(f.app.join(LEDGER_NAME)).unwrap()).unwrap();
        assert_eq!(l.entries.len(), 1);
        let e = &l.entries[0];
        assert_eq!((e.item.as_str(), e.lib.as_str(), e.purpose, e.created, e.used, e.size), ("abcd1234", "lib1", Purpose::Drag, 5_000, 5_000, 5));
        assert_eq!(e.vault.as_deref(), Some("vault9"));
        assert_eq!(e.hash, blake3::hash(b"hello").to_hex().to_string());
        assert_eq!(e.mtime, mtime_ns(&std::fs::metadata(&p).unwrap()));
        assert!(!e.writing && !e.foreign && !e.pending);
        // The list says the same, with the path for internal use.
        let v = f.pc.list();
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].path.clone(), v[0].purpose, v[0].vault.clone()), (p, Purpose::Drag, Some("vault9".to_string())));
    }

    #[test]
    fn a_copy_is_used_again_only_while_unchanged() {
        let f = fx("reuse");
        let writes = Arc::new(AtomicU64::new(0));
        let w = {
            let writes = writes.clone();
            move |p: &Path| {
                writes.fetch_add(1, Ordering::SeqCst);
                std::fs::write(p, b"original").map_err(|e| e.to_string())
            }
        };
        let s = src("abcd1234", "pic.jpg");
        let a = f.pc.create_with(&s, Purpose::Copy, &w).unwrap();
        f.now.store(9_000, Ordering::SeqCst);
        let b = f.pc.create_with(&s, Purpose::Copy, &w).unwrap();
        assert_eq!(a, b);
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        assert_eq!(f.pc.list()[0].used, 9_000, "use time follows the clock");
        assert_eq!(f.pc.list()[0].created, 1_000);
        // Another purpose is another copy.
        let d = f.pc.create_with(&s, Purpose::Drag, &w).unwrap();
        assert_ne!(a, d);
        assert_eq!(writes.load(Ordering::SeqCst), 2);
        // An app changes the file (same size, so only the time tells).
        std::fs::write(&a, b"ORIGINAL").unwrap();
        let c = f.pc.create_with(&s, Purpose::Copy, &w).unwrap();
        assert_ne!(a, c, "decrypted again beside the edited file");
        assert_eq!(std::fs::read(&a).unwrap(), b"ORIGINAL", "the edit is untouched");
        assert_eq!(std::fs::read(&c).unwrap(), b"original");
        let edited: Vec<_> = f.pc.list().into_iter().filter(|c| c.foreign).collect();
        assert_eq!(edited.len(), 1);
        assert_eq!(edited[0].path, a);
    }

    #[test]
    fn a_new_modified_time_with_the_same_content_is_still_reused() {
        let f = fx("touch");
        let s = src("abcd1234", "pic.jpg");
        let a = f.pc.create_with(&s, Purpose::Copy, &put(b"same")).unwrap();
        let t = std::fs::File::options().write(true).open(&a).unwrap();
        t.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(3600)).unwrap();
        drop(t);
        let b = f.pc.create_with(&s, Purpose::Copy, &|_| Err("must not write".into())).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn open_copies_have_a_random_name_and_are_read_only() {
        let f = fx("open");
        let s = src("abcd1234", "여권 사본.JPG");
        let p = f.pc.create_with(&s, Purpose::Open, &put(b"x")).unwrap();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        assert!(!name.contains("여권") && !name.contains("abcd1234"), "{name}");
        assert!(name.ends_with(".jpg"), "extension kept, lower case: {name}");
        assert_eq!(name.len(), 16 + 4, "{name}");
        assert!(std::fs::metadata(&p).unwrap().permissions().readonly());
        // Another item gets another random name.
        let q = f.pc.create_with(&src("wxyz5678", "여권 사본.JPG"), Purpose::Open, &put(b"x")).unwrap();
        assert_ne!(p.file_name(), q.file_name());
        // No extension: just the random part; odd extensions are cleaned.
        assert_eq!(random_name("").len(), 16);
        assert_eq!(random_name("j p/g").len(), 16 + 1 + 3);
        // The copy and drag copies keep the name and are writable.
        for pur in [Purpose::Copy, Purpose::Drag] {
            let c = f.pc.create_with(&s, pur, &put(b"x")).unwrap();
            assert_eq!(c.file_name().unwrap().to_string_lossy(), "여권 사본.JPG");
            assert!(!std::fs::metadata(&c).unwrap().permissions().readonly());
        }
        // The open copy is found again by item, not by name.
        let again = f.pc.create_with(&s, Purpose::Open, &|_| Err("must not write".into())).unwrap();
        assert_eq!(again, p);
    }

    #[test]
    fn unsafe_names_and_ids_are_refused_or_cleaned() {
        let f = fx("names");
        assert!(f.pc.create_with(&src("../x", "a.jpg"), Purpose::Copy, &put(b"x")).is_err());
        assert!(f.pc.create_with(&src("", "a.jpg"), Purpose::Copy, &put(b"x")).is_err());
        let p = f.pc.create_with(&src("abcd1234", r"..\..\evil.exe"), Purpose::Copy, &put(b"x")).unwrap();
        assert!(p.starts_with(f.pc.root()), "{p:?}");
        assert_eq!(p.parent().unwrap(), f.pc.root().join("copy").join("abcd1234"));
        assert!(f.pc.list().len() == 1);
        // A shell extension is not kept as the copy's own.
        for purpose in [Purpose::Copy, Purpose::Drag] {
            let p = f.pc.create_with(&src("wxyz5678", "page.library-ms"), purpose, &put(b"x")).unwrap();
            assert_eq!(p.file_name().unwrap(), "page.library-ms.txt");
        }
    }

    /// A copy's path has the system's separators only, made and found again: the shell's parser refuses a `/`
    /// in a Windows path (`SHParseDisplayName`), and with one no drag out ever started.
    #[test]
    fn copy_paths_have_only_the_system_separator() {
        let f = fx("separators");
        for purpose in [Purpose::Open, Purpose::Copy, Purpose::Drag] {
            let made = f.pc.create_with(&src("abcd1234", "a.jpg"), purpose, &put(b"x")).unwrap();
            let again = f.pc.create_with(&src("abcd1234", "a.jpg"), purpose, &|_| Err("must not write".into())).unwrap();
            assert_eq!(made, again);
            for p in [&made, &again] {
                let s = p.to_string_lossy();
                if std::path::MAIN_SEPARATOR == '\\' {
                    assert!(!s.contains('/'), "{s}");
                }
                assert!(p.starts_with(f.pc.root().join(purpose.dir_name()).join("abcd1234")), "{s}");
            }
        }
    }

    #[test]
    fn a_failed_write_leaves_nothing() {
        let f = fx("fail");
        let r = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &|p| {
            std::fs::write(p.with_extension("part"), b"half").unwrap();
            Err("offline".into())
        });
        assert_eq!(r.unwrap_err(), "offline");
        assert!(f.pc.list().is_empty());
        assert!(!f.pc.root().join("open").exists(), "the empty folders are gone");
    }

    #[test]
    fn clearing_removes_read_only_copies_their_folders_and_their_lines() {
        let f = fx("clear");
        let a = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aa")).unwrap();
        let b = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Copy, &put(b"aa")).unwrap();
        let c = f.pc.create_with(&src("wxyz5678", "b.png"), Purpose::Drag, &put(b"bb")).unwrap();
        assert!(std::fs::metadata(&a).unwrap().permissions().readonly());
        let r = f.pc.clear_item("abcd1234");
        assert_eq!(r, Report { deleted: 2, deferred: 0, foreign: 0 });
        assert!(!a.exists() && !b.exists() && c.exists());
        assert!(!f.pc.root().join("open").exists() && !f.pc.root().join("copy").exists(), "empty folders go");
        assert_eq!(f.pc.list().len(), 1);
        let json = std::fs::read_to_string(f.app.join(LEDGER_NAME)).unwrap();
        assert!(!json.contains("abcd1234") && json.contains("wxyz5678"), "a line goes with its copy: {json}");
        assert_eq!(f.pc.clear_all().deleted, 1);
        assert!(f.pc.list().is_empty());
    }

    #[test]
    fn clearing_picks_by_library_purpose_and_locked_folder() {
        let f = fx("scopes");
        let mk = |id: &str, lib: &'static str, pur: Purpose, vault: Option<&'static str>| {
            let mut s = src(id, "a.jpg");
            s.lib = lib;
            s.vault = vault;
            f.pc.create_with(&s, pur, &put(b"x")).unwrap()
        };
        let p1 = mk("aaaa1111", "L1", Purpose::Copy, None);
        let p2 = mk("bbbb2222", "L2", Purpose::Copy, Some("V1"));
        let p3 = mk("cccc3333", "L2", Purpose::Drag, Some("V2"));
        let p4 = mk("dddd4444", "L2", Purpose::Open, None);
        assert_eq!(f.pc.clear_vault("V1").deleted, 1);
        assert!(!p2.exists() && p3.exists());
        assert_eq!(f.pc.clear_vaults().deleted, 1);
        assert!(!p3.exists());
        assert_eq!(f.pc.clear_purpose(Purpose::Open).deleted, 1);
        assert!(!p4.exists() && p1.exists());
        assert_eq!(f.pc.clear_library("L1").deleted, 1);
        assert!(f.pc.list().is_empty());
    }

    #[test]
    fn a_file_another_app_saved_in_the_folder_is_kept_and_shown() {
        let f = fx("foreign");
        let a = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aa")).unwrap();
        // The default app's "save as" proposed the temp folder.
        let saved = a.parent().unwrap().join("edited.jpg");
        std::fs::write(&saved, b"my work").unwrap();
        let r = f.pc.clear_all();
        assert_eq!(r.deleted, 1);
        assert!(!a.exists());
        assert_eq!(std::fs::read(&saved).unwrap(), b"my work");
        let v = f.pc.list();
        assert_eq!(v.len(), 1);
        assert!(v[0].foreign && v[0].path == saved && v[0].item == "abcd1234" && v[0].lib == "lib1" && v[0].purpose == Purpose::Open);
        // Clearing again never deletes it.
        let r = f.pc.clear_all();
        assert_eq!((r.deleted, r.foreign), (0, 1));
        assert!(saved.exists());
        // Discarding is the person's decision.
        f.pc.discard_foreign(&saved).unwrap();
        assert!(!saved.exists() && f.pc.list().is_empty());
        assert!(!f.pc.root().join("open").exists());
        assert!(f.pc.discard_foreign(&saved).is_err());
    }

    #[test]
    fn a_changed_copy_is_kept_not_deleted() {
        let f = fx("edited");
        let a = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aaaa")).unwrap();
        // The person lifted the read-only attribute and saved over it.
        set_readonly(&a, false).unwrap();
        std::fs::write(&a, b"changed!").unwrap();
        let r = f.pc.clear_item("abcd1234");
        assert_eq!((r.deleted, r.foreign), (0, 1));
        assert_eq!(std::fs::read(&a).unwrap(), b"changed!");
        assert!(f.pc.list()[0].foreign);
        // Discarding an edited file that another app has open is refused.
        f.open.lock().unwrap().insert(a.clone());
        assert!(f.pc.discard_foreign(&a).is_err());
        assert!(a.exists());
    }

    #[test]
    fn a_clear_while_the_copy_is_written_deletes_it_before_anyone_gets_it() {
        // A folder locked again (or "remove all copies") while a large original is decrypted.
        let f = fx("clearwrite");
        let seen: Mutex<Option<PathBuf>> = Mutex::new(None);
        let r = f.pc.create_with(&src("abcd1234", "a.mp4"), Purpose::Copy, &|p| {
            std::fs::write(p, b"video").map_err(|e| e.to_string())?;
            *seen.lock().unwrap() = Some(p.to_path_buf());
            assert_eq!(f.pc.clear_all(), Report::default(), "the writer deletes it, not the clear");
            Ok(())
        });
        assert!(r.is_err(), "no path for a cleared copy");
        let p = seen.lock().unwrap().clone().unwrap();
        assert!(!p.exists() && !p.parent().unwrap().exists());
        assert!(f.pc.list().is_empty() && !f.pc.has_pending());
        // Asked for again later: a new copy as usual.
        let again = f.pc.create_with(&src("abcd1234", "a.mp4"), Purpose::Copy, &put(b"video")).unwrap();
        assert!(again.exists());
        f.pc.clear_all();
        // A file that cannot be deleted at that moment stays as a removal to retry, and goes later.
        let r = f.pc.create_with(&src("wxyz5678", "b.jpg"), Purpose::Copy, &|p| {
            std::fs::write(p, b"pic").map_err(|e| e.to_string())?;
            *seen.lock().unwrap() = Some(p.to_path_buf());
            f.open.lock().unwrap().insert(p.to_path_buf());
            f.pc.clear_all();
            Ok(())
        });
        assert!(r.is_err());
        let p = seen.lock().unwrap().clone().unwrap();
        assert!(p.exists());
        let v = f.pc.list();
        assert!(v.len() == 1 && v[0].pending && !v[0].foreign && f.pc.timer_needed());
        f.open.lock().unwrap().clear();
        assert_eq!(f.pc.retry_pending().deleted, 1);
        assert!(!p.exists() && f.pc.list().is_empty());
    }

    #[test]
    fn a_file_another_app_has_open_is_put_off_and_retried() {
        let f = fx("busy");
        let a = f.pc.create_with(&src("abcd1234", "a.mp4"), Purpose::Open, &put(b"video")).unwrap();
        let b = f.pc.create_with(&src("wxyz5678", "b.jpg"), Purpose::Open, &put(b"pic")).unwrap();
        f.open.lock().unwrap().insert(a.clone());
        let r = f.pc.clear_all();
        assert_eq!(r, Report { deleted: 1, deferred: 1, foreign: 0 });
        assert!(a.exists() && !b.exists());
        assert!(std::fs::metadata(&a).unwrap().permissions().readonly(), "still read-only");
        let v = f.pc.list();
        assert!(v.len() == 1 && v[0].pending);
        assert!(f.pc.has_pending());
        // Still open: still waiting. Closed: gone.
        assert_eq!(f.pc.retry_pending(), Report { deleted: 0, deferred: 1, foreign: 0 });
        f.open.lock().unwrap().clear();
        assert_eq!(f.pc.retry_pending().deleted, 1);
        assert!(!a.exists() && !f.pc.has_pending());
        // A pending copy asked for again is reused and no longer pending.
        let c = f.pc.create_with(&src("abcd1234", "a.mp4"), Purpose::Open, &put(b"video")).unwrap();
        f.open.lock().unwrap().insert(c.clone());
        f.pc.clear_all();
        assert!(f.pc.has_pending());
        let c2 = f.pc.create_with(&src("abcd1234", "a.mp4"), Purpose::Open, &|_| Err("must not write".into())).unwrap();
        assert_eq!(c, c2);
        assert!(!f.pc.has_pending());
    }

    #[test]
    fn startup_removes_what_the_last_run_left() {
        let f = fx("startup");
        let a = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aa")).unwrap();
        let b = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Drag, &put(b"aa")).unwrap();
        // A crash left a half-written copy and its line.
        let rel = "copy/wxyz5678/b.png".to_string();
        let c = f.pc.root().join(&rel);
        std::fs::create_dir_all(c.parent().unwrap()).unwrap();
        std::fs::write(c.with_extension("part"), b"half").unwrap();
        {
            let _g = lock_ledger();
            let mut l = f.pc.open_ledger();
            l.entries.push(Entry { path: rel, item: "wxyz5678".into(), lib: "lib1".into(), purpose: Purpose::Copy, created: 1, used: 1, size: 0, mtime: 0, hash: String::new(), vault: None, foreign: false, pending: false, writing: true, external: false });
            f.pc.save(&l).unwrap();
        }
        // A new run: a fresh object over the same files.
        let again = instance(&f.app, &f.temp, &f.now, &f.open);
        let r = again.startup();
        assert_eq!(r.deleted, 3, "{r:?}");
        assert!(!a.exists() && !b.exists() && !c.exists() && !c.with_extension("part").exists());
        assert!(again.list().is_empty());
        assert!(!again.root().join("copy").exists() && !again.root().join("open").exists());
    }

    /// A fixture with a Recent folder of its own (never the real one) holding shortcuts to `targets`.
    #[cfg(windows)]
    fn recent_with(f: &Fx, targets: &[(&str, &Path)]) -> PathBuf {
        let dir = f.base.join("Recent");
        std::fs::create_dir_all(&dir).unwrap();
        for (n, t) in targets {
            crate::recentlinks::make_link(&dir.join(n), t);
        }
        dir
    }

    #[cfg(windows)]
    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        v.sort();
        v
    }

    #[cfg(windows)]
    #[test]
    fn deleting_a_copy_deletes_its_recent_shortcut_and_no_other() {
        let f = fx("recent-clear");
        let a = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aa")).unwrap();
        let b = f.pc.create_with(&src("wxyz5678", "b.png"), Purpose::Drag, &put(b"bb")).unwrap();
        let elsewhere = f.base.join("report.txt");
        std::fs::write(&elsewhere, b"x").unwrap();
        let recent = recent_with(&f, &[("a.lnk", &a), ("b.lnk", &b), ("report.lnk", &elsewhere)]);
        let pc = instance(&f.app, &f.temp, &f.now, &f.open).with_recent(Some(recent.clone()));
        // Nothing deleted: nothing cleaned.
        assert_eq!(pc.clear_item("nobody").deleted, 0);
        assert_eq!(names(&recent), ["a.lnk", "b.lnk", "report.lnk"]);
        assert_eq!(pc.clear_item("abcd1234").deleted, 1);
        // Every shortcut into the copy folder goes (also the one of a copy still there), never another.
        assert_eq!(names(&recent), ["report.lnk"]);
        assert_eq!(pc.clear_all().deleted, 1);
        assert_eq!(names(&recent), ["report.lnk"]);
        assert!(elsewhere.exists());
    }

    #[cfg(windows)]
    #[test]
    fn startup_deletes_shortcuts_to_the_copies_and_to_the_old_folders() {
        let f = fx("recent-startup");
        let a = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aa")).unwrap();
        let old = f.temp.join("gleanash-open").join("id1").join("old name.png");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"o").unwrap();
        // The shortcut of a copy that an earlier run already deleted.
        let gone = f.pc.root().join("open").join("gone").join("g.jpg");
        let other = f.temp.join(ROOT_NAME).join("another-instance").join("x.jpg");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, b"x").unwrap();
        let recent = recent_with(&f, &[("a.lnk", &a), ("old.lnk", &old), ("gone.lnk", &gone), ("other.lnk", &other)]);
        let again = instance(&f.app, &f.temp, &f.now, &f.open).with_legacy(vec![f.temp.join("gleanash-open")]).with_recent(Some(recent.clone()));
        again.startup();
        assert_eq!(names(&recent), ["other.lnk"], "another instance's copies keep theirs");
        assert!(other.exists());
    }

    #[test]
    fn without_a_recent_folder_nothing_outside_is_touched() {
        // `new` has none: the tests above this one never read the real Recent folder.
        let f = fx("recent-none");
        assert!(f.pc.recent.is_none());
        f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aa")).unwrap();
        assert_eq!(f.pc.clear_all().deleted, 1);
        f.pc.startup();
    }

    #[test]
    fn startup_keeps_what_is_open_and_what_an_app_saved() {
        let f = fx("startup-keep");
        let a = f.pc.create_with(&src("abcd1234", "a.mp4"), Purpose::Open, &put(b"v")).unwrap();
        let saved = a.parent().unwrap().join("mine.jpg");
        std::fs::write(&saved, b"mine").unwrap();
        f.open.lock().unwrap().insert(a.clone());
        let again = instance(&f.app, &f.temp, &f.now, &f.open);
        let r = again.startup();
        assert_eq!((r.deleted, r.deferred), (0, 1));
        assert!(a.exists() && saved.exists());
        let v = again.list();
        assert_eq!(v.len(), 2);
        assert!(v.iter().any(|c| c.path == a && c.pending && !c.foreign));
        assert!(v.iter().any(|c| c.path == saved && c.foreign));
        // Next start the app is closed.
        f.open.lock().unwrap().clear();
        let r = instance(&f.app, &f.temp, &f.now, &f.open).startup();
        assert_eq!(r.deleted, 1);
        assert!(!a.exists() && saved.exists());
    }

    #[test]
    fn a_damaged_ledger_makes_startup_sweep_the_root_alone() {
        let f = fx("damaged");
        let o = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aa")).unwrap();
        let c = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Copy, &put(b"aa")).unwrap();
        let d = f.pc.create_with(&src("wxyz5678", "b.jpg"), Purpose::Drag, &put(b"bb")).unwrap();
        let kept = f.pc.create_with(&src("kkkk9999", "k.mp4"), Purpose::Copy, &put(b"kk")).unwrap();
        // An app's save in an open folder (an open copy is read-only: a writable file there is an app's).
        let saved = o.parent().unwrap().join("saved.jpg");
        std::fs::write(&saved, b"mine").unwrap();
        // A half-written copy.
        std::fs::write(d.with_extension("part"), b"half").unwrap();
        f.open.lock().unwrap().insert(kept.clone());
        // A file outside the root is not part of it.
        let outside = f.temp.join("outside.txt");
        std::fs::write(&outside, b"x").unwrap();
        std::fs::write(f.app.join(LEDGER_NAME), b"{ this is not json").unwrap();
        let again = instance(&f.app, &f.temp, &f.now, &f.open);
        let r = again.startup();
        assert!(!o.exists() && !c.exists() && !d.exists() && !d.with_extension("part").exists());
        assert!(saved.exists() && kept.exists() && outside.exists());
        assert_eq!(r.deleted, 3, "{r:?}");
        let v = again.list();
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v.iter().any(|x| x.path == saved && x.foreign));
        assert!(v.iter().any(|x| x.path == kept && x.pending && !x.foreign));
        // The ledger is readable again.
        let l: Ledger = serde_json::from_slice(&std::fs::read(f.app.join(LEDGER_NAME)).unwrap()).unwrap();
        assert_eq!(l.entries.len(), 2);
    }

    #[test]
    fn a_missing_ledger_with_copies_on_disk_is_swept_too() {
        let f = fx("noledger");
        let c = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Copy, &put(b"aa")).unwrap();
        std::fs::remove_file(f.app.join(LEDGER_NAME)).unwrap();
        let again = instance(&f.app, &f.temp, &f.now, &f.open);
        again.startup();
        assert!(!c.exists());
        // But no ledger and no copies is just the first run.
        let fresh = fx("firstrun");
        assert_eq!(fresh.pc.startup(), Report::default());
    }

    #[test]
    fn another_instances_root_is_never_touched() {
        let f = fx("instances");
        let (now, open): (Arc<AtomicU64>, Arc<Mutex<HashSet<PathBuf>>>) = Default::default();
        let other = instance(&f.base.join("app-beta"), &f.temp, &now, &open);
        let mine = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Copy, &put(b"aa")).unwrap();
        let theirs = other.create_with(&src("abcd1234", "a.jpg"), Purpose::Copy, &put(b"aa")).unwrap();
        let theirs_open = other.create_with(&src("abcd1234", "a.jpg"), Purpose::Open, &put(b"aa")).unwrap();
        assert_ne!(mine, theirs);
        f.pc.clear_all();
        assert!(!mine.exists() && theirs.exists() && theirs_open.exists());
        // A lost ledger sweeps this instance's root only.
        let again = f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Copy, &put(b"aa")).unwrap();
        std::fs::write(f.app.join(LEDGER_NAME), b"garbage").unwrap();
        f.pc.startup();
        assert!(!again.exists() && theirs.exists() && theirs_open.exists());
        // And a start of this instance does not read the other's ledger.
        assert_eq!(other.list().len(), 2);
        let r = f.pc.startup();
        assert_eq!(r, Report::default());
        assert!(theirs.exists());
    }

    #[test]
    fn the_folders_of_earlier_versions_are_swept_unless_open() {
        let f = fx("legacy");
        let (open_dir, copy_dir) = (f.temp.join("gleanash-open"), f.temp.join("gleanash-copy"));
        let (a, b, c) = (open_dir.join("id1").join("a.jpg"), copy_dir.join("id2").join("b.jpg"), copy_dir.join("id3").join("c.mp4"));
        for p in [&a, &b, &c] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        set_readonly(&a, true).unwrap();
        f.open.lock().unwrap().insert(c.clone());
        let r = f.pc.startup();
        assert_eq!((r.deleted, r.deferred), (2, 1));
        assert!(!a.exists() && !b.exists() && c.exists());
        assert!(!open_dir.exists(), "an emptied folder goes");
        assert!(copy_dir.join("id3").exists() && !copy_dir.join("id2").exists());
        // The next start, the player is closed.
        f.open.lock().unwrap().clear();
        f.pc.startup();
        assert!(!copy_dir.exists());
    }

    #[test]
    fn a_line_that_leaves_the_root_is_never_followed() {
        let f = fx("escape");
        let outside = f.temp.join("precious.txt");
        std::fs::write(&outside, b"mine").unwrap();
        let mk = |rel: &str| Entry { path: rel.into(), item: "abcd1234".into(), lib: "lib1".into(), purpose: Purpose::Copy, created: 1, used: 1, size: 4, mtime: 0, hash: String::new(), vault: None, foreign: false, pending: false, writing: false, external: false };
        let l = Ledger { version: 1, entries: vec![mk("../../precious.txt"), mk(&outside.to_string_lossy()), mk("copy/../../precious.txt")] };
        std::fs::write(f.app.join(LEDGER_NAME), serde_json::to_vec(&l).unwrap()).unwrap();
        std::fs::create_dir_all(f.pc.root()).unwrap();
        std::fs::write(f.pc.root().join("stray.txt"), b"x").unwrap();
        f.pc.clear_all();
        f.pc.startup();
        assert!(outside.exists());
        assert!(f.pc.list().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn the_real_probe_sees_a_file_held_open() {
        let f = fx("probe");
        let p = f.base.join("held.bin");
        std::fs::write(&p, b"x").unwrap();
        assert!(!default_in_use(&p));
        {
            let _held = std::fs::File::open(&p).unwrap();
            assert!(default_in_use(&p), "a player holding the file");
        }
        assert!(!default_in_use(&p));
        set_readonly(&p, true).unwrap();
        assert!(!default_in_use(&p), "read-only alone is not 'open'");
        assert!(!default_in_use(&f.base.join("missing.bin")));
    }

    /// macOS: the probe has nothing to look with, so it never says "open".
    #[cfg(target_os = "macos")]
    #[test]
    fn on_the_mac_the_real_probe_never_says_open() {
        let f = fx("probe-mac");
        let p = f.base.join("held.bin");
        std::fs::write(&p, b"x").unwrap();
        let _held = std::fs::File::open(&p).unwrap();
        assert!(!default_in_use(&p), "unknown is not open");
        assert!(!default_in_use(&f.base.join("missing.bin")));
    }

    /// The rule that replaces "put off while another app has it open": a copy a player holds open goes when it was
    /// not used for the idle time, never earlier and never later (here with the real probe, the clock set by the test).
    #[cfg(target_os = "macos")]
    #[test]
    fn on_the_mac_an_open_copy_a_player_holds_goes_by_the_idle_rule_alone() {
        let f = fx("idle-mac");
        let now = f.now.clone();
        let pc = PlainCopies::new(&f.app, &f.temp).with_clock(move || now.load(Ordering::SeqCst));
        const IDLE: u64 = 15 * 60_000;
        let p = pc.create_with(&src("abcd1234", "film.mp4"), Purpose::Open, &put(b"video")).unwrap();
        let held = std::fs::File::open(&p).unwrap();
        f.now.store(1_000 + IDLE - 1, Ordering::SeqCst);
        assert_eq!(pc.tick(IDLE).deleted, 0);
        assert!(p.exists());
        assert!(!pc.is_open(&p));
        f.now.store(1_000 + IDLE, Ordering::SeqCst);
        assert_eq!(pc.tick(IDLE).deleted, 1);
        assert!(!p.exists());
        // The player that had it open still reads it (an unlinked file lives until it is closed).
        let mut got = String::new();
        std::io::Read::read_to_string(&mut &held, &mut got).unwrap();
        assert_eq!(got, "video");
        assert!(pc.list().is_empty());
    }

    /// Using a copy again (open it again) starts the idle time again.
    #[cfg(target_os = "macos")]
    #[test]
    fn on_the_mac_opening_again_starts_the_idle_time_again() {
        let f = fx("idle-again-mac");
        let now = f.now.clone();
        let pc = PlainCopies::new(&f.app, &f.temp).with_clock(move || now.load(Ordering::SeqCst));
        const IDLE: u64 = 15 * 60_000;
        let s = src("abcd1234", "pic.jpg");
        let a = pc.create_with(&s, Purpose::Open, &put(b"x")).unwrap();
        f.now.store(1_000 + IDLE - 1_000, Ordering::SeqCst);
        let b = pc.create_with(&s, Purpose::Open, &put(b"x")).unwrap();
        assert_eq!(a, b);
        f.now.store(1_000 + IDLE + 1_000, Ordering::SeqCst);
        assert_eq!(pc.tick(IDLE).deleted, 0, "used 2 s ago");
        f.now.store(1_000 + 2 * IDLE - 1_000, Ordering::SeqCst);
        assert_eq!(pc.tick(IDLE).deleted, 1);
    }

    /// The copies live below `NSTemporaryDirectory()` (a sandboxed app's container `tmp/`), in the same
    /// `gleanash-plain/<key>/<purpose>/<item>/<name>` shape as on Windows; there is nothing of Windows's to clean there.
    #[cfg(target_os = "macos")]
    #[test]
    fn on_the_mac_the_copies_are_below_the_temporary_directory_and_have_no_recent_folder() {
        let tmp = crate::macclip::temp_dir();
        assert_eq!(temp_base(), tmp);
        assert!(tmp.is_absolute() && tmp.is_dir(), "{tmp:?}");
        let app = tmp.join(format!("gl350-app-{}-{}", std::process::id(), gleanash_store::new_id()));
        let pc = PlainCopies::for_app(&app);
        assert_eq!(pc.root().parent().unwrap(), tmp.join(ROOT_NAME));
        assert!(pc.recent.is_none(), "macOS keeps no Recent shortcuts for a file the app made");
        assert!(pc.legacy.is_empty(), "no earlier version wrote gleanash-open / gleanash-copy on a Mac");
        let p = pc.create_with(&src("abcd1234", "pic.jpg"), Purpose::Copy, &put(b"x")).unwrap();
        let rel = p.strip_prefix(&tmp).unwrap().to_string_lossy().replace('\\', "/");
        assert!(rel.starts_with("gleanash-plain/") && rel.ends_with("/copy/abcd1234/pic.jpg"), "{rel}");
        assert_eq!(std::fs::read(&p).unwrap(), b"x");
        // Out of Spotlight (the `.noindex` root, below `gleanash-plain/<key>/…` as the own-files check expects) and out of Time Machine.
        assert!(pc.root().file_name().unwrap().to_string_lossy().ends_with(".noindex"), "{:?}", pc.root());
        assert!(rel.split('/').nth(1).unwrap().ends_with(".noindex") && rel.split('/').nth(2) == Some("copy"), "{rel}");
        use std::os::unix::ffi::OsStrExt;
        let root_c = std::ffi::CString::new(pc.root().as_os_str().as_bytes()).unwrap();
        let mut buf = [0u8; 64];
        // SAFETY: NUL-terminated path and name, a buffer of the given length.
        let n = unsafe { libc::getxattr(root_c.as_ptr(), c"com.apple.metadata:com_apple_backup_excludeItem".as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0) };
        assert!(n > 0, "the root is excluded from backups");
        // And the system's own tool agrees (the copy below the root is covered by the folder's mark).
        if let Ok(o) = std::process::Command::new("/usr/bin/tmutil").arg("isexcluded").arg(&p).output() {
            let text = String::from_utf8_lossy(&o.stdout).to_string();
            assert!(text.contains("[Excluded]"), "tmutil: {text}");
        }
        pc.clear_all();
        let _ = std::fs::remove_dir_all(pc.root());
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn two_requests_for_one_copy_write_it_once() {
        let f = Arc::new(fx("race"));
        let writes = Arc::new(AtomicU64::new(0));
        let paths: Vec<PathBuf> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..4)
                .map(|_| {
                    let (f, writes) = (f.clone(), writes.clone());
                    sc.spawn(move || {
                        f.pc.create_with(&src("abcd1234", "a.jpg"), Purpose::Drag, &|p| {
                            writes.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(60));
                            std::fs::write(p, b"data").map_err(|e| e.to_string())
                        })
                        .unwrap()
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        assert!(paths.iter().all(|p| *p == paths[0]));
        assert_eq!(f.pc.list().len(), 1);
    }
}
