//! Backup of a live library folder:
//! the library's CONTENT in dated generations, made without stopping it. A
//! backup holds no room key and no store state: documents merged and opened
//! in memory from the frozen state, sealed under the backup key BK
//! ([`Store::backup_to`]); the originals and the preview pack as the library
//! holds them (sealed under each item's file key); an original a later backup
//! has to replace moves to `files/xx/<id>.<old mtime>.old` first. The part
//! that opens and seals documents is the caller's ([`DumpIn`], [`DumpOut`]):
//! the store never decrypts.
//!
//! ```text
//! <backup>/
//!   backup.json            manifest: lib, bk (password-wrapped BKs), gens, old, pinned, originals, gone, pack, idx
//!   gens/2026-12-11.bin    the document dump of a local day (sealed by the caller)
//!   files/xx/<id>.bin      originals, incremental
//!   files/xx/<id>.<ms>.old originals a later backup replaced
//!   thumbs.pack/.idx       previews, incremental
//! ```
//!
//! The steps of [`Store::backup_to`]: freeze (as below), build the dump in
//! memory and open it again (a dump that does not read back writes nothing),
//! copy originals and previews, write the manifest, write the generation
//! (temp + fsync + rename: never half), prune generations and covered
//! originals, write the manifest again, verify the file from disk. A folder
//! of the old format loses `keys.json`, `keyring.json`, `library.json`,
//! `journal.jsonl` and `graves.json` after the first backup that verified AND whose
//! key a password opens ([`BackupOptions::bk`] not empty). Until then (no password was
//! ever given for the key) the old format's copy is written beside the generation by every
//! backup, a new folder too: the password opens it, so a backup that opened with the
//! password before an update still does.
//!
//! A mass change pins: when a backup finds that more
//! than `max(1000, 20 %)` of the documents of the generation before it changed ([`BackupOptions::diff`]),
//! or moves more than 100 replaced originals aside, that generation is pinned for 90 days
//! (`backup.json` `pinned`). A pinned generation is kept by the retention rule, and so is every
//! `.old` it needs (they go only when older than the oldest generation held). A person pins and
//! releases with [`set_pinned`]. Each generation's entry in `gens` also holds [`KeySeal`], its
//! backup key under the library key of its epoch.
//!
//! # The old format (`backup_to_legacy`, kept while a backup of it is still refreshed)
//!
//! 1. Freeze (writer lock, a few ms): flush (every journal unit fsynced; a
//!    backup is refused when that fails), then read the snapshot and the
//!    journal's first `J` bytes, the preview pack's and index's lengths, and
//!    the list of originals. Nothing that changes them (compaction, sweep,
//!    pack rewrite) runs while the writer lock is held; commits may go on,
//!    beyond `J`.
//! 2. Copy, outside the lock: originals not yet in the backup (or replaced:
//!    size or time differ), each to a temp name, fsynced, renamed; the pack
//!    and index prefixes (only what is new when the backup's copy is a
//!    prefix of ours; else whole); `keys.json`, `keyring.json`,
//!    `graves.json`.
//! 3. Switch: the frozen state (snapshot + journal `[0, J)`, replayed in
//!    memory) is written to the backup as ONE new `library.json` (the same
//!    file a compaction writes) by temp + fsync + rename; then the backup's
//!    old journal goes (every unit in it is at most the new snapshot's `seq`,
//!    so a crash in between replays nothing of it). At every instant the
//!    backup opens as this or the previous backup.
//! 4. Verify: the backup opened read-only with the store code: its vector
//!    and checksum equal the frozen state's; every preview's checksum; every
//!    original's size; and (`check`) a sample or all originals opened with
//!    their file key by the caller.
//! 5. Originals the library no longer has stay in the backup for
//!    `grace_ms` (30 days) after the first backup that missed them
//!    (`backup.json` → `gone`): the backup covers accidental deletion too.
//!
//! Only sealed bytes are copied: the backup is as opaque as the library.
//! App data (device marker, identity keys, remembered keys) is not copied:
//! a restored copy continues under a new device id (U3) as a new member.
//!
//! A backup is read back by `newlib` (a new library from it), through [`manifest`], [`read_gen`],
//! [`old_copies`] and [`Previews`]; there is no restore into the same library as a new device.

use crate::disk::{self, SnapFile};
use crate::gens::{self, BkEntry, DumpDiff, DumpMeta, GenInfo, KeySeal};
use crate::{lock, now_ms, original_path, space, valid_id, Error, Full, Kept, Store};
use gleanash_core::Replica;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// `backup.json` in the backup folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub lib: String,
    /// The frozen state this backup holds.
    pub at: u64,
    pub digest: String,
    pub seq: u64,
    /// Originals copied: id → (length, modified ms of the library's file).
    pub originals: BTreeMap<String, (u64, u64)>,
    /// Originals the library no longer had, since when (ms).
    pub gone: BTreeMap<String, u64>,
    /// The pack and index this backup's copies are prefixes of: (length,
    /// FNV of their first 4 KiB) — a library pack rewritten since (at its
    /// open) does not match and is copied whole.
    pub pack: (u64, u32),
    pub idx: (u64, u32),
    /// The format: 0 the old one (a store folder), [`FORMAT`] content only.
    pub fmt: u32,
    /// Backup keys wrapped by a password, oldest first (never removed).
    pub bk: Vec<BkEntry>,
    /// Generations by local day (`YYYY-MM-DD`).
    pub gens: BTreeMap<String, GenInfo>,
    /// Originals that were replaced: file name (`<id>.<ms>.old`) → when it was moved aside (ms).
    pub old: BTreeMap<String, u64>,
    /// Pinned generations (day → until, ms; 0 = until a person unpins). Kept whatever their age.
    pub pinned: BTreeMap<String, u64>,
}

/// The manifest `fmt` of the content-only format.
pub const FORMAT: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    pub at: u64,
    pub dest: PathBuf,
    /// Originals copied now, already there, kept although the library no
    /// longer has them, removed after their grace.
    pub copied: usize,
    pub unchanged: usize,
    pub kept_deleted: usize,
    pub removed: usize,
    pub bytes: u64,
    /// Verification: the backup opens with the frozen vector and checksum.
    pub state_ok: bool,
    /// Originals and previews checked, and those that failed (ids).
    pub checked: usize,
    pub bad: Vec<String>,
    /// Live items whose original is in neither the library nor the backup.
    pub originals_missing: usize,
    /// The generation written (its day), the documents it holds, the records
    /// it could not open, and the generations removed by the retention rule.
    pub gen: String,
    pub docs: u64,
    pub skipped: u64,
    pub gens_removed: usize,
    /// Originals moved aside because they were replaced, and covered ones
    /// removed after the oldest generation that needed them.
    pub old_moved: usize,
    pub old_removed: usize,
    /// A mass change since the generation before this one: the
    /// day of the generation this backup pinned ("" = none), and the documents that changed (0 = not known).
    pub pinned: String,
    pub changed: u64,
    /// The old format's key and store files were removed (the first backup of
    /// the new format that verified, and whose key a password opens).
    pub legacy_removed: bool,
    /// The old format's files were written beside the generation, because no password opens this
    /// backup's key yet ([`BackupOptions::bk`] empty).
    pub legacy_written: bool,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.state_ok && self.bad.is_empty()
    }
}

/// How a backup runs.
pub struct BackupOptions<'a> {
    /// Originals to open with their key: `Some(n)` the newly copied ones and
    /// `n` more chosen at random, `None` all.
    pub sample: Option<usize>,
    /// Opens a copied original with its item's key: Good / Bad / Unknown
    /// (`None`: sizes only).
    pub check: Option<&'a (dyn Fn(&str, &[u8]) -> Option<bool> + Sync)>,
    pub grace_ms: u64,
    pub now: u64,
    /// Builds the dump of the frozen state, sealed (the caller holds the keys).
    /// Required by [`Store::backup_to`].
    pub dump: Option<&'a (dyn Fn(&DumpIn) -> Result<DumpOut, String> + Sync)>,
    /// Opens a sealed dump again: its document count and checksum. The backup
    /// is verified with it, before and after the file is written.
    pub open_dump: Option<&'a (dyn Fn(&[u8]) -> Option<DumpMeta> + Sync)>,
    /// Password-wrapped backup keys to add to the manifest (not already there).
    pub bk: Vec<BkEntry>,
    /// The local day of this backup, `YYYY-MM-DD` ("" = the UTC day of `now`).
    pub day: String,
    /// Compares the generation before this one (its sealed bytes) with the new dump (its sealed
    /// bytes): how many documents changed or were lost, of how many. None (it does not open, or
    /// no function): the documents say nothing of a mass change. See [`gens::mass_change`].
    pub diff: Option<&'a (dyn Fn(&[u8], &[u8]) -> Option<DumpDiff> + Sync)>,
    /// The backup key of this generation under the library key of its epoch, kept in the manifest.
    pub seal: Option<KeySeal>,
}

impl Default for BackupOptions<'_> {
    fn default() -> Self {
        BackupOptions { sample: Some(64), check: None, grace_ms: 30 * 24 * 3600 * 1000, now: 0, dump: None, open_dump: None, bk: vec![], day: String::new(), diff: None, seal: None }
    }
}

/// What a dump is built from: the frozen state (a replica as of the freeze,
/// and "recently deleted" as of it).
pub struct DumpIn<'a> {
    pub lib: &'a str,
    pub rep: &'a Replica,
    pub kept: &'a [Kept],
    pub now: u64,
}

/// A sealed dump and what it holds.
pub struct DumpOut {
    pub sealed: Vec<u8>,
    /// Documents in it, and records that could not be opened (left out).
    pub docs: u64,
    pub skipped: u64,
    /// The checksum of what it holds.
    pub sum: String,
}

fn fnv4k(p: &Path, len: u64) -> u32 {
    let mut b = vec![0u8; len.min(4096) as usize];
    if let Ok(mut f) = File::open(p) {
        let _ = f.read_exact(&mut b);
    }
    b.iter().fold(0x811c_9dc5u32, |h, x| (h ^ *x as u32).wrapping_mul(0x0100_0193))
}

fn mtime_ms(p: &Path) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

fn full_or(dest: &Path, what: &str, need: u64, e: std::io::Error) -> Error {
    if space::is_full(&e) {
        Error::Full(Full::at(dest, what, need))
    } else {
        e.into()
    }
}

/// Copy `len` bytes of `src` from `from` to the end of `dst` (temp-free:
/// the file is only appended to; the manifest says how much counts).
fn append_range(src: &Path, from: u64, len: u64, dst: &Path) -> std::io::Result<u64> {
    let mut i = File::open(src)?;
    i.seek(SeekFrom::Start(from))?;
    let mut o = OpenOptions::new().create(true).append(true).open(dst)?;
    let mut left = len;
    let mut buf = vec![0u8; 1 << 20];
    while left > 0 {
        let k = left.min(buf.len() as u64) as usize;
        let n = i.read(&mut buf[..k])?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        space::write_all(&mut o, dst, &buf[..n])?;
        left -= n as u64;
    }
    o.sync_all()?;
    Ok(len)
}

/// Copy a whole file (or its first `len` bytes) to `dst` atomically.
fn copy_atomic(src: &Path, len: Option<u64>, dst: &Path) -> std::io::Result<u64> {
    let tmp = dst.with_extension("bk-tmp");
    let r = (|| {
        let _ = std::fs::remove_file(&tmp);
        let n = len.unwrap_or(std::fs::metadata(src)?.len());
        append_range(src, 0, n, &tmp)?;
        disk::rename(&tmp, dst)?;
        Ok(n)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// What was frozen.
struct Frozen {
    snap: Vec<u8>,
    journal: Vec<u8>,
    pack_len: u64,
    idx_len: u64,
    originals: BTreeSet<String>,
}

/// Make the pair a backup can be cut between (`library.json` new, the old
/// journal still there) final: nothing to do (the journal's units are
/// skipped); the old journal is removed by the next backup or open.
fn write_snapshot(dest: &Path, sf: &SnapFile) -> Result<(), Error> {
    let bytes = serde_json::to_vec(sf).map_err(std::io::Error::other)?;
    disk::write_atomic(dest, "library.json", &bytes, false, true).map_err(|e| full_or(dest, "backup", bytes.len() as u64, e))?;
    match std::fs::remove_file(dest.join("journal.jsonl")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    disk::sync_dir(dest);
    Ok(())
}

impl Store {
    /// The old backup: a copy of the store folder (`library.json`, the keys).
    /// Kept for the tests of the old restore 
    #[doc(hidden)]
    pub fn backup_to_legacy(&self, dest: &Path, o: &BackupOptions) -> Result<Report, Error> {
        let now = if o.now > 0 { o.now } else { now_ms() };
        let dir = self.dir().to_path_buf();
        if !dest.parent().is_some_and(|p| p.exists()) && !dest.exists() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("the backup drive or folder is not there: {}", dest.display())).into());
        }
        let existed = dest.exists();
        std::fs::create_dir_all(dest)?;
        if dest.canonicalize().ok().is_some_and(|d| dir.canonicalize().is_ok_and(|s| d.starts_with(&s) || s.starts_with(&d))) {
            if !existed {
                let _ = std::fs::remove_dir(dest);
            }
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the backup folder must be outside the library folder").into());
        }
        let mut mf = manifest(dest).unwrap_or_default();
        let lib = self.lib_id();
        if dest.join("library.json").exists() && mf.lib != lib {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "that folder holds something else (another library or not a backup)").into());
        }
        // 1. Freeze.
        let fr = self.freeze()?;
        let loaded = crate::load_bytes(fr.snap, fr.journal, &self.inner.opts)?;
        let (digest, vector) = (loaded.rep.digest(), loaded.rep.vector().clone());
        let live_items: BTreeSet<String> = loaded.rep.records().filter(|r| r.kind == crate::ITEM && r.is_live()).map(|r| r.id.clone()).collect();
        let mut rep = Report { at: now, dest: dest.to_path_buf(), ..Default::default() };
        // 2. Copy. Originals first (the snapshot refers to them).
        let mut fresh = vec![];
        for id in &fr.originals {
            let src = original_path(&dir, id);
            let (len, mt) = match std::fs::metadata(&src) {
                Ok(m) => (m.len(), mtime_ms(&src)),
                Err(_) => continue, // swept meanwhile: its record is dead past its grace
            };
            let dst = original_path(dest, id);
            if mf.originals.get(id) == Some(&(len, mt)) && std::fs::metadata(&dst).is_ok_and(|m| m.len() == len) {
                rep.unchanged += 1;
                continue;
            }
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p)?;
            }
            match copy_atomic(&src, None, &dst) {
                Ok(n) => {
                    rep.bytes += n;
                    rep.copied += 1;
                    mf.originals.insert(id.clone(), (len, mt));
                    fresh.push(id.clone());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(full_or(dest, "backup", len, e)),
            }
        }
        // Originals the library no longer has: kept for the grace period.
        for id in mf.originals.keys().cloned().collect::<Vec<_>>() {
            if fr.originals.contains(&id) {
                mf.gone.remove(&id);
                continue;
            }
            let since = *mf.gone.entry(id.clone()).or_insert(now);
            if now.saturating_sub(since) >= o.grace_ms {
                let _ = std::fs::remove_file(original_path(dest, &id));
                mf.originals.remove(&id);
                mf.gone.remove(&id);
                rep.removed += 1;
            } else {
                rep.kept_deleted += 1;
            }
        }
        // Previews: the pack and index prefixes.
        let (pp, ip) = (dir.join("thumbs.pack"), dir.join("thumbs.idx"));
        let (bp, bi) = (dest.join("thumbs.pack"), dest.join("thumbs.idx"));
        let pack_id = (fr.pack_len, fnv4k(&pp, fr.pack_len));
        let prefix = |have: (u64, u32), path: &Path, len: u64, src: &Path| have.0 <= len && std::fs::metadata(path).is_ok_and(|m| m.len() == have.0) && have.1 == fnv4k(src, have.0) && have.0 > 0;
        if prefix(mf.pack, &bp, fr.pack_len, &pp) && prefix(mf.idx, &bi, fr.idx_len, &ip) {
            rep.bytes += append_range(&pp, mf.pack.0, fr.pack_len - mf.pack.0, &bp).map_err(|e| full_or(dest, "backup", fr.pack_len - mf.pack.0, e))?;
            append_range(&ip, mf.idx.0, fr.idx_len - mf.idx.0, &bi).map_err(|e| full_or(dest, "backup", fr.idx_len, e))?;
        } else if fr.pack_len > 0 {
            // A new pack: no index meanwhile (an old index on a new pack would point at the wrong bytes).
            let _ = std::fs::remove_file(&bi);
            rep.bytes += copy_atomic(&pp, Some(fr.pack_len), &bp).map_err(|e| full_or(dest, "backup", fr.pack_len, e))?;
            copy_atomic(&ip, Some(fr.idx_len), &bi).map_err(|e| full_or(dest, "backup", fr.idx_len, e))?;
        }
        mf.pack = pack_id;
        mf.idx = (fr.idx_len, fnv4k(&ip, fr.idx_len));
        for f in ["keys.json", "keyring.json", "graves.json"] {
            if dir.join(f).exists() {
                copy_atomic(&dir.join(f), None, &dest.join(f)).map_err(|e| full_or(dest, "backup", 0, e))?;
            }
        }
        // 3. Switch: the frozen state as one snapshot.
        let sf = snapshot_of(&loaded);
        write_snapshot(dest, &sf)?;
        mf.lib = lib;
        mf.at = now;
        mf.digest = digest.clone();
        mf.seq = loaded.seq;
        disk::write_atomic(dest, "backup.json", &serde_json::to_vec_pretty(&mf).unwrap_or_default(), false, true).map_err(|e| full_or(dest, "backup", 0, e))?;
        // 4. Verify with the store code.
        let b = Store::open_read_only(dest, crate::Options { background: false, ..Default::default() })?;
        rep.state_ok = b.with(|r| r.digest() == digest && r.vector() == &vector);
        for id in b.inner.pack.ids() {
            rep.checked += 1;
            if b.inner.pack.get(&id).is_none() {
                rep.bad.push(format!("preview {id}"));
            }
        }
        let mut to_open: Vec<String> = fresh.clone();
        let others: Vec<&String> = mf.originals.keys().filter(|id| !fresh.contains(id)).collect();
        match o.sample {
            None => to_open.extend(others.into_iter().cloned()),
            Some(n) if !others.is_empty() => {
                let mut x = now ^ 0x9e37_79b9;
                for _ in 0..n.min(others.len()) {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    to_open.push(others[(x >> 33) as usize % others.len()].clone());
                }
            }
            _ => {}
        }
        to_open.sort();
        to_open.dedup();
        for id in &to_open {
            rep.checked += 1;
            let p = original_path(dest, id);
            let want = mf.originals.get(id).map(|x| x.0);
            let ok = match std::fs::read(&p) {
                Ok(bytes) if Some(bytes.len() as u64) == want => o.check.map_or(true, |c| c(id, &bytes) != Some(false)),
                _ => false,
            };
            if !ok {
                rep.bad.push(format!("original {id}"));
            }
        }
        rep.originals_missing = live_items.iter().filter(|id| !fr.originals.contains(*id) && !mf.originals.contains_key(*id)).count();
        drop(b);
        Ok(rep)
    }
}

/// What a backup folder's manifest permits: empty, or a backup of this library.
fn check_dest(dir: &Path, dest: &Path, lib: &str) -> Result<Manifest, Error> {
    if !dest.parent().is_some_and(|p| p.exists()) && !dest.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("the backup drive or folder is not there: {}", dest.display())).into());
    }
    let existed = dest.exists();
    std::fs::create_dir_all(dest)?;
    if dest.canonicalize().ok().is_some_and(|d| dir.canonicalize().is_ok_and(|s| d.starts_with(&s) || s.starts_with(&d))) {
        if !existed {
            let _ = std::fs::remove_dir(dest);
        }
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the backup folder must be outside the library folder").into());
    }
    let mf = manifest(dest).unwrap_or_default();
    if (dest.join("library.json").exists() || dest.join("backup.json").exists()) && mf.lib != lib {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "that folder holds something else (another library or not a backup)").into());
    }
    Ok(mf)
}

fn write_manifest(dest: &Path, mf: &Manifest) -> Result<(), Error> {
    disk::write_atomic(dest, "backup.json", &serde_json::to_vec_pretty(mf).unwrap_or_default(), false, true).map_err(|e| full_or(dest, "backup", 0, e))
}

/// The `.old` files under `files/`: their names.
fn list_old(dest: &Path) -> Vec<String> {
    let mut v = vec![];
    for s in std::fs::read_dir(dest.join("files")).into_iter().flatten().flatten() {
        for e in std::fs::read_dir(s.path()).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if gens::parse_old(&n).is_some() {
                v.push(n);
            }
        }
    }
    v
}

/// Files only the old format has: the room keys and the store state. The
/// new format holds none of them, once a
/// password opens its generations.
const LEGACY_FILES: [&str; 8] = ["keys.json", "keys.json.bak", "keyring.json", "keyring.json.bak", "library.json", "library.json.bak", "journal.jsonl", "graves.json"];

impl Store {
    /// Back the library up into `dest` as a generation of its content
    /// (see the module documentation).
    /// `dest` must be a folder that is empty, or a backup of this library
    /// (of either format: an old one is converted). Not for a folder some
    /// store has open. `o.dump` and `o.open_dump` are required.
    pub fn backup_to(&self, dest: &Path, o: &BackupOptions) -> Result<Report, Error> {
        let (Some(dump), Some(open_dump)) = (o.dump, o.open_dump) else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a backup needs the dump functions").into());
        };
        let now = if o.now > 0 { o.now } else { now_ms() };
        let day = if o.day.is_empty() { gens::utc_day(now) } else { o.day.clone() };
        if gens::day_index(&day).is_none() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the day of a backup is YYYY-MM-DD").into());
        }
        let dir = self.dir().to_path_buf();
        let lib = self.lib_id();
        let mut mf = check_dest(&dir, dest, &lib)?;
        // 1. Freeze, and the dump of the frozen state, opened again before anything is written.
        let fr = self.freeze()?;
        let loaded = crate::load_bytes(fr.snap, fr.journal, &self.inner.opts)?;
        let digest = loaded.rep.digest();
        let live_items: BTreeSet<String> = loaded.rep.records().filter(|r| r.kind == crate::ITEM && r.is_live()).map(|r| r.id.clone()).collect();
        let kept: Vec<Kept> = loaded.kept.to_vec().into_iter().filter(|e| !loaded.rep.record(&e.id).is_some_and(|r| r.is_live())).collect();
        let mut rep = Report { at: now, dest: dest.to_path_buf(), gen: day.clone(), ..Default::default() };
        let out = dump(&DumpIn { lib: &lib, rep: &loaded.rep, kept: &kept, now }).map_err(std::io::Error::other)?;
        let meta = DumpMeta { docs: out.docs, sum: out.sum.clone() };
        rep.docs = out.docs;
        rep.skipped = out.skipped;
        let documents = loaded.rep.records().filter(|r| r.is_live() && matches!(r.kind.as_str(), "i" | "f" | "v")).count() as u64;
        if open_dump(&out.sealed).as_ref() != Some(&meta) || out.docs + out.skipped != documents {
            // The dump does not read back as the frozen state: nothing is written.
            return Ok(rep);
        }
        // 2. Copy, outside the lock: originals first (the dump refers to them).
        let mut fresh = vec![];
        for id in &fr.originals {
            let src = original_path(&dir, id);
            let (len, mt) = match std::fs::metadata(&src) {
                Ok(m) => (m.len(), mtime_ms(&src)),
                Err(_) => continue, // swept meanwhile: its record is dead past its grace
            };
            let dst = original_path(dest, id);
            if mf.originals.get(id) == Some(&(len, mt)) && std::fs::metadata(&dst).is_ok_and(|m| m.len() == len) {
                rep.unchanged += 1;
                continue;
            }
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p)?;
            }
            if dst.exists() {
                // Replaced: the copy a generation may still need moves aside, never over an older one.
                let old_mt = mf.originals.get(id).map_or_else(|| mtime_ms(&dst), |x| x.1);
                let name = gens::old_file_name(id, old_mt);
                let oldp = dest.join(&name);
                if !oldp.exists() && disk::rename(&dst, &oldp).is_ok() {
                    mf.old.insert(name.rsplit('/').next().unwrap_or(&name).to_string(), now);
                    rep.old_moved += 1;
                }
            }
            match copy_atomic(&src, None, &dst) {
                Ok(n) => {
                    rep.bytes += n;
                    rep.copied += 1;
                    mf.originals.insert(id.clone(), (len, mt));
                    fresh.push(id.clone());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(full_or(dest, "backup", len, e)),
            }
        }
        // Previews: the pack and index prefixes.
        let (pp, ip) = (dir.join("thumbs.pack"), dir.join("thumbs.idx"));
        let (bp, bi) = (dest.join("thumbs.pack"), dest.join("thumbs.idx"));
        let pack_id = (fr.pack_len, fnv4k(&pp, fr.pack_len));
        let prefix = |have: (u64, u32), path: &Path, len: u64, src: &Path| have.0 <= len && std::fs::metadata(path).is_ok_and(|m| m.len() == have.0) && have.1 == fnv4k(src, have.0) && have.0 > 0;
        if prefix(mf.pack, &bp, fr.pack_len, &pp) && prefix(mf.idx, &bi, fr.idx_len, &ip) {
            rep.bytes += append_range(&pp, mf.pack.0, fr.pack_len - mf.pack.0, &bp).map_err(|e| full_or(dest, "backup", fr.pack_len - mf.pack.0, e))?;
            append_range(&ip, mf.idx.0, fr.idx_len - mf.idx.0, &bi).map_err(|e| full_or(dest, "backup", fr.idx_len, e))?;
        } else if fr.pack_len > 0 {
            // A new pack: no index meanwhile (an old index on a new pack would point at the wrong bytes).
            let _ = std::fs::remove_file(&bi);
            rep.bytes += copy_atomic(&pp, Some(fr.pack_len), &bp).map_err(|e| full_or(dest, "backup", fr.pack_len, e))?;
            copy_atomic(&ip, Some(fr.idx_len), &bi).map_err(|e| full_or(dest, "backup", fr.idx_len, e))?;
        }
        mf.pack = pack_id;
        mf.idx = (fr.idx_len, fnv4k(&ip, fr.idx_len));
        // While no password opens this backup's key, the generation opens only with a member's keys: the old
        // format's copy of the library (`library.json`, `keys.json`, `keyring.json`, `graves.json`, which a password
        // opens) is kept up to date beside it, so a backup that a password opened before still is. It goes
        // when a backup of the key under a password has verified.
        if o.bk.is_empty() {
            for f in ["keys.json", "keyring.json", "graves.json"] {
                if dir.join(f).exists() {
                    copy_atomic(&dir.join(f), None, &dest.join(f)).map_err(|e| full_or(dest, "backup", 0, e))?;
                }
            }
            write_snapshot(dest, &snapshot_of(&loaded))?;
            rep.legacy_written = true;
        }
        // The password-wrapped keys first: a generation is never there without the means to open it.
        for e in &o.bk {
            if !mf.bk.iter().any(|x| x.salt == e.salt && x.iter == e.iter && x.wrapped_bk == e.wrapped_bk) {
                mf.bk.push(BkEntry { at: if e.at > 0 { e.at } else { now }, ..e.clone() });
            }
        }
        // A mass change since the generation before this one pins that one (a person finds out late:
        // the retention rule would let it go): written with the manifest, before the new generation.
        if let Some(prev) = list_gens(dest).into_iter().map(|g| g.0).find(|d| gens::day_index(d) < gens::day_index(&day)) {
            let diff = o.diff.and_then(|f| f(&read_gen(dest, &prev).ok()?, &out.sealed));
            rep.changed = diff.map_or(0, |d| d.changed);
            if gens::mass_change(diff, rep.old_moved) {
                // A pin a person set (until they release it) stays; one already there keeps its first 90 days.
                mf.pinned.entry(prev.clone()).or_insert(now + gens::PIN_MS);
                rep.pinned = prev;
            }
        }
        mf.lib = lib;
        write_manifest(dest, &mf)?;
        // 3. The generation: temp + fsync + rename, so a cut leaves this or the previous one, never a half.
        let gdir = dest.join("gens");
        std::fs::create_dir_all(&gdir)?;
        disk::write_atomic(&gdir, &format!("{day}.bin"), &out.sealed, false, true).map_err(|e| full_or(dest, "backup", out.sealed.len() as u64, e))?;
        mf.gens.insert(day.clone(), GenInfo { at: now, docs: out.docs, skipped: out.skipped, sum: out.sum.clone(), bytes: out.sealed.len() as u64, seal: o.seal.clone() });
        // Retention: the last 7 days, 4 weeks before them, pinned ones.
        mf.pinned.retain(|_, until| *until == 0 || *until > now);
        let on_disk: BTreeSet<String> = list_gens(dest).into_iter().map(|g| g.0).collect();
        let pinned: BTreeSet<String> = mf.pinned.keys().cloned().collect();
        let keep = gens::keep(&on_disk, &day, &pinned);
        for d in on_disk.difference(&keep) {
            if std::fs::remove_file(dest.join(gens::gen_name(d))).is_ok() {
                rep.gens_removed += 1;
            }
        }
        mf.gens.retain(|d, _| keep.contains(d));
        mf.pinned.retain(|d, _| keep.contains(d));
        // The oldest generation still held says how long a replaced original and a deleted one must stay.
        let oldest = mf.gens.values().map(|g| g.at).min().unwrap_or(now);
        let grace = o.grace_ms.max(now.saturating_sub(oldest));
        // Originals the library no longer has: kept for the grace period.
        for id in mf.originals.keys().cloned().collect::<Vec<_>>() {
            if fr.originals.contains(&id) {
                mf.gone.remove(&id);
                continue;
            }
            let since = *mf.gone.entry(id.clone()).or_insert(now);
            if now.saturating_sub(since) >= grace {
                let _ = std::fs::remove_file(original_path(dest, &id));
                mf.originals.remove(&id);
                mf.gone.remove(&id);
                rep.removed += 1;
            } else {
                rep.kept_deleted += 1;
            }
        }
        // Replaced originals no generation needs any more: moved aside at or before the oldest generation.
        let present = list_old(dest);
        for name in &present {
            let moved = *mf.old.entry(name.clone()).or_insert(now);
            if moved <= oldest {
                if let Some((id, _)) = gens::parse_old(name) {
                    if let Some(p) = original_path(dest, &id).parent() {
                        let _ = std::fs::remove_file(p.join(name));
                        rep.old_removed += 1;
                    }
                }
            }
        }
        let present: BTreeSet<String> = present.into_iter().collect();
        mf.old.retain(|n, moved| present.contains(n) && *moved > oldest);
        mf.at = now;
        mf.digest = digest;
        mf.seq = loaded.seq;
        mf.fmt = FORMAT;
        write_manifest(dest, &mf)?;
        // 4. Verify, from disk: the generation opens and reads back as the frozen state; previews; originals.
        rep.state_ok = std::fs::read(dest.join(gens::gen_name(&day))).ok().is_some_and(|b| open_dump(&b).as_ref() == Some(&meta));
        if fr.pack_len > 0 {
            match crate::pack::Pack::open_read_only(dest) {
                Ok(p) => {
                    for id in p.ids() {
                        rep.checked += 1;
                        if p.get(&id).is_none() {
                            rep.bad.push(format!("preview {id}"));
                        }
                    }
                }
                Err(_) => rep.bad.push("previews".into()),
            }
        }
        let mut to_open: Vec<String> = fresh.clone();
        let others: Vec<&String> = mf.originals.keys().filter(|id| !fresh.contains(id)).collect();
        match o.sample {
            None => to_open.extend(others.into_iter().cloned()),
            Some(n) if !others.is_empty() => {
                let mut x = now ^ 0x9e37_79b9;
                for _ in 0..n.min(others.len()) {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    to_open.push(others[(x >> 33) as usize % others.len()].clone());
                }
            }
            _ => {}
        }
        to_open.sort();
        to_open.dedup();
        for id in &to_open {
            rep.checked += 1;
            let p = original_path(dest, id);
            let want = mf.originals.get(id).map(|x| x.0);
            let ok = match std::fs::read(&p) {
                Ok(bytes) if Some(bytes.len() as u64) == want => o.check.map_or(true, |c| c(id, &bytes) != Some(false)),
                _ => false,
            };
            if !ok {
                rep.bad.push(format!("original {id}"));
            }
        }
        rep.originals_missing = live_items.iter().filter(|id| !fr.originals.contains(*id) && !mf.originals.contains_key(*id)).count();
        // The old format's keys and store files go once a backup of the new one verified, with its key under a password.
        if rep.ok() && !o.bk.is_empty() {
            for f in LEGACY_FILES {
                if std::fs::remove_file(dest.join(f)).is_ok() {
                    rep.legacy_removed = true;
                }
            }
            disk::sync_dir(dest);
        }
        Ok(rep)
    }
}

/// The frozen state as the one snapshot a backup or an archive holds.
fn snapshot_of(loaded: &crate::Loaded) -> SnapFile {
    SnapFile { format: disk::FORMAT, seq: loaded.seq, rep: loaded.rep.snapshot(), epoch: loaded.rep.epoch(), cuts: loaded.rep.cuts().clone(), fps: loaded.rep.fps().clone(), log: loaded.log.clone(), kept: loaded.kept.to_vec() }
}

impl Store {
    /// Step 1 of a backup (and of an archive): under the writer lock, flush
    /// (refused when that fails) and take the snapshot, the journal's
    /// durable prefix, the preview pack's and index's lengths and the list
    /// of originals.
    fn freeze(&self) -> Result<Frozen, Error> {
        let dir = self.dir().to_path_buf();
        let _w = lock(&self.inner.writer);
        self.inner.flush_locked()?;
        let st = self.inner.st();
        if !st.pending.is_empty() {
            return Err(Error::Full(st.full.clone().unwrap_or_else(|| Full::at(&dir, "journal", st.pending.len() as u64))));
        }
        let jlen = st.journal_bytes;
        drop(st);
        self.inner.pack.sync();
        let (pack_len, idx_len) = self.inner.pack.frozen();
        let snap = std::fs::read(dir.join("library.json"))?;
        let mut journal = vec![];
        if let Ok(f) = File::open(dir.join("journal.jsonl")) {
            f.take(jlen).read_to_end(&mut journal)?;
        }
        let originals: BTreeSet<String> = lock(&self.inner.originals).iter().cloned().collect();
        Ok(Frozen { snap, journal, pack_len, idx_len, originals })
    }

    /// The frozen state of the library as an archive holds it
    /// what a backup copies, without the
    /// backup's own bookkeeping. The small files are read now; the pack,
    /// its index and the originals are named with the length to copy (the
    /// pack and index only grow; an original never changes once written).
    pub fn freeze_for_archive(&self) -> Result<ArchiveSet, Error> {
        let dir = self.dir().to_path_buf();
        let fr = self.freeze()?;
        let loaded = crate::load_bytes(fr.snap, fr.journal, &self.inner.opts)?;
        let live_items = loaded.rep.records().filter(|r| r.kind == crate::ITEM && r.is_live()).count();
        let missing = loaded.rep.records().filter(|r| r.kind == crate::ITEM && r.is_live() && !fr.originals.contains(&r.id)).count();
        // `load_bytes` pruned the list to the grace period: what "최근 삭제" shows.
        let originals: Vec<(PathBuf, String)> = fr.originals.into_iter().filter(|id| carried(&loaded.rep, |id| loaded.kept.get(id).is_some(), id)).map(|id| (original_path(&dir, &id), id)).collect();
        let kept: Vec<Kept> = loaded.kept.to_vec().into_iter().filter(|e| !loaded.rep.record(&e.id).is_some_and(|r| r.is_live())).collect();
        Ok(ArchiveSet {
            lib: self.lib_id(),
            rep: loaded.rep,
            kept,
            now: now_ms(),
            pack: (dir.join("thumbs.pack"), fr.pack_len),
            idx: (dir.join("thumbs.idx"), fr.idx_len),
            originals,
            live_items,
            missing,
        })
    }
}

/// Does an archive carry the original `id`? Only the
/// library's present state: a live record's original, and one of a record still in "최근
/// 삭제" (`kept`: so that deleting can be undone after an import). Not the originals a dead
/// record leaves on disk for the file grace (emptied out of "최근 삭제" with "지금 지우기",
/// or pushed out by its caps): the sweep removes those after 30 days.
fn carried(rep: &gleanash_core::Replica, kept: impl Fn(&str) -> bool, id: &str) -> bool {
    rep.record(id).is_some_and(|r| r.is_live()) || kept(id)
}

impl Store {
    /// How many bytes an archive of the library would hold, before the archive's own sealing
    /// and compression: the originals it carries (`carried`: those of live items and
    /// of items in "recently deleted"), the preview pack and index, the snapshot, the journal
    /// and the small files. Not frozen: a number for the export dialog, not a promise.
    pub fn archive_bytes(&self) -> u64 {
        let dir = self.dir().to_path_buf();
        let len = |p: PathBuf| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let (pack_len, idx_len) = self.inner.pack.frozen();
        let ids: Vec<String> = lock(&self.inner.originals).iter().cloned().collect();
        let ids: Vec<String> = {
            let st = self.inner.st();
            let now = (self.inner.opts.clock)();
            let grace = self.inner.opts.grace_ms;
            ids.into_iter().filter(|id| carried(&st.rep, |id| st.kept.get(id).is_some_and(|e| now.saturating_sub(e.at) < grace), id)).collect()
        };
        let originals: u64 = ids.iter().map(|id| len(original_path(&dir, id))).sum();
        let small: u64 = ["library.json", "journal.jsonl", "keys.json", "keyring.json", "graves.json"].iter().map(|f| len(dir.join(f))).sum();
        originals + pack_len + idx_len + small
    }
}

/// What an archive holds (see [`Store::freeze_for_archive`]).
pub struct ArchiveSet {
    pub lib: String,
    /// The frozen state, and "recently deleted" as of it: what the archive's dump is built from
    /// ([`DumpIn`]).
    pub rep: Replica,
    pub kept: Vec<Kept>,
    pub now: u64,
    /// `thumbs.pack`, `thumbs.idx`: the file and the length to copy.
    pub pack: (PathBuf, u64),
    pub idx: (PathBuf, u64),
    /// Originals: their file, and their id.
    pub originals: Vec<(PathBuf, String)>,
    /// Live item records, and those of them whose original is not here.
    pub live_items: usize,
    pub missing: usize,
}

/// The relative path of an original in a library folder (`files/xx/<id>.bin`).
pub fn original_name(id: &str) -> String {
    let shard = id.get(..2).unwrap_or("__");
    format!("files/{shard}/{id}.bin")
}

/// The manifest of a backup folder, if it is one. Its ids become paths (read,
/// and removed after their grace), so any that is not an id is dropped.
pub fn manifest(dest: &Path) -> Option<Manifest> {
    let mut m: Manifest = std::fs::read(dest.join("backup.json")).ok().and_then(|b| serde_json::from_slice(&b).ok())?;
    m.originals.retain(|id, _| valid_id(id));
    m.gone.retain(|id, _| valid_id(id));
    m.gens.retain(|d, _| gens::day_index(d).is_some());
    m.pinned.retain(|d, _| gens::day_index(d).is_some());
    m.old.retain(|n, _| gens::parse_old(n).is_some());
    Some(m)
}

/// Is `dest` a backup of the content-only format (it opens by [`read_gen`], not as a store)?
pub fn is_new_format(dest: &Path) -> bool {
    manifest(dest).is_some_and(|m| m.fmt >= FORMAT)
}

/// The generations a backup folder holds, newest first: the files in `gens/`
/// (the folder is what counts; the manifest says what each holds, when it
/// knows). A name that is not `<day>.bin` is not one.
pub fn list_gens(dest: &Path) -> Vec<(String, Option<GenInfo>)> {
    let mf = manifest(dest).unwrap_or_default();
    let mut v: Vec<(String, Option<GenInfo>)> = std::fs::read_dir(dest.join("gens"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| gens::gen_of_name(&e.file_name().to_string_lossy()).map(String::from))
        .map(|d| {
            let i = mf.gens.get(&d).cloned();
            (d, i)
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

/// The sealed bytes of the generation of `day`.
pub fn read_gen(dest: &Path, day: &str) -> Result<Vec<u8>, Error> {
    if gens::day_index(day).is_none() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a day").into());
    }
    Ok(std::fs::read(dest.join(gens::gen_name(day)))?)
}

/// Pin the generation of `day` in the manifest of `dest`: it is kept whatever its age until `until` (ms;
/// 0 = until a person unpins it). The generation must be there. The caller holds whatever keeps a
/// backup from rewriting the manifest meanwhile (the session's backup lock). It is used for the
/// state saved just before "이 날짜로 되돌리기".
pub fn pin_gen(dest: &Path, day: &str, until: u64) -> Result<(), Error> {
    if gens::day_index(day).is_none() || !dest.join(gens::gen_name(day)).exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no such generation").into());
    }
    let mut mf = manifest(dest).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no backup in this folder"))?;
    mf.pinned.insert(day.to_string(), until);
    write_manifest(dest, &mf)
}

/// The sealed previews the pack of a backup folder holds for `ids` (those it has; the bytes as they are, sealed
/// under each item's file key).
pub fn read_previews(dest: &Path, ids: &[String]) -> Vec<(String, Vec<u8>)> {
    let Ok(p) = crate::pack::Pack::open_read_only(dest) else { return vec![] };
    ids.iter().filter_map(|id| p.get(id).map(|b| (id.clone(), b))).collect()
}

/// Pin (`pinned`: kept whatever its age, until a person releases it) or release the generation
/// of `day` in the backup folder `dest`. Returns the pin
/// as the manifest has it afterwards (`until` in ms, 0 = until released; None: not pinned). A
/// released generation goes by the retention rule at the next backup. Not for a folder a backup
/// is running in.
pub fn set_pinned(dest: &Path, day: &str, pinned: bool) -> Result<Option<u64>, Error> {
    if gens::day_index(day).is_none() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a day").into());
    }
    let Some(mut mf) = manifest(dest) else {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no backup in this folder").into());
    };
    if pinned {
        if !dest.join(gens::gen_name(day)).exists() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no generation of that day").into());
        }
        mf.pinned.insert(day.to_string(), 0);
    } else {
        mf.pinned.remove(day);
    }
    write_manifest(dest, &mf)?;
    Ok(mf.pinned.get(day).copied())
}

/// The covered copies of original `id` in a backup, newest first: `(modified ms of the file, path)`.
pub fn old_copies(dest: &Path, id: &str) -> Vec<(u64, PathBuf)> {
    let Some(dir) = original_path(dest, id).parent().map(Path::to_path_buf) else { return vec![] };
    let mut v: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let (i, mt) = gens::parse_old(&e.file_name().to_string_lossy())?;
            (i == id).then(|| (mt, e.path()))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

/// The preview pack of a backup folder (or of a store folder), for reading.
/// The previews are sealed under their item's file key, as the library
/// holds them.
pub struct Previews(crate::pack::Pack);

impl Previews {
    /// None: the folder has no pack.
    pub fn open(dir: &Path) -> Option<Previews> {
        if !dir.join("thumbs.pack").exists() {
            return None;
        }
        crate::pack::Pack::open_read_only(dir).ok().map(Previews)
    }

    /// The sealed bytes of the preview of `id`.
    pub fn get(&self, id: &str) -> Option<Vec<u8>> {
        self.0.get(id)
    }

    pub fn has(&self, id: &str) -> bool {
        self.0.has(id)
    }
}
