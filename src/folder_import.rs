//! I2: importing a plain folder of media. The
//! folder picked becomes a folder at the top of the library and its
//! sub-folders the same tree below it; files are ordinary local adds
//! (content hash, equal files merged, previews), committed in chunks as
//! the Eagle import does. The folder is only read.
//!
//! Skipped: hidden and system files and folders (and everything inside a
//! hidden folder), names starting with `.`, `Thumbs.db`, `desktop.ini`,
//! `*.part`, empty files, links and junctions (not followed). By default only
//! pictures, videos, PDFs and `.url` links; `all_files` takes every other file too.

use crate::eagle::{ImportMap, Outcome};
use crate::i18n::tr;
use crate::session::session_import::{Added, Batch, EFolder, ImportBytes, ImportErr, ImportMeta, ImportSrc};
use crate::session::{Res, Session};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Extensions taken by default (pictures Gleanash makes previews of, common
/// videos, PDFs, Windows link files).
pub const MEDIA: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "tif", "tiff", "svg", "mp4", "mov", "webm", "mkv", "avi", "m4v", "pdf", "url"];
const MAX_DEPTH: usize = 64;

/// What an import of the folder would bring (`folder_probe`).
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct FolderProbe {
    pub name: String,
    /// Media files (taken by default), and their size.
    pub files: usize,
    pub bytes: u64,
    /// Sub-folders (the folder itself not counted).
    pub folders: usize,
    /// Media files by extension.
    pub exts: BTreeMap<String, usize>,
    /// Other files by extension ("" for none): taken with `all_files`.
    pub other: BTreeMap<String, usize>,
    pub other_files: usize,
    pub other_bytes: u64,
    /// Hidden or system entries, and links or junctions, left out.
    pub hidden: usize,
    pub links: usize,
    /// Files an earlier import of this folder brought.
    pub already: usize,
}

/// `folder_import`'s choices.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Options {
    /// Take every file, not only pictures, videos, PDFs and links.
    pub all_files: bool,
}

/// One file found.
#[derive(Clone, Debug)]
struct Found {
    /// Path relative to the root, `/`-separated.
    rel: String,
    path: PathBuf,
    /// The folder it is in (relative, "" for the root).
    dir: String,
    len: u64,
    mtime: i64,
    media: bool,
}

#[derive(Default)]
struct Scan {
    /// Sub-folders, relative, parents before children.
    dirs: Vec<String>,
    files: Vec<Found>,
    hidden: usize,
    links: usize,
}

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').filter(|(s, _)| !s.is_empty()).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// Left out by name.
fn junk(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    name.starts_with('.') || low == "thumbs.db" || low == "desktop.ini" || low.ends_with(".part")
}

#[cfg(windows)]
fn hidden_attr(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM
    m.file_attributes() & (0x2 | 0x4) != 0
}

/// macOS: the `UF_HIDDEN` flag (`chflags hidden`); names starting with a dot are left out by [`junk`].
#[cfg(target_os = "macos")]
fn hidden_attr(m: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    crate::macshell::is_uf_hidden(m.st_flags())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn hidden_attr(_: &std::fs::Metadata) -> bool {
    false
}

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
}

fn scan(root: &Path) -> Res<Scan> {
    let m = std::fs::symlink_metadata(root).map_err(|e| format!("{}: {e}", root.display()))?;
    if !m.is_dir() || m.file_type().is_symlink() {
        return Err(tr("폴더를 고르세요").into());
    }
    let mut out = Scan::default();
    let mut level: Vec<String> = vec![String::new()];
    for _ in 0..=MAX_DEPTH {
        let mut next = vec![];
        for rel in &level {
            let dir = if rel.is_empty() { root.to_path_buf() } else { root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)) };
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name().to_string_lossy().into_owned();
                let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
                if m.file_type().is_symlink() {
                    out.links += 1;
                    continue;
                }
                if hidden_attr(&m) || junk(&name) {
                    out.hidden += 1;
                    continue;
                }
                let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
                if m.is_dir() {
                    next.push(r);
                } else if m.is_file() && m.len() > 0 {
                    let ext = ext_of(&name);
                    out.files.push(Found { rel: r, path: e.path(), dir: rel.clone(), len: m.len(), mtime: mtime_ms(&m), media: MEDIA.contains(&ext.as_str()) });
                }
            }
        }
        out.dirs.extend(next.iter().cloned());
        level = next;
        if level.is_empty() {
            break;
        }
    }
    Ok(out)
}

/// The map's key of a file: its place, size and time (a changed file is new).
fn key(f: &Found) -> String {
    format!("{}\u{0}{}\u{0}{}", f.rel, f.len, f.mtime)
}

fn map_path(s: &Session, root: &Path) -> PathBuf {
    let canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    crate::eagle::map_file(&s.app, "folder-import", &s.lib_id(), &canon.to_string_lossy().to_lowercase())
}

fn root_name(root: &Path) -> String {
    root.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| root.to_string_lossy().trim_end_matches(['\\', '/', ':']).to_string())
}

pub fn probe(s: &Session, root: &Path) -> Res<FolderProbe> {
    let sc = scan(root)?;
    let map = ImportMap::load(&map_path(s, root));
    let mut p = FolderProbe { name: root_name(root), folders: sc.dirs.len(), hidden: sc.hidden, links: sc.links, ..Default::default() };
    for f in &sc.files {
        let ext = ext_of(&f.rel);
        if f.media {
            p.files += 1;
            p.bytes += f.len;
            *p.exts.entry(ext).or_default() += 1;
        } else {
            p.other_files += 1;
            p.other_bytes += f.len;
            *p.other.entry(ext).or_default() += 1;
        }
        p.already += map.items.contains_key(&key(f)) as usize;
    }
    Ok(p)
}

/// The address in a Windows link file (`URL=` line).
fn url_of(p: &Path) -> String {
    let Ok(b) = std::fs::read(p) else { return String::new() };
    if b.len() > 1 << 20 {
        return String::new();
    }
    String::from_utf8_lossy(&b).lines().find_map(|l| l.trim().strip_prefix("URL=").map(|u| u.trim().to_string())).unwrap_or_default()
}

/// Import the folder `root` into `s` (stops between files when `cancel` is
/// set; every chunk is committed, so importing again goes on).
pub fn import(s: &Session, root: &Path, o: &Options, cancel: &AtomicBool, progress: &dyn Fn(&crate::eagle::Progress)) -> Res<Outcome> {
    let t0 = Instant::now();
    let sc = scan(root)?;
    let mp = map_path(s, root);
    let mut map = ImportMap::load(&mp);
    let mut out = Outcome::default();
    progress(&out.progress("folders", 0, sc.dirs.len() + 1));
    // The root is the folder ".", every sub-folder its relative path.
    let mut want = vec![EFolder { eid: ".".into(), name: root_name(root), parent: None }];
    for d in &sc.dirs {
        let (parent, name) = d.rsplit_once('/').map(|(p, n)| (p.to_string(), n.to_string())).unwrap_or((".".into(), d.clone()));
        want.push(EFolder { eid: d.clone(), name, parent: Some(parent) });
    }
    let plan = s.import_folders(&want, &map.folders).map_err(|e| e.msg)?;
    out.folders_created = plan.created;
    out.folders_reused = plan.reused;
    for (eid, gid) in &plan.map {
        map.folders.insert(eid.clone(), gid.clone());
    }
    map.save(&mp)?;
    let files: Vec<&Found> = sc.files.iter().filter(|f| f.media || o.all_files).collect();
    out.total = files.len();
    let mut batch = Batch::default();
    let mut stop: Option<String> = None;
    let flush = |batch: &mut Batch, map: &mut ImportMap, out: &mut Outcome| -> Option<String> {
        let r = s.import_flush(batch);
        for (eid, gid) in &r.done {
            map.items.insert(eid.clone(), gid.clone());
        }
        for eid in r.failed {
            out.added -= 1;
            out.fail(eid, "file");
        }
        if let Err(e) = map.save(&mp) {
            return Some(e);
        }
        r.stop
    };
    for (i, f) in files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        if s.stopping() {
            stop = Some(tr("스크랩북이 닫혔습니다").to_string());
            break;
        }
        progress(&out.progress("items", i, out.total));
        let k = key(f);
        if map.items.contains_key(&k) {
            out.unchanged += 1;
            continue;
        }
        let fname = f.rel.rsplit('/').next().unwrap_or(&f.rel).to_string();
        let ext = ext_of(&fname);
        let stem = if ext.is_empty() { fname.clone() } else { fname[..fname.len() - ext.len() - 1].to_string() };
        let folder = plan.map.get(if f.dir.is_empty() { "." } else { f.dir.as_str() }).cloned();
        let meta = ImportMeta { name: stem, folders: folder.into_iter().collect(), url: if ext == "url" { url_of(&f.path) } else { String::new() }, added: f.mtime, ..Default::default() };
        let src = ImportSrc { original: ImportBytes::Path(f.path.clone()), preview: None };
        // Failures are listed by the file's place in the folder (not by its content).
        match s.import_add(&mut batch, &k, &src, &meta) {
            Ok(Added::New) => {
                out.added += 1;
                out.bookmarks += (ext == "url") as usize;
            }
            Ok(Added::Merged(gid)) => {
                out.merged += 1;
                map.items.insert(k, gid);
            }
            Ok(Added::Unchanged(gid)) => {
                out.unchanged += 1;
                map.items.insert(k, gid);
            }
            Err(ImportErr { stop: true, msg }) => {
                stop = Some(msg);
                break;
            }
            Err(ImportErr { stop: false, .. }) => out.fail(f.rel.clone(), "file"),
        }
        if batch.len() >= crate::eagle::CHUNK || batch.bytes() >= crate::eagle::CHUNK_BYTES {
            if let Some(e) = flush(&mut batch, &mut map, &mut out) {
                stop = Some(e);
                break;
            }
        }
    }
    if let Some(e) = flush(&mut batch, &mut map, &mut out) {
        stop.get_or_insert(e);
    }
    // Failures in a flush are listed by map key: show the place only.
    for f in &mut out.failures {
        if let Some((rel, _)) = f.id.split_once('\u{0}') {
            f.id = rel.to_string();
        }
    }
    out.bookmarks = out.bookmarks.min(out.added);
    out.stopped = stop.unwrap_or_default();
    out.seconds = t0.elapsed().as_secs_f64();
    progress(&out.progress("done", out.total, out.total));
    Ok(out)
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;

    /// A file or folder with `UF_HIDDEN` (Finder's "hidden"), like a dot name, is left out and counted.
    #[test]
    fn scan_skips_uf_hidden_items_and_dot_names() {
        let root = std::env::temp_dir().join(format!("gl-folder-hidden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("hid")).unwrap();
        std::fs::write(root.join("seen.png"), b"x").unwrap();
        std::fs::write(root.join("flag.png"), b"x").unwrap();
        std::fs::write(root.join(".dot.png"), b"x").unwrap();
        std::fs::write(root.join("hid").join("in.png"), b"x").unwrap();
        for n in ["flag.png", "hid"] {
            let c = std::ffi::CString::new(root.join(n).to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::chflags(c.as_ptr(), libc::UF_HIDDEN) }, 0);
        }
        let sc = scan(&root).unwrap();
        let names: Vec<_> = sc.files.iter().map(|f| f.rel.clone()).collect();
        assert_eq!(names, vec!["seen.png".to_string()]);
        assert_eq!(sc.hidden, 3);
        let _ = std::fs::remove_dir_all(&root);
    }
}
