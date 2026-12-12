//! macOS: security-scoped bookmarks for the folders that are opened again after a restart:
//! the scrapbook folder (`config.json` `last_library`) and the backup folder
//! (`backup/<hash>.json` `dest`). A sandboxed app may open only what the person chose, and that right ends with
//! the process; a bookmark made while the right is open gives it back at the next start.
//!
//! The bookmarks live in `bookmarks.json` of the app data folder, `{path: base64}`. `config.json` and
//! `backup/<hash>.json` keep their format (the path stays in them, the bookmark is looked up by it).
//!
//! The rules (what a resolved bookmark means) are in [`Store`], over the small [`Api`] trait, so they are tested
//! without the system; [`Native`] is the `NSURL` implementation.
//!
//! What the system does, measured in the sandbox:
//! - A new bookmark is made only while access is open (a dialog's grant, or `start` on a resolved URL);
//!   after `stop` it fails with `NSCocoaErrorDomain 256`.
//! - A renamed or moved folder resolves to its new path with `stale = true`. A renamed **volume** resolves to
//!   the new `/Volumes/<name>/...` with `stale = false`, so the path is compared with the saved one too.
//! - With the disk gone, resolving fails (`NSCocoaErrorDomain 4`): "the folder cannot be found".

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What the system offers. `Url` carries the security scope: `stop` goes to the URL that was started.
pub trait Api {
    type Url;
    /// A URL for `path` (no scope of its own; a dialog's or an earlier `start`'s right covers it).
    fn url(&self, path: &Path) -> Self::Url;
    fn path_of(&self, url: &Self::Url) -> PathBuf;
    /// A new bookmark (the access must be open). `Err`: the system's words (an exFAT disk answers `EPERM`).
    fn create(&self, url: &Self::Url) -> Result<Vec<u8>, String>;
    /// Resolve without mounting anything; `(url, stale)`. `Err`: the disk or the folder is gone, or the data is bad.
    fn resolve(&self, data: &[u8]) -> Result<(Self::Url, bool), String>;
    fn start(&self, url: &Self::Url) -> bool;
    fn stop(&self, url: &Self::Url);
    /// The folder exists (and can be seen now).
    fn is_dir(&self, path: &Path) -> bool;
    /// The path to compare (symlinks such as `/var` -> `/private/var` resolved; a path that is not there stays as it is).
    fn canon(&self, path: &Path) -> PathBuf;
}

/// Access to a resolved folder, open until it is dropped.
pub struct Access<A: Api> {
    api: Arc<A>,
    url: A::Url,
    started: bool,
}

impl<A: Api> Drop for Access<A> {
    fn drop(&mut self) {
        if self.started {
            self.api.stop(&self.url);
        }
    }
}

/// What `open` found.
#[derive(Debug, PartialEq, Eq)]
pub enum Reopened {
    /// No bookmark for this path (an old setting, a disk that cannot hold one): use the path as it is.
    NoBookmark,
    /// The folder is open. `path` is where it is now; `relocated`: not the saved path (the config follows it).
    Opened { path: PathBuf, relocated: bool },
    /// The bookmark does not resolve (disk not connected, folder gone): the "cannot be found" screen.
    NotFound,
}

pub struct Store<A: Api> {
    file: PathBuf,
    api: Arc<A>,
}

impl<A: Api> Store<A> {
    pub fn new(app: &Path, api: Arc<A>) -> Self {
        Store { file: app.join("bookmarks.json"), api }
    }

    fn load(&self) -> BTreeMap<String, String> {
        std::fs::read(&self.file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, m: &BTreeMap<String, String>) -> Result<(), String> {
        if let Some(d) = self.file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = self.file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(m).unwrap_or_default()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.file).map_err(|e| e.to_string())
    }

    pub fn has(&self, path: &Path) -> bool {
        self.load().contains_key(&key(path))
    }

    /// Make (or replace) the bookmark of `path`, right after the person chose it (the access is open).
    pub fn remember(&self, path: &Path) -> Result<(), String> {
        let b = self.api.create(&self.api.url(path))?;
        self.put(path, &b)
    }

    fn put(&self, path: &Path, data: &[u8]) -> Result<(), String> {
        use base64::Engine;
        let mut m = self.load();
        m.insert(key(path), base64::engine::general_purpose::STANDARD.encode(data));
        self.save(&m)
    }

    /// Resolve the bookmark saved for `saved`, start the access and hold it in the returned guard. A stale
    /// bookmark, or one that resolved to another path than `saved`, is made anew while the access is open.
    pub fn open(&self, saved: &Path) -> (Reopened, Option<Access<A>>) {
        use base64::Engine;
        let Some(b64) = self.load().get(&key(saved)).cloned() else { return (Reopened::NoBookmark, None) };
        let Ok(data) = base64::engine::general_purpose::STANDARD.decode(b64) else { return (Reopened::NotFound, None) };
        let Ok((url, stale)) = self.api.resolve(&data) else { return (Reopened::NotFound, None) };
        // A URL that cannot be started is not an error here: outside a sandbox there is nothing to start.
        let started = self.api.start(&url);
        let guard = Access { api: self.api.clone(), url, started };
        let path = self.api.path_of(&guard.url);
        if !self.api.is_dir(&path) {
            return (Reopened::NotFound, None);
        }
        let relocated = self.api.canon(&path) != self.api.canon(saved);
        if stale || relocated {
            // Only while the access is open; if it fails the old entry stays (still resolves next time).
            if let Ok(nb) = self.api.create(&guard.url) {
                let mut m = self.load();
                if relocated {
                    m.remove(&key(saved));
                }
                use base64::Engine;
                m.insert(key(&path), base64::engine::general_purpose::STANDARD.encode(nb));
                let _ = self.save(&m);
            }
        }
        (Reopened::Opened { path, relocated }, Some(guard))
    }

    /// Does the bookmark of `path` still resolve (no access is started, nothing is changed)? `None`: no bookmark.
    pub fn resolves(&self, path: &Path) -> Option<bool> {
        use base64::Engine;
        let b64 = self.load().get(&key(path)).cloned()?;
        let Ok(data) = base64::engine::general_purpose::STANDARD.decode(b64) else { return Some(false) };
        Some(self.api.resolve(&data).is_ok_and(|(u, _)| self.api.is_dir(&self.api.path_of(&u))))
    }

    /// Forget the bookmark of `path`.
    pub fn forget(&self, path: &Path) {
        let mut m = self.load();
        if m.remove(&key(path)).is_some() {
            let _ = self.save(&m);
        }
    }
}

fn key(p: &Path) -> String {
    p.to_string_lossy().trim_end_matches('/').to_string()
}

/// The volume and folder name for the "cannot be found" screen: `/Volumes/Photos/Work/Scrapbook` is
/// `("Photos", "Scrapbook")`; a folder on the startup disk has no volume to name (`""`).
pub fn describe(path: &Path) -> (String, String) {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut comps = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned());
    let vol = match (comps.nth(1).as_deref(), comps.next()) {
        (Some("Volumes"), Some(v)) => v,
        _ => String::new(),
    };
    (vol, name)
}

// ------------------------------------------------------------------ the system

/// `NSURL` bookmarks (`withSecurityScope`; resolved `withSecurityScope | withoutMounting`: a network volume
/// must not raise a connect window at start).
pub struct Native;

impl Api for Native {
    type Url = objc2::rc::Retained<objc2_foundation::NSURL>;

    fn url(&self, path: &Path) -> Self::Url {
        objc2_foundation::NSURL::fileURLWithPath_isDirectory(&objc2_foundation::NSString::from_str(&path.to_string_lossy()), true)
    }

    fn path_of(&self, url: &Self::Url) -> PathBuf {
        url.path().map(|p| PathBuf::from(p.to_string())).unwrap_or_default()
    }

    fn create(&self, url: &Self::Url) -> Result<Vec<u8>, String> {
        use objc2_foundation::NSURLBookmarkCreationOptions as O;
        url.bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(O::WithSecurityScope, None, None)
            .map(|d| d.to_vec())
            .map_err(|e| e.to_string())
    }

    fn resolve(&self, data: &[u8]) -> Result<(Self::Url, bool), String> {
        use objc2_foundation::{NSData, NSURLBookmarkResolutionOptions as O, NSURL};
        let mut stale = objc2::runtime::Bool::NO;
        // SAFETY: `stale` is a valid pointer for the call.
        let r = unsafe { NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(&NSData::with_bytes(data), O::WithSecurityScope | O::WithoutMounting, None, &mut stale) };
        r.map(|u| (u, stale.as_bool())).map_err(|e| e.to_string())
    }

    fn start(&self, url: &Self::Url) -> bool {
        // SAFETY: balanced by `stop` in `Access::drop`.
        unsafe { url.startAccessingSecurityScopedResource() }
    }

    fn stop(&self, url: &Self::Url) {
        // SAFETY: only after a `start` of the same URL.
        unsafe { url.stopAccessingSecurityScopedResource() }
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn canon(&self, path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
}

type Held = Access<Native>;

/// The scrapbook folder's access, open from the start's `reopen_library` until the library is closed.
static LIBRARY: Mutex<Option<(PathBuf, Held)>> = Mutex::new(None);

fn native(app: &Path) -> Store<Native> {
    Store::new(app, Arc::new(Native))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start: the scrapbook folder saved in `config.json`, opened through its bookmark. The access is held until
/// [`release_library`].
pub fn reopen_library(app: &Path, saved: &Path) -> Reopened {
    let (r, guard) = native(app).open(saved);
    if let (Reopened::Opened { path, .. }, Some(g)) = (&r, guard) {
        *lock(&LIBRARY) = Some((path.clone(), g));
    }
    r
}

/// The library is closed: the access ends.
pub fn release_library() {
    *lock(&LIBRARY) = None;
}

/// A library was opened in `dir` (picked, created or joined, or reopened at start): make sure a bookmark
/// brings it back. Nothing to do when this start's [`reopen_library`] holds it. `Err`: the disk cannot keep a
/// bookmark (exFAT can answer `EPERM`); the folder is asked for again at the next start.
pub fn remember_library(app: &Path, dir: &Path) -> Result<(), String> {
    {
        let mut held = lock(&LIBRARY);
        if held.as_ref().is_some_and(|(p, _)| Native.canon(p) == Native.canon(dir)) {
            return Ok(());
        }
        // Another folder than the one reopened at the start (the person chose one): that access is not needed.
        *held = None;
    }
    native(app).remember(dir)
}

/// The backup folder `dest` is chosen (or its schedule changed): bookmark it, and create it first (the first
/// backup makes it otherwise; a bookmark needs a folder). Without access to make a new bookmark (a change of the
/// schedule after a restart), the saved one is resolved instead and held in the guard. `Err`: neither works.
pub fn prepare_dest(app: &Path, dest: &Path) -> Result<Option<Held>, String> {
    let st = native(app);
    if !dest.exists() {
        let _ = std::fs::create_dir_all(dest);
    }
    match st.remember(dest) {
        Ok(()) => Ok(None),
        Err(e) => match st.open(dest) {
            (Reopened::Opened { .. }, g) => Ok(g),
            _ => Err(e),
        },
    }
}

/// A scheduled or manual backup: the folder's access, held in the guard while it is written.
pub enum Dest {
    /// Open. `moved`: the folder is now at this path (the setting follows it).
    Open { guard: Option<Held>, moved: Option<PathBuf> },
    /// The bookmark does not resolve: skip.
    Missing,
}

pub fn open_dest(app: &Path, dest: &Path) -> Dest {
    match native(app).open(dest) {
        (Reopened::NoBookmark, _) => Dest::Open { guard: None, moved: None },
        (Reopened::Opened { path, relocated }, g) => Dest::Open { guard: g, moved: relocated.then_some(path) },
        (Reopened::NotFound, _) => Dest::Missing,
    }
}

/// Is the bookmarked backup folder gone (the backup screen's "cannot be found")? A folder without a
/// bookmark is never reported (nothing is known about it).
pub fn dest_missing(app: &Path, dest: &Path) -> bool {
    native(app).resolves(dest) == Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A pretend system. Bookmark data is `id` bytes; `world` says where each id points now.
    #[derive(Default)]
    struct Fake {
        /// id -> (current path, stale), or absent: not resolvable.
        world: RefCell<HashMap<u8, (PathBuf, bool)>>,
        /// the access is open (a dialog's right, or a started URL).
        open: RefCell<i32>,
        next: RefCell<u8>,
        /// creating needs open access.
        refuse_create: RefCell<bool>,
        starts: RefCell<i32>,
        stops: RefCell<i32>,
        missing_dirs: RefCell<Vec<PathBuf>>,
    }

    impl Api for Fake {
        type Url = PathBuf;
        fn url(&self, p: &Path) -> PathBuf {
            p.to_path_buf()
        }
        fn path_of(&self, u: &PathBuf) -> PathBuf {
            u.clone()
        }
        fn create(&self, u: &PathBuf) -> Result<Vec<u8>, String> {
            if *self.refuse_create.borrow() {
                return Err("Operation not permitted".into());
            }
            let mut n = self.next.borrow_mut();
            *n += 1;
            self.world.borrow_mut().insert(*n, (u.clone(), false));
            Ok(vec![*n])
        }
        fn resolve(&self, d: &[u8]) -> Result<(PathBuf, bool), String> {
            self.world.borrow().get(&d[0]).cloned().ok_or_else(|| "NSCocoaErrorDomain 4".to_string())
        }
        fn start(&self, _: &PathBuf) -> bool {
            *self.starts.borrow_mut() += 1;
            *self.open.borrow_mut() += 1;
            true
        }
        fn stop(&self, _: &PathBuf) {
            *self.stops.borrow_mut() += 1;
            *self.open.borrow_mut() -= 1;
        }
        fn is_dir(&self, p: &Path) -> bool {
            !self.missing_dirs.borrow().iter().any(|m| m == p)
        }
        fn canon(&self, p: &Path) -> PathBuf {
            p.to_path_buf()
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gl345-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn store(name: &str) -> (Store<Fake>, Arc<Fake>, PathBuf) {
        let d = tmp(name);
        let api = Arc::new(Fake::default());
        (Store::new(&d, api.clone()), api, d)
    }

    #[test]
    fn the_file_is_a_map_of_path_to_base64() {
        let (s, _api, d) = store("file");
        assert!(!s.has(Path::new("/Volumes/A/Lib")));
        s.remember(Path::new("/Volumes/A/Lib")).unwrap();
        assert!(s.has(Path::new("/Volumes/A/Lib")));
        assert!(s.has(Path::new("/Volumes/A/Lib/")), "a trailing slash is the same folder");
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("bookmarks.json")).unwrap()).unwrap();
        assert_eq!(v["/Volumes/A/Lib"], "AQ==", "{v}");
        // A new store over the same file reads it back.
        let s2 = Store::new(&d, Arc::new(Fake::default()));
        assert!(s2.has(Path::new("/Volumes/A/Lib")));
        s.forget(Path::new("/Volumes/A/Lib"));
        assert!(!s.has(Path::new("/Volumes/A/Lib")));
    }

    #[test]
    fn a_bad_file_reads_as_empty() {
        let (s, _api, d) = store("bad");
        std::fs::write(d.join("bookmarks.json"), b"not json").unwrap();
        assert!(!s.has(Path::new("/x")));
        s.remember(Path::new("/x")).unwrap();
        assert!(s.has(Path::new("/x")));
    }

    #[test]
    fn no_bookmark_is_not_an_error() {
        let (s, _api, _d) = store("none");
        assert_eq!(s.open(Path::new("/Volumes/A/Lib")).0, Reopened::NoBookmark);
        assert_eq!(s.resolves(Path::new("/Volumes/A/Lib")), None);
    }

    #[test]
    fn the_same_path_opens_and_changes_nothing() {
        let (s, api, d) = store("same");
        let p = Path::new("/Volumes/A/Lib");
        s.remember(p).unwrap();
        let before = std::fs::read(d.join("bookmarks.json")).unwrap();
        let (r, g) = s.open(p);
        assert_eq!(r, Reopened::Opened { path: p.to_path_buf(), relocated: false });
        assert_eq!(*api.open.borrow(), 1, "the access is held");
        assert_eq!(std::fs::read(d.join("bookmarks.json")).unwrap(), before, "no new bookmark");
        drop(g);
        assert_eq!((*api.starts.borrow(), *api.stops.borrow(), *api.open.borrow()), (1, 1, 0), "dropping the guard stops it");
    }

    #[test]
    fn a_stale_bookmark_is_made_anew_while_the_access_is_open() {
        let (s, api, _d) = store("stale");
        let p = Path::new("/Volumes/A/Lib");
        s.remember(p).unwrap();
        api.world.borrow_mut().get_mut(&1).unwrap().1 = true; // stale, same path
        let (r, g) = s.open(p);
        assert_eq!(r, Reopened::Opened { path: p.to_path_buf(), relocated: false });
        assert!(g.is_some());
        assert_eq!(*api.next.borrow(), 2, "a second bookmark was created");
        // The new one is not stale, so the next start changes nothing.
        let (_, _g) = s.open(p);
        assert_eq!(*api.next.borrow(), 2);
    }

    #[test]
    fn a_folder_that_moved_is_opened_at_its_new_path() {
        let (s, api, _d) = store("moved");
        let old = Path::new("/Volumes/A/Lib");
        let new = PathBuf::from("/Volumes/A/Renamed");
        s.remember(old).unwrap();
        *api.world.borrow_mut().get_mut(&1).unwrap() = (new.clone(), true);
        let (r, _g) = s.open(old);
        assert_eq!(r, Reopened::Opened { path: new.clone(), relocated: true });
        assert!(s.has(&new), "stored under the new path");
        assert!(!s.has(old), "and not under the old one");
    }

    #[test]
    fn a_renamed_volume_is_not_stale_but_the_path_differs() {
        // Row 4 of the sandbox result: `stale = false`, so only the path comparison catches it.
        let (s, api, _d) = store("volume");
        let old = Path::new("/Volumes/Photos/Lib");
        let new = PathBuf::from("/Volumes/Photos 2/Lib");
        s.remember(old).unwrap();
        *api.world.borrow_mut().get_mut(&1).unwrap() = (new.clone(), false);
        let (r, _g) = s.open(old);
        assert_eq!(r, Reopened::Opened { path: new.clone(), relocated: true });
        assert!(s.has(&new) && !s.has(old));
    }

    #[test]
    fn a_failed_renewal_keeps_the_old_entry() {
        let (s, api, _d) = store("renew-fails");
        let old = Path::new("/Volumes/A/Lib");
        s.remember(old).unwrap();
        *api.world.borrow_mut().get_mut(&1).unwrap() = (PathBuf::from("/Volumes/A/Moved"), true);
        *api.refuse_create.borrow_mut() = true;
        let (r, _g) = s.open(old);
        assert_eq!(r, Reopened::Opened { path: PathBuf::from("/Volumes/A/Moved"), relocated: true });
        assert!(s.has(old), "it still resolves next time");
    }

    #[test]
    fn a_bookmark_that_does_not_resolve_is_not_found() {
        let (s, api, _d) = store("gone");
        let p = Path::new("/Volumes/A/Lib");
        s.remember(p).unwrap();
        api.world.borrow_mut().clear(); // the disk is out
        let (r, g) = s.open(p);
        assert_eq!(r, Reopened::NotFound);
        assert!(g.is_none());
        assert_eq!(s.resolves(p), Some(false));
        assert_eq!(*api.starts.borrow(), 0, "nothing was started");
        // Connected again: the same bookmark resolves.
        api.world.borrow_mut().insert(1, (p.to_path_buf(), false));
        assert!(matches!(s.open(p).0, Reopened::Opened { relocated: false, .. }));
        assert_eq!(s.resolves(p), Some(true));
    }

    #[test]
    fn a_folder_that_is_gone_after_resolving_is_not_found_and_the_access_ends() {
        let (s, api, _d) = store("deleted");
        let p = Path::new("/Volumes/A/Lib");
        s.remember(p).unwrap();
        api.missing_dirs.borrow_mut().push(p.to_path_buf());
        let (r, g) = s.open(p);
        assert_eq!(r, Reopened::NotFound);
        assert!(g.is_none());
        assert_eq!((*api.starts.borrow(), *api.stops.borrow()), (1, 1), "what was started is stopped");
        assert_eq!(s.resolves(p), Some(false));
    }

    #[test]
    fn a_disk_that_cannot_hold_a_bookmark_says_so() {
        let (s, api, _d) = store("eperm");
        *api.refuse_create.borrow_mut() = true;
        assert_eq!(s.remember(Path::new("/Volumes/USB/Lib")), Err("Operation not permitted".into()));
        assert!(!s.has(Path::new("/Volumes/USB/Lib")));
    }

    #[test]
    fn corrupt_base64_is_not_found() {
        let (s, _api, d) = store("b64");
        std::fs::write(d.join("bookmarks.json"), br#"{"/x":"***"}"#).unwrap();
        assert_eq!(s.open(Path::new("/x")).0, Reopened::NotFound);
    }

    #[test]
    fn the_screen_names_the_volume_and_the_folder() {
        assert_eq!(describe(Path::new("/Volumes/Photos/Work/Scrapbook")), ("Photos".into(), "Scrapbook".into()));
        assert_eq!(describe(Path::new("/Volumes/Photos")), ("Photos".into(), "Photos".into()));
        assert_eq!(describe(Path::new("/Users/me/Scrapbook")), ("".into(), "Scrapbook".into()));
    }

    /// The system's own bookmark of a real folder: made, stored, resolved again to the same path, then renamed (outside a
    /// sandbox, so the access calls are no-ops; the sandbox run is `packaging/mac-dev-sandbox.sh`).
    #[test]
    fn the_system_bookmark_follows_a_renamed_folder() {
        let d = tmp("native");
        let (lib, app) = (d.join("Lib"), d.join("app"));
        std::fs::create_dir_all(&lib).unwrap();
        let s = Store::new(&app, Arc::new(Native));
        s.remember(&lib).unwrap();
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap();
        let (r, g) = s.open(&lib);
        assert!(matches!(&r, Reopened::Opened { path, relocated: false } if canon(path) == canon(&lib)), "{r:?}");
        drop(g);
        let moved = d.join("Renamed");
        std::fs::rename(&lib, &moved).unwrap();
        let (r, _g) = s.open(&lib);
        assert!(matches!(&r, Reopened::Opened { path, relocated: true } if canon(path) == canon(&moved)), "{r:?}");
        assert!(s.has(&moved) || s.has(&canon(&moved)));
        std::fs::remove_dir_all(&moved).unwrap();
        assert!(matches!(s.open(&moved).0, Reopened::NotFound | Reopened::NoBookmark));
        let _ = std::fs::remove_dir_all(&d);
    }
}
