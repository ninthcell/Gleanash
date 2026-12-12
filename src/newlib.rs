//! A new library made from a backup or from the library that is open
//!
//! The one way to take a backup (or any library) into a library of its own: there is no way to
//! open a backup as the same library on a new device. A new library has a new identity (this PC is its
//! root), a new library id bound to it, a new library key DK and a new password bundle. The old
//! library's devices stay in the old room and cannot enter the new one: its secrets differ.
//!
//! What is carried over, from a [`Source`]:
//! - the documents (items, folders, lock settings), merged and plain, sealed under the new DK. Their
//!   field stamps and their ids are kept: a new library has no dots, so nothing collides with U1, and the
//!   `aad` of an original and of a preview is the id, so no file is sealed again;
//! - the items of a locked folder as the sealed bytes they are (with the lock setting of the folder),
//!   still locked and still opened by the folder's password;
//! - the originals (verified with the file key the document holds, so a replaced one takes the copy
//!   a backup covered) and the previews, copied.
//!
//! Not carried: devices and members, dots and vectors, the log, "recently deleted", the sync
//! settings, and of a locked item that had unmerged concurrent versions all but the last one (their
//! plaintext is behind the folder's password).
//!
//! The folder carries `building.json` from before anything else is written until the last step
//! ([`gleanash_store::Store::create_building`]), so a stop at any point leaves a folder that is no
//! library. A failure or a cancel takes back what was written.

use crate::archive::{self, Unlocked};
use crate::backup::{self, Docs, DumpDoc};
use crate::crypto::{self, Key, Keys};
use crate::i18n::tr;
use crate::session::{store_err_pub, Res, Session};
use gleanash_core::merge::{kind, FileInfo, ItemDoc};
use gleanash_core::Op;
use gleanash_fileseal::PrefixVerifier;
use gleanash_store::backup::Previews;
use gleanash_store::{original_path, BlobKind};
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Documents committed together (and files copied between two commits).
const BATCH: usize = 500;

/// Where the files of a source are.
enum Files {
    /// A backup folder (either format) or any folder with `files/` and a preview pack.
    Folder { dir: PathBuf, previews: Option<Previews> },
    /// The library that is open: its store.
    Live(Arc<Session>),
    /// An archive of E3a or E3b, read in one pass (`archive::Stream`).
    Archive(ArchiveFiles),
}

/// The files of an archive of E3a or E3b.
struct ArchiveFiles {
    stream: Mutex<archive::Stream>,
    /// E3b: the originals are unsealed (they are sealed here under new file keys).
    plain: bool,
    path: PathBuf,
}

/// What a new library is made from.
pub struct Source {
    pub name: String,
    /// Items, folders and lock settings, sorted by kind and id.
    pub docs: Vec<DumpDoc>,
    /// Records that could not be opened with the keys held (not in `docs`).
    pub skipped: u64,
    /// A backup's generation (its day) and the time it was taken (ms); empty and 0 for a library.
    pub gen: String,
    pub at: u64,
    files: Files,
    /// What the files depend on while the source is used (the first archive format's temp copy).
    #[allow(dead_code)]
    keep: Option<Box<dyn std::any::Any + Send>>,
}

/// What a source holds and what of it can be carried, before anything is made.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Probe {
    pub name: String,
    pub items: usize,
    pub folders: usize,
    /// Items of locked folders (carried as sealed bytes).
    pub locked_items: usize,
    /// Items that have an original (a picture, a video, a file), among `items` not counting the locked ones.
    pub originals: usize,
    /// ... of which the source has the file.
    pub originals_here: usize,
    /// ... of which it has not: on a library, the originals only other devices hold (they are not
    /// carried; ask them to sync first); in a backup, those the backup never received.
    pub originals_missing: usize,
    /// The size of the originals found, before sealing (about what the folder will take).
    pub bytes: u64,
    /// Records that could not be opened (left out).
    pub skipped: u64,
    pub gen: String,
    pub at: u64,
}

/// What a backup folder holds, as far as a person choosing the copy to make a new library from needs to see
/// it (`backup_probe`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BackupProbe {
    /// The library the backup belongs to ("" for a backup of the old format: it names none).
    pub lib: String,
    pub name: String,
    /// The dated copies, newest first (none for the old format).
    pub gens: Vec<backup::GenView>,
    /// The old format: a copy of a library folder, without dated copies.
    pub legacy: bool,
    /// The day the password opened (the newest one it opens; "" for the old format): the copy to start from.
    pub opened: String,
    /// What the copy of `opened` (or the old copy) holds.
    pub probe: Probe,
}

/// Open the backup folder `dir` with `password` and say what is in it, writing nothing. `open`: the library
/// that is open, if any (as in [`Source::from_backup`]). A wrong password is the error "비밀번호가 틀렸습니다".
pub fn probe_backup(open: Option<&Arc<Session>>, dir: &Path, password: &str) -> Res<BackupProbe> {
    let src = Source::from_backup(open, dir, None, password)?;
    let mf = gleanash_store::backup::manifest(dir).filter(|m| m.fmt >= gleanash_store::backup::FORMAT);
    let legacy = src.gen.is_empty();
    let gens = mf.as_ref().map(|m| backup::generation_views(dir, m)).unwrap_or_default();
    Ok(BackupProbe { lib: mf.map(|m| m.lib).unwrap_or_default(), name: src.name.clone(), gens, legacy, opened: src.gen.clone(), probe: src.probe() })
}

/// What was made.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Made {
    pub name: String,
    pub items: usize,
    pub folders: usize,
    pub originals: usize,
    pub originals_missing: usize,
    pub previews: usize,
    pub skipped: u64,
    /// Versions of locked items left out (concurrent versions: only the last is carried).
    pub dropped_versions: usize,
}

/// A step of the work, for the progress shown: the phase, the documents done and all.
pub type Progress<'a> = &'a (dyn Fn(&str, usize, usize) + Sync);

fn has_original(f: &FileInfo) -> bool {
    !f.fk.is_empty() && f.clip.is_none() && !f.link && f.board.is_none()
}

fn item_doc(d: &DumpDoc) -> Option<ItemDoc> {
    (d.kind == kind::ITEM).then_some(())?;
    serde_json::from_value(d.doc.clone()?).ok()
}

fn fk_key(fk: &str) -> Option<Key> {
    crypto::key_from(&crypto::b64d(fk)?)
}

impl Source {
    /// A backup folder: of the new format (the generation of `day`, the newest that `password` opens
    /// when none is named) or of the old one (a copy of a library folder: opened with the library's
    /// password; it has no generations).
    ///
    /// `open`: the library that is open, if any. A backup of that very library opens with what it knows (the
    /// library's backup key, the manifest's seals: [`Session::open_backup_generation`]) before the password;
    /// without it (a new library is made with none open, or from another library's backup) only the password
    /// opens a generation.
    ///
    /// A folder that holds the old format's files beside its generations (no password has wrapped the key of
    /// a generation yet, so the backup went on refreshing them) is read by the old way when no generation
    /// opens and no day was asked for: the library's password opens it.
    pub fn from_backup(open: Option<&Arc<Session>>, dir: &Path, day: Option<&str>, password: &str) -> Res<Source> {
        let has_old = dir.join("library.json").exists() && dir.join("keys.json").exists();
        if gleanash_store::backup::is_new_format(dir) {
            let asked = day.is_some_and(|d| !d.is_empty());
            return match Source::from_generation(open, dir, day, password) {
                Err(_) if has_old && !asked => Source::from_old_backup(dir, password),
                r => r,
            };
        }
        if has_old {
            return Source::from_old_backup(dir, password);
        }
        Err(tr("이 폴더는 백업이 아닙니다").into())
    }

    fn from_generation(open: Option<&Arc<Session>>, dir: &Path, day: Option<&str>, password: &str) -> Res<Source> {
        let mf = gleanash_store::backup::manifest(dir).ok_or_else(|| tr("이 폴더는 백업이 아닙니다").to_string())?;
        let known = open.filter(|s| s.lib_id() == mf.lib);
        let days: Vec<String> = match day.filter(|d| !d.is_empty()) {
            Some(d) => vec![d.to_string()],
            None => backup::generations(dir).into_iter().map(|g| g.0).collect(),
        };
        if days.is_empty() {
            return Err(tr("백업에 날짜별 사본이 없습니다").into());
        }
        let mut last = String::new();
        for d in &days {
            let r = match known {
                Some(s) => s.open_backup_generation(dir, d, Some(password)),
                None => backup::open_generation_with_password(dir, d, password),
            };
            match r {
                Ok(dump) => {
                    let skipped = mf.gens.get(d).map(|g| g.skipped).unwrap_or(0);
                    return Ok(Source { name: dump.name, docs: dump.docs, skipped, gen: d.clone(), at: dump.at, files: Files::Folder { dir: dir.to_path_buf(), previews: Previews::open(dir) }, keep: None });
                }
                Err(e) => last = e,
            }
        }
        // The password opens no key of this folder (the same answer as a generation whose key it does not open).
        Err(if known.is_none() && backup::backup_keys(dir, password).is_empty() { tr("비밀번호가 틀렸습니다").to_string() } else { last })
    }

    /// A backup of the old format: the folder is a library folder (`library.json`, `keys.json`), opened
    /// for reading only with the library's password. Nothing is written into it.
    fn from_old_backup(dir: &Path, password: &str) -> Res<Source> {
        let store = gleanash_store::Store::open_read_only(dir, gleanash_store::Options { background: false, ..Default::default() }).map_err(store_err_pub)?;
        if !gleanash_core::member::is_current_lib(&store.lib_id()) {
            return Err(tr("이전 형식의 스크랩북이라 이 판에서는 열 수 없습니다. 새 스크랩북을 만들고 기기를 다시 연결해 주세요").into());
        }
        let bundle = store.keys().map_err(store_err_pub)?;
        let ring = crate::member::open_with_password(password, &store.lib_id(), &bundle, &crate::member::KeyRing::load(dir))?;
        let keys = Keys { dk: *ring.last().ok_or("no key")?, ring, ..Default::default() };
        let recs: Vec<gleanash_core::Record> = store.with(|rep| rep.records().filter(|r| r.is_live()).cloned().collect());
        drop(store);
        let Docs { docs, name, skipped, .. } = backup::docs_of(&keys, recs.iter());
        Ok(Source { name, docs, skipped, gen: String::new(), at: 0, files: Files::Folder { dir: dir.to_path_buf(), previews: Previews::open(dir) }, keep: None })
    }

    /// The library that is open, as it is now. A change made in it while the new library is made is
    /// not in the new one.
    pub fn from_session(s: &Arc<Session>) -> Res<Source> {
        let keys = s.keys();
        let recs: Vec<gleanash_core::Record> = s.store().with(|rep| rep.records().filter(|r| r.is_live()).cloned().collect());
        let Docs { docs, name, skipped, .. } = backup::docs_of(&keys, recs.iter());
        Ok(Source { name, docs, skipped, gen: String::new(), at: 0, files: Files::Live(s.clone()), keep: None })
    }

    /// An archive file: E3a with its archive password, E3b with none, the first
    /// format with the library's password. It carries no room key: what is made of it is a new library.
    pub fn from_archive(path: &Path, password: &str) -> Res<Source> {
        let a = archive::read_head(path)?;
        let u = a.unlock(password)?;
        Source::from_archive_file(&a, &u)
    }

    /// [`Source::from_archive`] for an archive whose head was read and which `u` opens.
    ///
    /// E3a keeps the items' ids and their originals as they are (sealed under the file keys their documents
    /// hold). E3b keeps the ids and seals each original under a new file key; its previews are made again.
    /// The first format is opened as the library it holds and read as one.
    pub(crate) fn from_archive_file(a: &archive::Archive, u: &Unlocked) -> Res<Source> {
        if let Unlocked::Legacy(ring, ak) = u {
            let never = AtomicBool::new(false);
            let c = archive::Copy::legacy(a, ring.clone(), ak, &never, &|_, _| {})?.ok_or_else(cancelled)?;
            let mut src = Source::from_session(c.session())?;
            src.keep = Some(Box::new(c));
            return Ok(src);
        }
        let (dump, stream) = archive::open_dump(a, u)?;
        let plain = stream.plain;
        let mut docs = dump.docs;
        // The items in the order of their files' names: the archive is read in one pass.
        docs.sort_by_cached_key(|d| (d.kind.clone(), if d.kind == kind::ITEM { gleanash_store::backup::original_name(&d.id) } else { d.id.clone() }));
        Ok(Source { name: dump.name, docs, skipped: 0, gen: String::new(), at: dump.at, files: Files::Archive(ArchiveFiles { stream: Mutex::new(stream), plain, path: a.path().to_path_buf() }), keep: None })
    }

    fn dir(&self) -> PathBuf {
        match &self.files {
            Files::Folder { dir, .. } => dir.clone(),
            Files::Live(s) => s.dir(),
            Files::Archive(a) => a.path.clone(),
        }
    }

    /// The files that may hold the original of `id`, best first: the one the source has, and in a
    /// backup the copies it covered (`.old`, newest first).
    fn original_candidates(&self, id: &str) -> Vec<PathBuf> {
        match &self.files {
            Files::Folder { dir, .. } => {
                let mut v = vec![original_path(dir, id)];
                v.extend(gleanash_store::backup::old_copies(dir, id).into_iter().map(|c| c.1));
                v
            }
            Files::Live(s) => vec![original_path(&s.dir(), id)],
            Files::Archive(_) => vec![],
        }
    }

    fn preview(&self, id: &str) -> Option<Vec<u8>> {
        match &self.files {
            Files::Folder { previews, .. } => previews.as_ref()?.get(id),
            Files::Live(s) => s.store().read_blob(id, BlobKind::Thumb, 0, usize::MAX).ok(),
            Files::Archive(a) => lock(&a.stream).preview(id),
        }
    }

    fn original_present(&self, id: &str) -> bool {
        match &self.files {
            Files::Live(s) => s.store().has_blob(id, BlobKind::Original),
            // An archive is read in one pass: what it holds is known when its files are read.
            Files::Archive(_) => true,
            Files::Folder { .. } => self.original_candidates(id).iter().any(|p| p.exists()),
        }
    }

    /// What this source holds.
    pub fn probe(&self) -> Probe {
        let mut p = Probe { name: self.name.clone(), skipped: self.skipped, gen: self.gen.clone(), at: self.at, ..Default::default() };
        for d in &self.docs {
            match d.kind.as_str() {
                kind::FOLDER => p.folders += 1,
                kind::ITEM if !d.sealed.is_empty() => {
                    p.items += 1;
                    p.locked_items += 1;
                }
                kind::ITEM => {
                    p.items += 1;
                    let Some(doc) = item_doc(d) else { continue };
                    if has_original(&doc.file) {
                        p.originals += 1;
                        if self.original_present(&d.id) {
                            p.originals_here += 1;
                            p.bytes += doc.file.size;
                        } else {
                            p.originals_missing += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        p
    }

    /// Copy the original of `id` into the new library's store, if the source has one that opens with
    /// `fk` (`None`: a locked item, whose key is not known: the file as it is). Ok(false): none.
    fn copy_original(&self, to: &Session, id: &str, fk: Option<&Key>) -> Res<bool> {
        if let Files::Archive(a) = &self.files {
            // E3a (and the sealed files of a closed locked folder in E3b): the file as it is, verified.
            let got = lock(&a.stream).original(id, |_, r| {
                let mut c = Checked { inner: r, v: fk.map(|k| PrefixVerifier::new(k, &crypto::file_aad(id, "original"))) };
                to.store().put_original(id, &mut c)
            })?;
            return match got {
                None => Ok(false),
                Some(Ok(_)) => Ok(true),
                // Not the file this document names: left out, as a replaced one in a backup.
                Some(Err(e)) if e.kind() == std::io::ErrorKind::InvalidData && fk.is_some() => Ok(false),
                Some(Err(e)) if gleanash_store::space::is_full(&e) => Err(crate::safety::full_text(&gleanash_store::Full::at(&to.dir(), "original", 0), false)),
                Some(Err(e)) => Err(e.to_string()),
            };
        }
        for path in self.original_candidates(id) {
            let f = match std::fs::File::open(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.to_string()),
            };
            let mut r = Checked { inner: f, v: fk.map(|k| PrefixVerifier::new(k, &crypto::file_aad(id, "original"))) };
            match to.store().put_original(id, &mut r) {
                Ok(_) => return Ok(true),
                // Not the file this document names (replaced since): the next copy.
                Err(e) if e.kind() == std::io::ErrorKind::InvalidData && fk.is_some() => continue,
                Err(e) if gleanash_store::space::is_full(&e) => return Err(crate::safety::full_text(&gleanash_store::Full::at(&to.dir(), "original", 0), false)),
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(false)
    }
}

/// A file read while it is checked against its file key: the read that reaches the end fails with
/// `InvalidData` when the file does not open with the key.
struct Checked<R: Read> {
    inner: R,
    v: Option<PrefixVerifier>,
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        let bad = |e: gleanash_fileseal::Error| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string());
        if n > 0 {
            if let Some(v) = &mut self.v {
                v.feed(&buf[..n]).map_err(bad)?;
            }
        } else if let Some(v) = self.v.take() {
            v.finish().map_err(bad)?;
        }
        Ok(n)
    }
}

/// How a new library is made.
pub struct Make<'a> {
    pub dir: &'a Path,
    pub app: &'a Path,
    /// The new library's password.
    pub password: &'a str,
    pub cancel: &'a AtomicBool,
    pub progress: Progress<'a>,
}

/// A folder for a new library: missing or empty, and not in or over the source's folder.
pub fn check_target(dir: &Path, source: Option<&Path>) -> Res<()> {
    if dir.as_os_str().is_empty() {
        return Err(tr("스크랩북 폴더를 골라 주세요").into());
    }
    if dir.join(gleanash_store::BUILDING).exists() {
        return Err(tr("이 폴더에는 만들다 멈춘 새 스크랩북이 있습니다. 폴더를 비우고 다시 만드세요").into());
    }
    match std::fs::read_dir(dir) {
        Ok(mut rd) => {
            if rd.next().is_some() {
                return Err(tr("새 스크랩북 폴더는 비어 있어야 합니다").into());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    if let Some(src) = source {
        let canon = |p: &Path| {
            // The folder may not be there yet: its nearest existing parent, and the rest as written.
            let mut rest = vec![];
            let mut q = p.to_path_buf();
            loop {
                if let Ok(c) = std::fs::canonicalize(&q) {
                    return rest.iter().rev().fold(c, |a, x: &std::ffi::OsString| a.join(x));
                }
                match (q.file_name().map(|n| n.to_os_string()), q.parent().map(Path::to_path_buf)) {
                    (Some(n), Some(par)) => {
                        rest.push(n);
                        q = par;
                    }
                    _ => return p.to_path_buf(),
                }
            }
        };
        let (a, b) = (canon(dir), canon(src));
        if a.starts_with(&b) || b.starts_with(&a) {
            return Err(tr("새 스크랩북 폴더는 원래 폴더 안이나 위에 둘 수 없습니다").into());
        }
    }
    Ok(())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn cancelled() -> String {
    tr("취소했습니다").to_string()
}

/// Make the new library from `src` in `o.dir` and return it open. The password is checked and the
/// folder looked at before anything is written; a failure or a cancel leaves the folder as it was
/// (empty or missing).
pub fn create(src: &Source, o: &Make) -> Res<(Arc<Session>, Made)> {
    crate::open::check_new_password(o.password, o.password)?;
    check_target(o.dir, Some(&src.dir()))?;
    let existed = o.dir.exists();
    let name = if src.name.trim().is_empty() { tr("내 스크랩북").to_string() } else { src.name.clone() };
    let s = match Session::create_building(o.dir, o.app, &name, o.password) {
        Ok(s) => s,
        Err(e) => {
            clean(None, o.dir, existed);
            return Err(e);
        }
    };
    match fill(src, &s, o, name) {
        Ok(m) => Ok((s, m)),
        Err(e) => {
            clean(Some(s), o.dir, existed);
            Err(e)
        }
    }
}

/// Take back a library that was not finished: close it and empty its folder (remove it when it was
/// made for it). A stop that cannot do this leaves `building.json`, which says what the folder is.
fn clean(s: Option<Arc<Session>>, dir: &Path, existed: bool) {
    if let Some(s) = s {
        s.stop_sync();
        s.detach();
        let _ = s.store().shut();
    }
    for _ in 0..20 {
        let r = if existed {
            std::fs::read_dir(dir).map(|rd| rd.flatten().for_each(|e| {
                let p = e.path();
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }))
        } else {
            std::fs::remove_dir_all(dir)
        };
        if r.is_err() || !dir.exists() || std::fs::read_dir(dir).is_ok_and(|mut rd| rd.next().is_none()) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn put_op(dk: &Key, d: &DumpDoc, dropped: &mut usize) -> Option<Op> {
    if let Some(doc) = &d.doc {
        let bytes = serde_json::to_vec(doc).ok()?;
        return Some(Op::Put { id: d.id.clone(), kind: d.kind.clone(), v: crypto::seal_record(dk, &d.kind, &d.id, &bytes), k: None });
    }
    // A locked item: its sealed version, as it is. A put replaces what was there, so one of
    // concurrent versions can be carried (the last one).
    let last = d.sealed.last()?;
    *dropped += d.sealed.len() - 1;
    Some(Op::Put { id: d.id.clone(), kind: d.kind.clone(), v: last.v.clone(), k: last.k.clone() })
}

fn fill(src: &Source, s: &Arc<Session>, o: &Make, name: String) -> Res<Made> {
    let dk = s.dk();
    let mut made = Made { name, skipped: src.skipped, ..Default::default() };
    // Folders and lock settings first (small), then the items in batches, their files before their documents.
    let (meta, items): (Vec<&DumpDoc>, Vec<&DumpDoc>) = src.docs.iter().filter(|d| [kind::ITEM, kind::FOLDER, kind::VAULT].contains(&d.kind.as_str())).partition(|d| d.kind != kind::ITEM);
    made.folders = meta.iter().filter(|d| d.kind == kind::FOLDER).count();
    if o.cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    let mut dropped = 0;
    let ops: Vec<Op> = meta.iter().filter_map(|d| put_op(&dk, d, &mut dropped)).collect();
    commit(s, ops)?;
    let total = items.len();
    (o.progress)("items", 0, total);
    let mut done = 0;
    for batch in items.chunks(BATCH) {
        let mut ops = Vec::with_capacity(batch.len());
        for d in batch {
            if o.cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            let sealed_anew = copy_files(src, s, d, &mut made)?;
            ops.extend(put_op(&dk, sealed_anew.as_ref().unwrap_or(d), &mut dropped));
            made.items += 1;
        }
        commit(s, ops)?;
        done += batch.len();
        (o.progress)("items", done, total);
    }
    made.dropped_versions = dropped;
    // An archive is read to its end mark: a cut file, or an unsealed one that changed, is no source.
    if let Files::Archive(a) = &src.files {
        lock(&a.stream).finish()?;
    }
    s.refresh();
    s.store().flush_now().map_err(store_err_pub)?;
    s.finish_building()?;
    Ok(made)
}

fn commit(s: &Session, ops: Vec<Op>) -> Res<()> {
    if ops.is_empty() {
        return Ok(());
    }
    s.commit_with(|_| Ok::<_, String>(ops.clone())).map_err(store_err_pub)??;
    Ok(())
}

/// The original and the preview of one item, put into the new library before its document is. With an
/// unsealed source (E3b) the document comes back with the new file key.
fn copy_files(src: &Source, to: &Session, d: &DumpDoc, made: &mut Made) -> Res<Option<DumpDoc>> {
    if let Files::Archive(a) = &src.files {
        if a.plain && d.sealed.is_empty() {
            return copy_plain(a, to, d, made);
        }
    }
    let (fk, orig) = if d.sealed.is_empty() {
        let Some(doc) = item_doc(d) else { return Ok(None) };
        (fk_key(&doc.file.fk), has_original(&doc.file))
    } else {
        // A locked item: the key of its file is behind the folder's password; the files go as they are.
        (None, true)
    };
    if orig {
        if src.copy_original(to, &d.id, fk.as_ref())? {
            made.originals += 1;
        } else {
            made.originals_missing += 1;
        }
    }
    if fk.is_some() || !d.sealed.is_empty() {
        if let Some(bytes) = src.preview(&d.id) {
            to.store().put_preview(&d.id, &bytes).map_err(|e| e.to_string())?;
            made.previews += 1;
        }
    }
    Ok(None)
}

/// An item of a plain archive (E3b): the original, unsealed in the archive, sealed under a new file key (the
/// document's key is replaced) and its preview made again from it; the preview of a link item or a clip, which
/// has no original to make it from, is the one the archive carries. A preview that cannot be made is left out
/// (`has_thumb` off): the page makes a video's frame when the card is shown.
fn copy_plain(a: &ArchiveFiles, to: &Session, d: &DumpDoc, made: &mut Made) -> Res<Option<DumpDoc>> {
    let Some(mut doc) = item_doc(d) else { return Ok(None) };
    if doc.file.fk.is_empty() {
        return Ok(None);
    }
    let id = d.id.as_str();
    let fk: Key = crypto::random();
    doc.file.fk = crypto::b64e(&fk);
    let mut thumb = None;
    let mut sealed = false;
    if has_original(&doc.file) {
        let got = lock(&a.stream).original(id, |len, r| -> Res<(String, Option<crate::backend::MadePreview>)> {
            if len <= crate::session::session_files::INLINE_IMPORT {
                let mut bytes = Vec::with_capacity(len as usize);
                r.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                let made = crate::backend::make_preview(&bytes);
                let (_, ch) = to.seal_original_from(id, &fk, &mut &bytes[..])?;
                Ok((ch, made))
            } else {
                let (_, ch) = to.seal_original_from(id, &fk, r)?;
                Ok((ch, None))
            }
        })?;
        match got {
            Some(r) => {
                let (ch, made_preview) = r?;
                // What the archive holds is what the item was: the content hash its document names.
                if !doc.file.ch.is_empty() && doc.file.ch != ch {
                    let _ = to.store().drop_blob(id, BlobKind::Original);
                    return Err(tr("아카이브가 손상되었거나 끝까지 쓰이지 않았습니다").into());
                }
                sealed = true;
                thumb = made_preview;
                made.originals += 1;
            }
            None => made.originals_missing += 1,
        }
    }
    doc.file.has_thumb = false;
    if let Some(t) = thumb {
        if to.attach_preview(id, &mut doc.file, t) {
            made.previews += 1;
        }
    } else if !sealed && !has_original(&doc.file) {
        if let Some(p) = lock(&a.stream).preview(id) {
            to.store().put_preview(id, &crypto::seal_file(&fk, id, "thumb", &p)).map_err(|e| e.to_string())?;
            doc.file.has_thumb = true;
            made.previews += 1;
        }
    }
    Ok(Some(DumpDoc { doc: serde_json::to_value(&doc).ok(), ..d.clone() }))
}
