//! The "recent items" shortcuts Windows leaves for a decrypted temp copy
//!
//! Why: when another app opens a file through the shell, Windows adds a
//! shortcut to `%APPDATA%\Microsoft\Windows\Recent\` that names the file and
//! its folder. Deleting the copy leaves that shortcut behind (a name and a
//! path to nothing). `plaincopies` calls [`clean`] after it removed copies, and
//! at the start of the app.
//!
//! What: every `*.lnk` directly in the Recent folder is read (`IShellLinkW`,
//! loaded through `IPersistFile` without resolving, so a missing target costs
//! nothing); it is deleted only when its target lies inside one of the given
//! roots (this instance's copy folder and the folders of earlier versions).
//! A shortcut that points elsewhere, cannot be read or has no target is never
//! touched. Not touched at all, by decision: the automatic destinations (jump
//! lists) and the `RecentDocs` registry key (§8 rows 5 and 6).
//!
//! Only Windows has this; elsewhere [`clean`] does nothing.

#[cfg(any(windows, test))]
use std::path::Component;
use std::path::{Path, PathBuf};

/// The Recent folder of the signed-in person (`%APPDATA%\Microsoft\Windows\Recent`), or `None`
/// where there is none (not Windows) or in a test profile (`GLEANASH_APPDATA`: the real folder
/// is never touched by a test run).
pub fn default_dir() -> Option<PathBuf> {
    if !cfg!(windows) || std::env::var_os("GLEANASH_APPDATA").is_some() {
        return None;
    }
    dirs::data_dir().map(|d| d.join("Microsoft").join("Windows").join("Recent"))
}

/// Delete the shortcuts in `recent` whose target is inside any of `roots`.
/// Returns how many it deleted. Never fails: a folder or shortcut that cannot be read is left alone.
pub fn clean(recent: &Path, roots: &[PathBuf]) -> usize {
    imp::clean(recent, roots)
}

/// `path` as a comparable key: absolute spelling, `\\?\` removed, `.`/`..` resolved, lower case,
/// and the longest part that exists resolved through the file system (so a short `HALLA~1` and
/// a long `halla` name the same folder, also when the file itself is already gone).
#[cfg(any(windows, test))]
fn key(path: &Path) -> Vec<String> {
    // `.` and `..` first, by spelling (a file that is gone cannot be resolved by the file system).
    let mut base = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                base.pop();
            }
            c => base.push(c.as_os_str()),
        }
    }
    let mut tail: Vec<std::ffi::OsString> = vec![];
    let real = loop {
        match std::fs::canonicalize(&base) {
            Ok(c) => break c,
            Err(_) => match (base.file_name().map(|n| n.to_os_string()), base.parent().map(Path::to_path_buf)) {
                (Some(n), Some(p)) if !p.as_os_str().is_empty() => {
                    tail.push(n);
                    base = p;
                }
                _ => break base.clone(),
            },
        }
    };
    let mut full = real;
    for t in tail.into_iter().rev() {
        full.push(t);
    }
    let mut out = vec![];
    for c in full.components() {
        match c {
            Component::Prefix(p) => {
                let s = p.as_os_str().to_string_lossy().to_lowercase();
                // `\\?\C:` and `C:` are one drive; `\\?\UNC\srv\share` is `\\srv\share`.
                out.push(s.strip_prefix(r"\\?\unc\").map(|r| format!(r"\\{r}")).or_else(|| s.strip_prefix(r"\\?\").map(String::from)).unwrap_or(s));
            }
            Component::Normal(n) => out.push(n.to_string_lossy().to_lowercase()),
            Component::RootDir | Component::CurDir | Component::ParentDir => {}
        }
    }
    out
}

/// Is `target` strictly inside one of `roots` (a folder name boundary, never a name that merely starts alike)?
#[cfg(any(windows, test))]
fn inside(target: &Path, roots: &[Vec<String>]) -> bool {
    let t = key(target);
    roots.iter().any(|r| !r.is_empty() && t.len() > r.len() && t[..r.len()] == r[..])
}

/// For the tests of the modules that call [`clean`]: a shortcut file at `lnk` that points at `target`.
#[cfg(all(test, windows))]
pub(crate) use imp::make_link;

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn clean(_: &Path, _: &[PathBuf]) -> usize {
        0
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::Foundation::MAX_PATH;
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    pub fn clean(recent: &Path, roots: &[PathBuf]) -> usize {
        if roots.is_empty() || !recent.is_dir() {
            return 0;
        }
        let roots: Vec<Vec<String>> = roots.iter().map(|r| key(r)).collect();
        let recent = recent.to_path_buf();
        // Its own thread with its own COM apartment: the caller may be any thread (one of
        // Tauri's, a worker), already in a different COM mode.
        std::thread::Builder::new().name("recentlinks".into()).spawn(move || scan(&recent, &roots)).ok().and_then(|h| h.join().ok()).unwrap_or(0)
    }

    fn scan(recent: &Path, roots: &[Vec<String>]) -> usize {
        let Ok(rd) = std::fs::read_dir(recent) else { return 0 };
        let mut n = 0;
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            for e in rd.flatten() {
                let p = e.path();
                let is_lnk = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"));
                // A plain file only: a folder or a link to one is never followed.
                if !is_lnk || !std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
                    continue;
                }
                if target_of(&p).is_some_and(|t| inside(&t, roots)) && std::fs::remove_file(&p).is_ok() {
                    n += 1;
                }
            }
            if init {
                CoUninitialize();
            }
        }
        n
    }

    /// The path a shortcut points at, or `None` (unreadable, or it has no file target).
    ///
    /// # Safety
    /// COM must be initialised on this thread.
    unsafe fn target_of(lnk: &Path) -> Option<PathBuf> {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let wide: Vec<u16> = lnk.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
        file.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
        let mut buf = vec![0u16; MAX_PATH as usize * 4];
        let mut fd = WIN32_FIND_DATAW::default();
        link.GetPath(&mut buf, &mut fd, 0).ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }

    /// For the tests: a shortcut file at `lnk` that points at `target`.
    #[cfg(test)]
    pub(crate) fn make_link(lnk: &Path, target: &Path) {
        std::thread::scope(|s| {
            s.spawn(|| unsafe {
                let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                let t: Vec<u16> = target.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
                link.SetPath(PCWSTR(t.as_ptr())).unwrap();
                let file: IPersistFile = link.cast().unwrap();
                let l: Vec<u16> = lnk.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
                file.Save(PCWSTR(l.as_ptr()), true).unwrap();
                if init {
                    CoUninitialize();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join("gleanash-recentlinks-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn rm(d: &Path) {
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn inside_means_below_a_root_by_whole_folder_names() {
        let base = tmp("inside");
        let root = base.join("gleanash-plain").join("abc");
        let roots = vec![key(&root)];
        assert!(inside(&root.join("open").join("x").join("a.jpg"), &roots));
        // Case and `..` do not matter; a missing file is judged by its spelling.
        assert!(inside(&root.join("OPEN").join("..").join("copy").join("A.JPG"), &roots));
        // The root itself, a sibling that starts alike, another instance, the parent: no.
        assert!(!inside(&root, &roots));
        assert!(!inside(&base.join("gleanash-plain").join("abcd").join("a.jpg"), &roots));
        assert!(!inside(&base.join("gleanash-plain").join("zzz").join("a.jpg"), &roots));
        assert!(!inside(&base.join("gleanash-plain"), &roots));
        assert!(!inside(&root.join("..").join("abcd").join("a.jpg"), &roots));
        assert!(!inside(Path::new(""), &roots));
        assert!(!inside(&root.join("a.jpg"), &[]));
        rm(&base);
    }

    #[test]
    fn nothing_to_do_for_a_missing_folder_or_no_roots() {
        let base = tmp("none");
        assert_eq!(clean(&base.join("missing"), &[base.clone()]), 0);
        assert_eq!(clean(&base, &[]), 0);
        rm(&base);
    }

    #[cfg(windows)]
    #[test]
    fn only_shortcuts_into_the_copy_folders_are_deleted() {
        let base = tmp("clean");
        let recent = base.join("Recent");
        let root = base.join("temp").join("gleanash-plain").join("abc");
        let legacy = base.join("temp").join("gleanash-open");
        let other_root = base.join("temp").join("gleanash-plain").join("other-instance");
        let sibling = base.join("temp").join("gleanash-plain").join("abcd");
        let docs = base.join("docs");
        for d in [&recent, &root, &legacy, &other_root, &sibling, &docs] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Names with a space, `&` and Korean letters, as a person's files have.
        let ours = root.join("open").join("a8f3k2 & 사본.jpg");
        let old = legacy.join("id1").join("여권 사본.png");
        for f in [&ours, &old] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b"x").unwrap();
        }
        let kept: Vec<PathBuf> = [other_root.join("x.jpg"), sibling.join("x.jpg"), docs.join("report.txt")]
            .into_iter()
            .map(|t| {
                std::fs::write(&t, b"x").unwrap();
                t
            })
            .collect();
        imp::make_link(&recent.join("ours.lnk"), &ours);
        imp::make_link(&recent.join("old.lnk"), &old);
        // A shortcut whose target is already gone is still recognised by where it pointed.
        std::fs::remove_file(&old).unwrap();
        imp::make_link(&recent.join("other-instance.lnk"), &kept[0]);
        imp::make_link(&recent.join("sibling.lnk"), &kept[1]);
        imp::make_link(&recent.join("docs.lnk"), &kept[2]);
        imp::make_link(&recent.join("the-root-folder.LNK"), &root);
        // Not shortcuts, or not readable as one: left alone.
        std::fs::write(recent.join("notes.txt"), b"x").unwrap();
        std::fs::write(recent.join("broken.lnk"), b"not a shortcut").unwrap();
        std::fs::create_dir_all(recent.join("folder.lnk")).unwrap();

        let n = clean(&recent, &[root.clone(), legacy.clone()]);
        assert_eq!(n, 2, "ours and the old one");
        let mut left: Vec<String> = std::fs::read_dir(&recent).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, ["broken.lnk", "docs.lnk", "folder.lnk", "notes.txt", "other-instance.lnk", "sibling.lnk", "the-root-folder.LNK"]);
        // What the shortcuts pointed at is not touched.
        assert!(ours.exists() && docs.join("report.txt").exists());
        // A second pass finds nothing more.
        assert_eq!(clean(&recent, &[root, legacy]), 0);
        rm(&base);
    }
}
