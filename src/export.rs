//! Exporting the whole library: as an Eagle
//! `.library` folder, as a plain folder of media (metadata lost), or as an
//! encrypted Gleanash archive (`archive.rs`). Desktop only.
//!
//! Every export is written under a `.part` name and renamed only once it is
//! complete (and, for the archive, verified); a stopped or failed export
//! removes its `.part` (plaintext is not left half-written). Items in a
//! locked folder that is not open here cannot be read and are counted, not
//! exported, unless the export was given that folder's password (then it is
//! open while the export runs); the archive carries them sealed.
//!
//! Names, extensions and addresses are record fields any device of the library
//! can write: none of them goes into a path or a link file unchecked, and every
//! decrypted original gets the Mark of the Web.

use crate::i18n::tr;
use crate::session::{Res, Session};
use gleanash_shared::{Folder, Item};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// `export_library`'s request.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ExportOptions {
    /// `eagle`, `folder`, `archive` (E3a, sealed under an archive password of its own) or `archive_plain`
    /// (E3b, no password).
    pub format: String,
    /// E3a: the archive's own password, twice (not the library's; it is asked for at each export).
    pub archive_password: String,
    pub archive_password2: String,
    /// Eagle: Gleanash's trash as Eagle's deleted items.
    pub include_deleted: bool,
    /// `eagle`/`folder`: passwords of locked folders that are closed here, by folder id. The folders
    /// they open are open while the export runs and closed again after it; their items go out as ordinary
    /// folders, like an open locked folder's. A wrong password leaves its folder out (and is named in the
    /// outcome). `export_probe` checks them without opening anything.
    pub passwords: BTreeMap<String, String>,
}

/// A locked folder closed here (`export_probe`'s `locked`).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ClosedFolder {
    pub id: String,
    pub name: String,
}

/// What an export would write (`export_probe`).
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ExportProbe {
    /// Items that would be written (the trash only for Eagle with `include_deleted`).
    pub items: usize,
    /// Their originals' size (bytes). For `archive`: what the archive holds, recently deleted items' originals and
    /// the previews included.
    pub bytes: u64,
    pub folders: usize,
    /// Items in the trash (not written by `folder`; by `eagle` only if asked).
    pub trashed: usize,
    /// Items in locked folders that are not open here (not written by `eagle`/`folder`).
    pub locked_closed: usize,
    /// Locked folders that are open here: written as ordinary folders (`eagle`/`folder`).
    pub unlocked: Vec<String>,
    /// `eagle`/`folder`: the locked folders closed here that a password can open now (not those inside another
    /// closed one), by name. Empty for `archive`, which carries them sealed.
    pub locked: Vec<ClosedFolder>,
    /// Ids of the folders in `passwords` whose password is wrong (checked only when passwords are given).
    pub wrong_password: Vec<String>,
    /// Items whose original is not on this device (fetched while exporting, or skipped).
    pub missing: usize,
    /// Clips of a video or audio file (they have no file of their own): not written by
    /// `eagle`/`folder` (their originals are), carried by the archive as records. Not in `items`
    /// for `eagle`/`folder`.
    pub clips: usize,
    /// Mood boards (they are no files): not written by `eagle`/`folder`, carried by the archive as
    /// records. Not in `items` for `eagle`/`folder`.
    pub boards: usize,
    /// `folder`: items in more than one folder (a copy in each) and the extra bytes.
    pub multi_folder: usize,
    pub multi_extra_bytes: u64,
}

/// Where an export is (`export` events).
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ExportProgress {
    /// `items`, `verify` (the archive), `done`.
    pub phase: &'static str,
    pub done: usize,
    pub total: usize,
    pub bytes: u64,
}

/// `export_library`'s answer.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ExportOutcome {
    pub format: String,
    /// What was written (a folder or the archive file); "" when nothing was kept.
    pub path: String,
    /// Items written.
    pub items: usize,
    /// Files written (`folder`: one per folder an item is in).
    pub files: usize,
    pub bytes: u64,
    /// Items in locked folders not open here.
    pub skipped_locked: usize,
    /// Clips left out (`eagle`, `folder`): a clip is a span of another item's file, which is written
    /// whole when that item is in the export.
    pub skipped_clips: usize,
    /// Mood boards left out (`eagle`, `folder`); their pictures are written as the items they are.
    pub skipped_boards: usize,
    /// Items whose original is on no device that answered.
    pub skipped_missing: usize,
    /// Items whose original could not be read (damaged here: fetched again), and addresses that are
    /// no web address (no link file is written for them).
    pub failed: usize,
    /// Locked folders written as ordinary folders (their names).
    pub unlocked: Vec<String>,
    /// Locked folders whose given password was wrong: left out (their names).
    pub wrong_password: Vec<String>,
    pub cancelled: bool,
    /// Why it stopped early ("" if it did not).
    pub stopped: String,
    pub seconds: f64,
}

/// The library folder: an export may not go inside it.
fn inside_library(s: &Session, dir: &Path) -> bool {
    let lib = std::fs::canonicalize(s.dir()).unwrap_or_else(|_| s.dir());
    let d = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    d.starts_with(&lib)
}

/// A name for a file or folder: Windows' forbidden characters and reserved
/// names replaced (`demo::safe_name`), never empty.
pub fn file_name(name: &str) -> String {
    crate::demo::safe_name(name)
}

/// `<dir>\<base><suffix>`, or `<base> (2)<suffix>`, … : the first that is
/// not there.
fn free_target(dir: &Path, base: &str, suffix: &str) -> PathBuf {
    let mut i = 1;
    loop {
        let name = if i == 1 { format!("{base}{suffix}") } else { format!("{base} ({i}){suffix}") };
        let p = dir.join(&name);
        if !p.exists() {
            return p;
        }
        i += 1;
    }
}

/// A new name for an export's target while it is written: `<target>.gl-<random>.part`. Nothing of the
/// person's is called that, so writing it and removing it never touches a file of theirs.
pub fn part_of(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(format!(".gl-{}.part", gleanash_store::new_id()));
    PathBuf::from(s)
}

/// Is `name` a `.part` name [`part_of`] made for a target called `target`?
fn is_part_of(name: &str, target: &str) -> bool {
    name.strip_prefix(target)
        .and_then(|r| r.strip_prefix(".gl-"))
        .and_then(|r| r.strip_suffix(".part"))
        .is_some_and(|id| id.len() == 14 && gleanash_store::valid_id(id))
}

/// A new file beside `path` to write into before it is renamed to `path`: a random name ending in `.part`,
/// opened with `create_new`, so no file that is already there is written over. The name does not
/// grow with `path`'s own.
pub(crate) fn create_part(path: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    let p = path.with_file_name(format!("gl-{}.part", gleanash_store::new_id()));
    let f = std::fs::OpenOptions::new().write(true).create_new(true).open(&p)?;
    Ok((p, f))
}

/// Mark a file written from a synced original as coming from the internet (the `Zone.Identifier` stream,
/// "Mark of the Web"): Office blocks its macros and SmartScreen asks before running it. A drive without
/// streams (FAT, some shares) cannot hold the mark: logged, and the file stays. macOS: `com.apple.quarantine`.
pub(crate) fn mark_from_internet(path: &Path) {
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        if let Err(e) = std::fs::write(stream, b"[ZoneTransfer]\r\nZoneId=3\r\n") {
            // No file name in the log: it is the item's.
            eprintln!("mark of the web: {e}");
        }
    }
    // macOS: the `com.apple.quarantine` attribute, which Gatekeeper reads (a sandboxed app's files may get it from
    // the system as well; this makes it certain). The same drive caveat as above.
    #[cfg(target_os = "macos")]
    if let Err(e) = crate::macshell::quarantine(path) {
        eprintln!("quarantine: {e}");
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = path;
}

/// Remove a file or folder, trying again for a while (Windows keeps a file
/// busy for a moment after a scanner looked at it).
pub fn remove_all(p: &Path) {
    for _ in 0..20 {
        let r = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        if r.is_ok() || !p.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// An export being written under its `.part` name: removed unless kept.
pub struct Part {
    pub part: PathBuf,
    pub fin: PathBuf,
    kept: bool,
}

impl Part {
    pub fn new(fin: PathBuf) -> Part {
        // Left by an export that did not end (the app was killed): it is ours to remove.
        if let (Some(dir), Some(target)) = (fin.parent(), fin.file_name().and_then(|n| n.to_str())) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if e.file_name().to_str().is_some_and(|n| is_part_of(n, target)) {
                    remove_all(&e.path());
                }
            }
        }
        Part { part: part_of(&fin), fin, kept: false }
    }
    /// Complete: rename to the final name.
    pub fn keep(mut self) -> Res<PathBuf> {
        std::fs::rename(&self.part, &self.fin).map_err(|e| e.to_string())?;
        self.kept = true;
        Ok(self.fin.clone())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.kept {
            remove_all(&self.part);
        }
    }
}

/// The message for a write that failed (a full drive says so).
pub fn write_error(dir: &Path, e: &std::io::Error) -> String {
    if gleanash_store::space::is_full(e) {
        let drive = dir.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        trf!("{0} 드라이브에 공간이 없어 내보내기를 멈췄습니다", drive)
    } else {
        trf!("내보내지 못했습니다: {0}", e)
    }
}

/// What a plaintext export takes from the library: the readable entries,
/// the folders whose items are readable, and how many items are not.
struct Plan {
    items: Vec<Item>,
    folders: Vec<Folder>,
    closed: usize,
    unlocked: Vec<String>,
}

fn plan(s: &Session) -> Plan {
    let lib = s.library();
    let readable = s.readable_folders();
    let locked = s.locked_folders();
    let folders: Vec<Folder> = lib.folders.into_iter().filter(|f| readable.contains(&f.id)).collect();
    let unlocked = folders.iter().filter(|f| locked.contains(&f.id)).map(|f| f.name.clone()).collect();
    Plan { items: lib.items, folders, closed: s.closed_items(), unlocked }
}

/// Is the original of this entry on this device?
fn here(s: &Session, it: &Item) -> bool {
    !it.has_original() || s.store().has_blob(&s.original_source(&it.id), gleanash_store::BlobKind::Original)
}

/// A link item or an address-only entry (no file): written as a Windows link file.
pub(crate) fn is_address(it: &Item) -> bool {
    it.fk.is_empty() || it.link
}

/// The link file of an address, or `None` when it is not a web address the shell may get (the same check as
/// "open source"): a line break in `url` would add keys of its own (`IconFile=\\host\…`), and a
/// `file:` address or a path would be run by a double click.
pub(crate) fn shortcut(url: &str) -> Option<Vec<u8>> {
    crate::backend::check_web(url).is_ok().then(||format!("[InternetShortcut]\r\nURL={url}\r\n").into_bytes())
}

/// The macOS link file (`.webloc`, a property list holding `URL`) of an address, or `None` when it is not a web address
/// the system may get (the same check as [`shortcut`]). Dragged out as a file promise on the Mac.
pub(crate) fn webloc(url: &str) -> Option<Vec<u8>> {
    crate::backend::check_web(url).ok()?;
    let esc = url.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    Some(
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>URL</key>\n\t<string>{esc}</string>\n</dict>\n</plist>\n"
        )
        .into_bytes(),
    )
}

/// A record's extension as part of a file name: 1 to 10 ASCII letters and digits, else none.
fn plain_ext(ext: &str) -> &str {
    if (1..=10).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        ext
    } else {
        ""
    }
}

/// The folder ids of `it` that are exported.
fn item_folders(it: &Item, known: &BTreeSet<&str>) -> Vec<String> {
    it.folders.iter().filter(|f| known.contains(f.as_str())).cloned().collect::<BTreeSet<_>>().into_iter().collect()
}

fn is_archive(format: &str) -> bool {
    format == "archive" || format == "archive_plain"
}

pub fn probe(s: &Session, o: &ExportOptions) -> Res<ExportProbe> {
    let p = plan(s);
    let arch = is_archive(&o.format);
    let known: BTreeSet<&str> = p.folders.iter().map(|f| f.id.as_str()).collect();
    let mut out = ExportProbe { folders: p.folders.len(), locked_closed: p.closed, unlocked: p.unlocked.clone(), ..Default::default() };
    for it in &p.items {
        if it.deleted {
            out.trashed += 1;
            let written = arch || (o.format == "eagle" && o.include_deleted);
            if !written {
                continue;
            }
        }
        if it.clip.is_some() && !arch {
            out.clips += 1;
            continue;
        }
        if it.board.is_some() && !arch {
            out.boards += 1;
            continue;
        }
        out.items += 1;
        out.bytes += it.size;
        out.missing += (!here(s, it)) as usize;
        let n = item_folders(it, &known).len();
        if n > 1 {
            out.multi_folder += 1;
            out.multi_extra_bytes += it.size * (n as u64 - 1);
        }
    }
    if o.format != "folder" {
        out.multi_folder = 0;
        out.multi_extra_bytes = 0;
    }
    if !arch {
        out.locked = s.closed_locks().into_iter().map(|(id, name)| ClosedFolder { id, name }).collect();
        out.wrong_password = out.locked.iter().filter(|f| o.passwords.get(&f.id).is_some_and(|pw| !s.folder_password_ok(&f.id, pw))).map(|f| f.id.clone()).collect();
    }
    if arch {
        // The archive carries every live item record (closed locked folders sealed, as they are);
        // what it lacks is only the originals that are not here.
        out.items = s.store().with(|rep| rep.records().filter(|r| r.kind == gleanash_core::merge::kind::ITEM && r.is_live()).count());
        out.missing = s.missing_originals().len();
        if o.format == "archive" {
            out.unlocked.clear();
            out.locked_closed = 0;
        }
        // E3b writes the open locked folders as ordinary ones (`unlocked`), the closed ones stay locked
        // (`locked_closed`, carried as the sealed bytes they are).
        // The size is what the archive holds, not the visible items' originals: the files of
        // recently deleted items go in too.
        out.bytes = s.store().archive_bytes();
    }
    Ok(out)
}

/// Run an export into the folder `dir` the person chose.
pub fn export(s: &Session, dir: &Path, o: &ExportOptions, cancel: &AtomicBool, progress: &dyn Fn(&ExportProgress)) -> Res<ExportOutcome> {
    if !dir.is_dir() {
        return Err(tr("내보낼 폴더를 찾지 못했습니다").into());
    }
    if inside_library(s, dir) {
        return Err(tr("스크랩북 폴더 안에는 내보낼 수 없습니다").into());
    }
    let t0 = Instant::now();
    // Locked folders opened for this export only: closed again however it ends.
    let mut opened = Opened { s, ids: vec![] };
    let mut wrong = vec![];
    if !is_archive(&o.format) {
        for (id, name) in s.closed_locks() {
            match o.passwords.get(&id).filter(|pw| !pw.is_empty()) {
                Some(pw) if s.unlock_folder(&id, pw).is_ok() => opened.ids.push(id),
                Some(_) => wrong.push(name),
                None => {}
            }
        }
    }
    let unlocked = plan(s).unlocked;
    let mut out = match o.format.as_str() {
        "eagle" => eagle(s, dir, o, cancel, progress)?,
        "folder" => folder(s, dir, cancel, progress)?,
        "archive" => {
            crate::open::check_new_password(&o.archive_password, &o.archive_password2)?;
            crate::archive::export(s, dir, &crate::archive::Make { plain: false, password: &o.archive_password }, cancel, progress)?
        }
        "archive_plain" => {
            let mut r = crate::archive::export(s, dir, &crate::archive::Make { plain: true, password: "" }, cancel, progress)?;
            r.unlocked = unlocked;
            r
        }
        _ => return Err(tr("내보내기 형식은 eagle, folder, archive, archive_plain 중 하나입니다").into()),
    };
    drop(opened);
    out.format = o.format.clone();
    out.wrong_password = wrong;
    out.seconds = t0.elapsed().as_secs_f64();
    progress(&ExportProgress { phase: "done", done: out.items, total: out.items, bytes: out.bytes });
    Ok(out)
}

/// Locked folders an export opened with the passwords it was given: closed again when it ends.
struct Opened<'a> {
    s: &'a Session,
    ids: Vec<String>,
}

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        for id in &self.ids {
            self.s.relock(id);
        }
    }
}

/// A file being written that remembers the error of a failed write (a full
/// drive ends the export; a file that cannot be read fails alone).
struct Out {
    f: std::io::BufWriter<std::fs::File>,
    err: Option<std::io::Error>,
}

impl std::io::Write for Out {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.f.write(b).inspect_err(|e| self.err = Some(std::io::Error::new(e.kind(), e.to_string())))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.f.flush().inspect_err(|e| self.err = Some(std::io::Error::new(e.kind(), e.to_string())))
    }
}

/// How writing one item went.
enum Wrote {
    Done(u64),
    /// Its original is on no device that answered.
    Missing,
    /// It could not be read (damaged: put aside and fetched again), or its address is no web address.
    Failed,
}

/// Write the original of entry `it` to `path` (through a [`create_part`] file;
/// fetched from another device if it is not here). `Err`: the export stops
/// (the drive is full or cannot be written).
fn write_original(s: &Session, it: &Item, path: &Path) -> Result<Wrote, String> {
    use std::io::Write;
    if is_address(it) {
        let Some(b) = shortcut(&it.url) else { return Ok(Wrote::Failed) };
        std::fs::write(path, &b).map_err(|e| write_error(path, &e))?;
        mark_from_internet(path);
        return Ok(Wrote::Done(b.len() as u64));
    }
    let src = s.original_source(&it.id);
    if s.ensure_original(&src, &|_| {}).is_err() {
        return Ok(Wrote::Missing);
    }
    let (tmp, f) = create_part(path).map_err(|e| write_error(path, &e))?;
    let mut w = Out { f: std::io::BufWriter::with_capacity(1 << 16, f), err: None };
    let r = s.copy_file_to(&it.id, "original", &mut w).and_then(|n| w.flush().map(|_| n).map_err(|e| e.to_string()));
    let err = w.err.take();
    drop(w);
    match (r, err) {
        (Ok(n), None) => {
            // Before the rename: the file is never at its name without the mark.
            mark_from_internet(&tmp);
            std::fs::rename(&tmp, path).map_err(|e| write_error(path, &e))?;
            Ok(Wrote::Done(n))
        }
        (_, Some(e)) => {
            let _ = std::fs::remove_file(&tmp);
            Err(write_error(path, &e))
        }
        (Err(_), None) => {
            let _ = std::fs::remove_file(&tmp);
            Ok(Wrote::Failed)
        }
    }
}

fn set_time(path: &Path, ms: i64) {
    if ms <= 0 {
        return;
    }
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(ms as u64));
    }
}

// ---------------------------------------------------------------- E2: a plain folder

/// The folder tree as relative paths of sanitized names (siblings with the
/// same name get " (2)", …), parents before children.
fn folder_paths(folders: &[Folder]) -> BTreeMap<String, PathBuf> {
    let ids: BTreeSet<&str> = folders.iter().map(|f| f.id.as_str()).collect();
    let mut out: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    // Breadth first from the top (a parent outside the set puts a folder at the top).
    let mut level: Vec<&Folder> = folders.iter().filter(|f| f.parent.as_deref().is_none_or(|p| !ids.contains(p))).collect();
    let mut guard = 0;
    while !level.is_empty() && guard < 256 {
        guard += 1;
        let mut sorted = level.clone();
        sorted.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        for f in &sorted {
            let base = f.parent.as_ref().and_then(|p| out.get(p)).cloned().unwrap_or_default();
            let name = file_name(&f.name);
            let mut i = 1;
            let p = loop {
                let n = if i == 1 { name.clone() } else { format!("{name} ({i})") };
                let p = base.join(&n);
                if taken.insert(p.to_string_lossy().to_lowercase()) {
                    break p;
                }
                i += 1;
            };
            out.insert(f.id.clone(), p);
        }
        level = folders.iter().filter(|f| !out.contains_key(&f.id) && f.parent.as_ref().is_some_and(|p| out.contains_key(p))).collect();
    }
    out
}

fn folder(s: &Session, dir: &Path, cancel: &AtomicBool, progress: &dyn Fn(&ExportProgress)) -> Res<ExportOutcome> {
    let p = plan(s);
    let name = file_name(&s.library().name);
    let part = Part::new(free_target(dir, if name == "file" { "Gleanash" } else { &name }, ""));
    let root = part.part.clone();
    std::fs::create_dir(&root).map_err(|e| write_error(dir, &e))?;
    let paths = folder_paths(&p.folders);
    for rel in paths.values() {
        std::fs::create_dir_all(root.join(rel)).map_err(|e| write_error(dir, &e))?;
    }
    let known: BTreeSet<&str> = paths.keys().map(|k| k.as_str()).collect();
    let items: Vec<&Item> = p.items.iter().filter(|it| !it.deleted && it.clip.is_none() && it.board.is_none()).collect();
    let mut out = ExportOutcome {
        skipped_locked: p.closed,
        skipped_clips: p.items.iter().filter(|it| !it.deleted && it.clip.is_some()).count(),
        skipped_boards: p.items.iter().filter(|it| !it.deleted && it.board.is_some()).count(),
        unlocked: p.unlocked.clone(),
        ..Default::default()
    };
    for (i, it) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        progress(&ExportProgress { phase: "items", done: i, total: items.len(), bytes: out.bytes });
        let fname = if is_address(it) { format!("{}.url", it.name) } else { crate::demo::safe_file_name(&it.full_name()) };
        let dirs: Vec<PathBuf> = {
            let f = item_folders(it, &known);
            if f.is_empty() {
                vec![root.clone()]
            } else {
                f.iter().map(|f| root.join(&paths[f])).collect()
            }
        };
        let first = crate::backend::unique_path(&dirs[0], &fname);
        match write_original(s, it, &first) {
            Ok(Wrote::Done(n)) => {
                set_time(&first, it.added);
                out.items += 1;
                out.files += 1;
                out.bytes += n;
                // The other folders get a copy (a re-import merges them back: §3).
                for d in &dirs[1..] {
                    let p = crate::backend::unique_path(d, &fname);
                    std::fs::copy(&first, &p).map_err(|e| write_error(dir, &e))?;
                    set_time(&p, it.added);
                    out.files += 1;
                    out.bytes += n;
                }
            }
            Ok(Wrote::Missing) => out.skipped_missing += 1,
            Ok(Wrote::Failed) => out.failed += 1,
            Err(e) => {
                out.stopped = e;
                break;
            }
        }
    }
    if out.cancelled || !out.stopped.is_empty() {
        return Ok(out); // `part` goes with what was written
    }
    out.path = part.keep()?.to_string_lossy().into_owned();
    Ok(out)
}

// ---------------------------------------------------------------- E1: an Eagle library

/// An Eagle-style id (13 upper-case letters and digits) for a Gleanash id:
/// the same on every export of the same library.
pub fn eagle_id(kind: &str, id: &str) -> String {
    use sha2::Digest;
    const A: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let h = sha2::Sha256::digest(format!("gleanash-eagle:{kind}:{id}").as_bytes());
    h.iter().take(13).map(|b| A[*b as usize % A.len()] as char).collect()
}

/// A preview as the PNG Eagle keeps next to the original.
fn png_of(bytes: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(bytes).ok()?;
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

fn write_json(p: &Path, v: &Value) -> Res<()> {
    std::fs::write(p, serde_json::to_vec(v).unwrap_or_default()).map_err(|e| write_error(p, &e))
}

fn eagle(s: &Session, dir: &Path, o: &ExportOptions, cancel: &AtomicBool, progress: &dyn Fn(&ExportProgress)) -> Res<ExportOutcome> {
    let p = plan(s);
    let lib_name = s.library().name;
    let base = file_name(&lib_name);
    let part = Part::new(free_target(dir, if base == "file" { "Gleanash" } else { &base }, ".library"));
    let root = part.part.clone();
    std::fs::create_dir(&root).map_err(|e| write_error(dir, &e))?;
    for d in ["images", "backup"] {
        std::fs::create_dir_all(root.join(d)).map_err(|e| write_error(dir, &e))?;
    }
    // Folders: the tree with Eagle ids.
    let known: BTreeSet<&str> = p.folders.iter().map(|f| f.id.as_str()).collect();
    fn node(f: &Folder, all: &[Folder], depth: usize) -> Value {
        let children: Vec<Value> = if depth > 64 { vec![] } else { all.iter().filter(|c| c.parent.as_deref() == Some(f.id.as_str())).map(|c| node(c, all, depth + 1)).collect() };
        json!({"id": eagle_id("folder", &f.id), "name": f.name, "description": "", "children": children, "modificationTime": f.created, "tags": [], "password": "", "passwordTips": ""})
    }
    let tops: Vec<Value> = p.folders.iter().filter(|f| f.parent.as_deref().is_none_or(|x| !known.contains(x))).map(|f| node(f, &p.folders, 0)).collect();
    let written = |it: &&Item| !it.deleted || o.include_deleted;
    let items: Vec<&Item> = p.items.iter().filter(written).filter(|it| it.clip.is_none() && it.board.is_none()).collect();
    let mut out = ExportOutcome {
        skipped_locked: p.closed,
        skipped_clips: p.items.iter().filter(written).filter(|it| it.clip.is_some()).count(),
        skipped_boards: p.items.iter().filter(written).filter(|it| it.board.is_some()).count(),
        unlocked: p.unlocked.clone(),
        ..Default::default()
    };
    let mut mtimes = serde_json::Map::new();
    let mut tags: BTreeSet<String> = BTreeSet::new();
    for (i, it) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        progress(&ExportProgress { phase: "items", done: i, total: items.len(), bytes: out.bytes });
        let eid = eagle_id("item", &it.id);
        let info = root.join("images").join(format!("{eid}.info"));
        std::fs::create_dir_all(&info).map_err(|e| write_error(dir, &e))?;
        let want = if is_address(it) { "url" } else { plain_ext(&it.ext) };
        let name = if it.name.trim().is_empty() { "file".to_string() } else { it.name.clone() };
        let joined = if want.is_empty() { file_name(&name) } else { format!("{}.{want}", file_name(&name)) };
        let fname = if is_address(it) { file_name(&joined) } else { crate::demo::safe_file_name(&joined) };
        // A shell extension got `.txt` after it: Eagle looks for `<name>.<ext>`, so both say so.
        let defused = !is_address(it) && fname != file_name(&joined);
        let ext = if defused { "txt" } else { want };
        let stem = fname.strip_suffix(&format!(".{ext}")).unwrap_or(&fname).to_string();
        let name = if defused { stem.clone() } else { name };
        let orig = info.join(&fname);
        // `safe_name` leaves no separator: checked all the same before anything is written.
        let wrote = if orig.parent() == Some(info.as_path()) { write_original(s, it, &orig) } else { Ok(Wrote::Failed) };
        let n = match wrote {
            Ok(Wrote::Done(n)) => n,
            Ok(w) => {
                if matches!(w, Wrote::Missing) {
                    out.skipped_missing += 1;
                } else {
                    out.failed += 1;
                }
                remove_all(&info);
                continue;
            }
            Err(e) => {
                out.stopped = e;
                break;
            }
        };
        let thumb = if it.has_thumb { s.read_file(&it.id, "thumb").ok().and_then(|b| png_of(&b)) } else { None };
        if let Some(t) = &thumb {
            std::fs::write(info.join(format!("{stem}_thumbnail.png")), t).map_err(|e| write_error(dir, &e))?;
        }
        // The recorded share of each colour; an item without them splits evenly.
        let shares = crate::listing::recorded_shares(&it.palette, &it.palette_w);
        let even = (100 / it.palette.len().max(1)) as u8;
        let palettes: Vec<Value> = it.palette.iter().enumerate().map(|(i, c)| json!({"color": c, "ratio": shares.map_or(even, |w| w[i])})).collect();
        let modified = if it.modified > 0 { it.modified } else { it.added };
        tags.extend(it.tags.iter().cloned());
        let meta = json!({
            "id": eid, "name": name, "size": n, "btime": it.added, "mtime": modified, "ext": ext,
            "tags": it.tags, "folders": item_folders(it, &known).iter().map(|f| eagle_id("folder", f)).collect::<Vec<_>>(),
            "isDeleted": it.deleted, "url": it.url, "annotation": it.annotation, "modificationTime": modified,
            "lastModified": modified, "width": it.width, "height": it.height, "palettes": palettes, "star": it.star,
            "noThumbnail": thumb.is_none(),
        });
        write_json(&info.join("metadata.json"), &meta)?;
        mtimes.insert(eid, json!(modified));
        out.items += 1;
        out.files += 1;
        out.bytes += n;
    }
    if out.cancelled || !out.stopped.is_empty() {
        return Ok(out);
    }
    let now = gleanash_store::now_ms();
    mtimes.insert("all".into(), json!(out.items));
    write_json(&root.join("metadata.json"), &json!({"folders": tops, "smartFolders": [], "quickAccess": [], "tagsGroups": [], "modificationTime": now, "applicationVersion": "4.0.0"}))?;
    write_json(&root.join("tags.json"), &json!({"historyTags": tags, "starredTags": []}))?;
    write_json(&root.join("mtime.json"), &Value::Object(mtimes))?;
    write_json(&root.join("saved-filters.json"), &json!([]))?;
    write_json(&root.join("actions.json"), &json!([]))?;
    out.path = part.keep()?.to_string_lossy().into_owned();
    Ok(out)
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
