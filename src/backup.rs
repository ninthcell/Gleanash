//! Backup of the library on the desktop: where to, how often (manual, daily,
//! weekly while the app runs), the last result, running it in the background.
//! The files are `gleanash_store::backup`'s; this module makes the part the
//! store cannot: the DUMP of the frozen state, the library's documents merged
//! and opened with the library keys, sealed under the backup key BK
//! (deflate, then the segmented AES-GCM the archive uses), and reads it back.
//!
//! A backup holds content only: no room key (`keys.json`, `keyring.json`), no
//! dot, vector, tomb or log, no device or member record. BK is random per
//! library and key epoch and follows the password (§1.2a): see
//! [`Session::current_bk`]. A backup is read back by `newlib` (a new library from
//! it, §1.5); there is no restore into the same library as a new device.
//!
//! The settings live in app data (`backup/<path hash>.json`), not in the
//! library folder: a restored copy does not back itself up over the backup
//! it came from until the person says so.

use crate::crypto::{self, Key};
use crate::i18n::tr;
use crate::session::{Res, Session};
use gleanash_core::merge::{self, kind, FolderDoc, ItemDoc, MetaDoc, VaultDoc, LIBRARY};
use gleanash_core::{Record, Version};
use gleanash_store::backup::{BackupOptions, DumpIn, DumpOut, Report};
use gleanash_store::gens::{BkEntry, DumpDiff, DumpMeta, GenInfo, KeySeal};
use gleanash_store::{now_ms, BlobKind, KeyBundle};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

pub const DAY_MS: u64 = 24 * 3600 * 1000;

/// Today's local day, `YYYY-MM-DD`: the name of the generation a backup now writes.
pub(crate) fn local_day() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupConfig {
    /// The backup folder ("" = not set up).
    pub dest: String,
    /// `off` (manual only), `daily`, `weekly`.
    pub every: String,
    pub last: Option<LastBackup>,
    /// "보관 기기가 하나뿐입니다" was said; not again before this time (ms).
    pub archive_notice_until: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastBackup {
    pub at: u64,
    pub ok: bool,
    /// The person's sentence (done / what failed).
    pub text: String,
    pub copied: usize,
    pub checked: usize,
    pub bad: Vec<String>,
    pub kept_deleted: usize,
    pub originals_missing: usize,
    /// The generation written (its local day `YYYY-MM-DD`), its documents, and the
    /// records that could not be opened and are not in it.
    pub gen: String,
    pub docs: u64,
    pub skipped: u64,
    /// The generation is sealed with a backup key no password opens yet: the person gives the scrapbook
    /// password once (`set_backup` / `backup_now_with`) and the next backup is open to it.
    pub password_needed: bool,
    /// A mass change since the generation before this one: the day of
    /// the generation this backup pinned ("" = none) and how many documents changed since it.
    pub pinned: String,
    pub changed: u64,
}

/// The pin of a generation as the backup folder has it (`backup_pin`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PinState {
    pub day: String,
    pub pinned: bool,
    /// When the pin ends (ms); 0 = when a person releases it.
    pub until: u64,
}

/// One dated copy of the backup folder as the list shows it (`backup_generations`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GenView {
    /// The local day it stands for (`YYYY-MM-DD`).
    pub day: String,
    /// The documents it holds.
    pub docs: u64,
    pub pinned: bool,
    /// When the pin ends (ms); 0 = when a person releases it (and for a copy that is not pinned).
    pub until: u64,
    /// When the copy was taken (ms); 0 = the manifest does not say.
    pub at: u64,
}

fn path(app: &Path, dir: &Path) -> PathBuf {
    app.join("backup").join(format!("{}.json", crate::dpapi::path_hash(dir)))
}

pub fn load(app: &Path, dir: &Path) -> BackupConfig {
    std::fs::read(path(app, dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save(app: &Path, dir: &Path, c: &BackupConfig) -> Res<()> {
    let p = path(app, dir);
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(c).unwrap_or_default()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

fn period(every: &str) -> Option<u64> {
    match every {
        "daily" => Some(DAY_MS),
        "weekly" => Some(7 * DAY_MS),
        _ => None,
    }
}

/// Is a scheduled backup due (set up, a period, not done within it, and the
/// last failure — a missing drive — at least an hour ago)?
pub fn due(c: &BackupConfig, now: u64) -> bool {
    let Some(p) = period(&c.every) else { return false };
    if c.dest.is_empty() {
        return false;
    }
    match &c.last {
        None => true,
        Some(l) if l.ok => now.saturating_sub(l.at) >= p,
        Some(l) => now.saturating_sub(l.at) >= 3600 * 1000,
    }
}

impl Session {
    pub fn backup_config(&self) -> BackupConfig {
        load(&self.app, &self.dir())
    }

    /// Set the backup folder and how often (`off`, `daily`, `weekly`).
    pub fn set_backup(&self, dest: &str, every: &str) -> Res<BackupConfig> {
        self.set_backup_with(dest, every, None)
    }

    /// [`Session::set_backup`], and the scrapbook password given for the backup key: with it the backup
    /// folder opens with the password (§1.2a), and it is checked here (a wrong one sets nothing).
    pub fn set_backup_with(&self, dest: &str, every: &str, password: Option<&str>) -> Res<BackupConfig> {
        if !["off", "daily", "weekly"].contains(&every) {
            return Err(tr("백업 주기는 끔, 매일, 매주 중 하나입니다").into());
        }
        let d = PathBuf::from(dest.trim());
        if !dest.trim().is_empty() {
            let lib = std::fs::canonicalize(self.dir()).unwrap_or_else(|_| self.dir());
            let dc = std::fs::canonicalize(&d).unwrap_or_else(|_| d.clone());
            if dc.starts_with(&lib) || lib.starts_with(&dc) {
                return Err(tr("백업 폴더는 스크랩북 폴더 밖이어야 합니다").into());
            }
            if (d.join("library.json").exists() || d.join("backup.json").exists()) && gleanash_store::backup::manifest(&d).is_none_or(|m| m.lib != self.lib_id()) {
                return Err(tr("그 폴더에는 다른 스크랩북이나 백업이 아닌 것이 있습니다").into());
            }
        }
        // macOS: a bookmark brings the folder back after a restart. A disk that cannot
        // keep one is said once; the backup then runs only until the next start.
        #[cfg(target_os = "macos")]
        let _held = if d.as_os_str().is_empty() || cfg!(test) {
            None
        } else {
            crate::macbookmark::prepare_dest(&self.app, &d).unwrap_or_else(|e| {
                eprintln!("bookmark of the backup folder: {e}");
                self.emit(crate::backend::Reply::Notice(tr("이 디스크의 폴더는 다음 실행 때 다시 골라야 합니다").into()));
                None
            })
        };
        if let Some(p) = password.filter(|p| !p.is_empty()) {
            self.backup_password(p)?;
        }
        let mut c = self.backup_config();
        c.dest = dest.trim().to_string();
        c.every = every.into();
        save(&self.app, &self.dir(), &c)?;
        Ok(c)
    }

    /// Back up now (blocking: seconds to minutes the first time). The result
    /// is kept, shown, and written into this device's record (`backup`:
    /// {at, ok}) so other devices know an archive is backed up (§5.1).
    pub fn backup_now(&self) -> Res<LastBackup> {
        self.backup_now_with(None)
    }

    /// [`Session::backup_now`] with the scrapbook password, when the backup key still has to be put under it.
    pub fn backup_now_with(&self, password: Option<&str>) -> Res<LastBackup> {
        self.backup_now_day(password, &local_day())
    }

    /// [`Session::backup_now_with`] as the generation of `day` (`YYYY-MM-DD`): the local day of today
    /// for every real backup; another one in the tests, to have older generations.
    pub(crate) fn backup_now_day(&self, password: Option<&str>, day: &str) -> Res<LastBackup> {
        // A scheduled backup may be running (picking a folder makes one due at once): wait for
        // it, then this one copies only what is new.
        let _one = self.safety.backup_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = self.backup_config();
        if c.dest.is_empty() {
            return Err(tr("백업 폴더를 먼저 정하세요").into());
        }
        if let Some(p) = password.filter(|p| !p.is_empty()) {
            self.backup_password(p)?;
        }
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut dest = PathBuf::from(&c.dest);
        // macOS: the folder is opened through its bookmark for the time of the copy. Not resolvable (the disk is
        // out): nothing is copied, and the screen says the folder cannot be found.
        #[cfg(target_os = "macos")]
        let _held = if cfg!(test) {
            None
        } else {
            match crate::macbookmark::open_dest(&self.app, &dest) {
                crate::macbookmark::Dest::Open { guard, moved } => {
                    if let Some(p) = moved {
                        dest = p;
                        c.dest = dest.display().to_string();
                    }
                    guard
                }
                crate::macbookmark::Dest::Missing => {
                    let last = dest_missing_last();
                    c.last = Some(last.clone());
                    save(&self.app, &self.dir(), &c)?;
                    return Ok(last);
                }
            }
        };
        let r = self.backup_into(&dest, day.to_string(), now_ms());
        let last = match r {
            Ok(l) => l,
            Err(e) => LastBackup { at: now_ms(), ok: false, text: backup_error_text(&dest, &e), ..Default::default() },
        };
        c.last = Some(last.clone());
        save(&self.app, &self.dir(), &c)?;
        let (at, ok) = (last.at, last.ok);
        let dev = self.store().device();
        let _ = self.edit_meta_pub(&dev, kind::DEVICE, &mut |m, clk, now| {
            m.set("backup", serde_json::json!({"at": at, "ok": ok}), clk, now);
            Ok(())
        });
        Ok(last)
    }

    /// Pin (a person's pin, until they release it) or release the generation of `day` in the backup folder
    /// A pinned generation is kept whatever its age, with the replaced
    /// originals it needs; a released one goes by the retention rule at the next backup. One at a time with
    /// a backup.
    pub fn backup_pin(&self, day: &str, pinned: bool) -> Res<PinState> {
        let _one = self.safety.backup_lock.lock().unwrap_or_else(|e| e.into_inner());
        let c = self.backup_config();
        if c.dest.is_empty() {
            return Err(tr("백업 폴더를 먼저 정하세요").into());
        }
        let dest = PathBuf::from(&c.dest);
        // macOS: the folder is opened through its bookmark for the time of the write.
        #[cfg(target_os = "macos")]
        let (dest, _held) = if cfg!(test) {
            (dest, None)
        } else {
            match crate::macbookmark::open_dest(&self.app, &dest) {
                crate::macbookmark::Dest::Open { guard, moved } => (moved.unwrap_or(dest), guard),
                crate::macbookmark::Dest::Missing => return Err(tr("백업 폴더를 찾을 수 없습니다. 디스크를 연결하거나 폴더를 다시 고르세요").into()),
            }
        };
        if gleanash_store::backup::manifest(&dest).is_none_or(|m| m.lib != self.lib_id()) {
            return Err(tr("그 폴더에는 다른 스크랩북이나 백업이 아닌 것이 있습니다").into());
        }
        let until = gleanash_store::backup::set_pinned(&dest, day, pinned).map_err(|e| e.to_string())?;
        Ok(PinState { day: day.to_string(), pinned: until.is_some(), until: until.unwrap_or(0) })
    }

    /// The dated copies of this library in the backup folder, newest first, with what the manifest says of each
    /// (`backup_generations`). No folder chosen, or nothing backed up there
    /// yet: none. A folder that holds another library's backup is refused. Reads only: it does not wait for a
    /// backup that is running.
    pub fn backup_generations(&self) -> Res<Vec<GenView>> {
        let c = self.backup_config();
        if c.dest.is_empty() {
            return Ok(vec![]);
        }
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut dest = PathBuf::from(&c.dest);
        // macOS: the folder is opened through its bookmark for the time of the read.
        #[cfg(target_os = "macos")]
        let _held = if cfg!(test) {
            None
        } else {
            match crate::macbookmark::open_dest(&self.app, &dest) {
                crate::macbookmark::Dest::Open { guard, moved } => {
                    if let Some(p) = moved {
                        dest = p;
                    }
                    guard
                }
                crate::macbookmark::Dest::Missing => return Err(tr("백업 폴더를 찾을 수 없습니다. 디스크를 연결하거나 폴더를 다시 고르세요").into()),
            }
        };
        let Some(mf) = gleanash_store::backup::manifest(&dest).filter(|m| m.fmt >= gleanash_store::backup::FORMAT) else {
            return Ok(vec![]);
        };
        if mf.lib != self.lib_id() {
            return Err(tr("그 폴더에는 다른 스크랩북이나 백업이 아닌 것이 있습니다").into());
        }
        Ok(generation_views(&dest, &mf))
    }

    /// [`Session::backup_into`] on a chosen day and time (the tests).
    #[cfg(test)]
    pub fn backup_on(&self, day: &str, now: u64, password: Option<&str>) -> Res<LastBackup> {
        let _one = self.safety.backup_lock.lock().unwrap_or_else(|e| e.into_inner());
        let c = self.backup_config();
        if let Some(p) = password.filter(|p| !p.is_empty()) {
            self.backup_password(p)?;
        }
        self.backup_into(Path::new(&c.dest), day.to_string(), now).map_err(|e| e.to_string())
    }

    /// One backup into `dest` on the local `day`: the backup key, the dump of the frozen state, the copy.
    fn backup_into(&self, dest: &Path, day: String, now: u64) -> Result<LastBackup, gleanash_store::Error> {
        let at = self.epoch_id();
        let bk = self.ensure_bk().map_err(std::io::Error::other)?;
        let entry = self.bk_entry(now);
        // The key under the library key of this epoch, in the manifest: a member opens the generation with it
        // even where the library record's key is another one (two devices made a first key at once).
        let seal = self.data_key().get(at.n as usize).map(|dk| KeySeal { n: at.n as u64, eid: at.id.clone(), sealed: crypto::seal_bk_for(dk, &at.id, &bk) });
        let before = self.candidate_bks(dest);
        let lib = self.lib_id();
        // The original check opens an original with the file key the dump holds for it (not the live
        // state: the backup is of the frozen one).
        let fks: Mutex<HashMap<String, String>> = Mutex::default();
        let dump = |i: &DumpIn| self.make_dump(i, &bk, &fks);
        let reopen = |b: &[u8]| open_dump(&bk, &lib, b).map(|d| DumpMeta { docs: d.docs.len() as u64, sum: d.sum });
        let check = |id: &str, bytes: &[u8]| -> Option<bool> {
            let fk = lock(&fks).get(id).cloned().filter(|k| !k.is_empty())?;
            Some(crypto::open_file(&fk, id, "original", bytes).is_some())
        };
        // The generation before this one against the new dump: how many documents changed (a mass change pins it).
        let diff = |prev: &[u8], new: &[u8]| -> Option<DumpDiff> {
            let (p, n) = (before.iter().find_map(|k| open_dump(k, &lib, prev))?, open_dump(&bk, &lib, new)?);
            Some(dump_diff(&p, &n))
        };
        let rep = self.store().backup_to(dest, &BackupOptions { check: Some(&check), dump: Some(&dump), open_dump: Some(&reopen), bk: entry.iter().cloned().collect(), day, now, diff: Some(&diff), seal, ..Default::default() })?;
        let mut last = last_of(&rep);
        last.password_needed = entry.is_none();
        Ok(last)
    }

    /// The old format's backup (a copy of the store folder), for the tests of the old format
    /// (a backup of the old format is still refreshed).
    #[cfg(test)]
    pub fn backup_now_legacy(&self) -> Res<LastBackup> {
        let _one = self.safety.backup_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = self.backup_config();
        let dest = PathBuf::from(&c.dest);
        let me = self.me.clone();
        let check = move |id: &str, bytes: &[u8]| -> Option<bool> {
            let s = me.upgrade()?;
            let fk = s.item_of(id).map(|i| i.fk).filter(|k| !k.is_empty())?;
            Some(crate::crypto::open_file(&fk, id, "original", bytes).is_some())
        };
        let r = self.store().backup_to_legacy(&dest, &BackupOptions { check: Some(&check), ..Default::default() });
        let last = match r {
            Ok(rep) => last_of(&rep),
            Err(e) => LastBackup { at: now_ms(), ok: false, text: backup_error_text(&dest, &e), ..Default::default() },
        };
        c.last = Some(last.clone());
        save(&self.app, &self.dir(), &c)?;
        Ok(last)
    }

    /// Items whose original is not on this device (an archive that lost
    /// originals, a PC rebuilt from phones, a restored backup that missed
    /// some: A15). The engine asks for them; until one arrives they are
    /// "원본 없음 (지금 아는 범위에서)".
    pub fn missing_originals(&self) -> Vec<String> {
        let ids = self.store().missing_blobs(BlobKind::Original);
        ids.into_iter().filter(|id| self.item_of(id).is_some_and(|i| i.has_original())).collect()
    }
}

fn last_of(rep: &Report) -> LastBackup {
    let ok = rep.ok();
    let text = if ok {
        trf!("백업했습니다: 원본 {0}개를 새로 복사, {1}개 확인", rep.copied, rep.checked)
    } else if !rep.state_ok {
        tr("백업을 열어 보니 스크랩북과 다릅니다. 다시 백업하세요").to_string()
    } else {
        trf!("백업에서 손상된 파일 {0}개를 찾았습니다. 다음 백업에서 다시 복사합니다", rep.bad.len())
    };
    // A mass change since the generation before: that one is kept apart.
    let text = if rep.pinned.is_empty() { text } else { format!("{text} {}", trf!("지난 백업 뒤 많은 항목이 바뀌었습니다. 그 전 상태({0})를 따로 남겨 두었습니다", rep.pinned)) };
    LastBackup { at: rep.at, ok, text, copied: rep.copied, checked: rep.checked, bad: rep.bad.clone(), kept_deleted: rep.kept_deleted, originals_missing: rep.originals_missing, gen: rep.gen.clone(), docs: rep.docs, skipped: rep.skipped, password_needed: false, pinned: rep.pinned.clone(), changed: rep.changed }
}

/// A backup that found its folder gone (macOS: the bookmark does not resolve). It is a failed backup like a missing
/// drive on Windows: retried an hour later, shown on the backup screen with "다시 고르기".
#[cfg(target_os = "macos")]
fn dest_missing_last() -> LastBackup {
    LastBackup { at: now_ms(), ok: false, text: tr("백업 폴더를 찾을 수 없습니다. 디스크를 연결하거나 폴더를 다시 고르세요").to_string(), ..Default::default() }
}

fn backup_error_text(dest: &Path, e: &gleanash_store::Error) -> String {
    match e {
        gleanash_store::Error::Full(f) => trf!("{0} 드라이브에 공간이 없어 백업하지 못했습니다. {1} MB 이상 필요합니다", f.drive, f.need.div_ceil(1024 * 1024).max(1)),
        gleanash_store::Error::Io(x) if x.kind() == std::io::ErrorKind::NotFound => trf!("백업 드라이브를 찾지 못했습니다: {0}. 연결한 뒤 다시 시도합니다", dest.display()),
        e => trf!("백업하지 못했습니다: {0}", e),
    }
}

/// From the session's watcher: start a due backup in the background.
pub(crate) fn tick(s: &Session) {
    let now = now_ms();
    {
        let mut next = s.safety.next_check.lock().unwrap_or_else(|e| e.into_inner());
        if now < *next {
            return;
        }
        *next = now + 60_000;
    }
    archive_notice(s, now);
    if s.safety.backing_up.load(Ordering::SeqCst) || !due(&s.backup_config(), now) || s.store().is_read_only() {
        return;
    }
    // macOS: the folder is gone (disk out): skipped without a notice. The backup screen says so
    // (`backup` command: `dest_missing`); the next try is an hour later, as for any failed backup.
    #[cfg(target_os = "macos")]
    if !cfg!(test) && crate::macbookmark::dest_missing(&s.app, Path::new(&s.backup_config().dest)) {
        let mut c = s.backup_config();
        c.last = Some(dest_missing_last());
        let _ = save(&s.app, &s.dir(), &c);
        return;
    }
    let Some(me) = s.me.upgrade() else { return };
    me.safety.backing_up.store(true, Ordering::SeqCst);
    std::thread::Builder::new()
        .name("backup".into())
        .spawn(move || {
            let r = me.backup_now();
            me.safety.backing_up.store(false, Ordering::SeqCst);
            match r {
                Ok(l) if !l.ok => me.emit(crate::backend::Reply::Notice(l.text)),
                Err(e) => me.emit(crate::backend::Reply::Notice(e)),
                _ => {}
            }
        })
        .ok();
}

/// One archive holds every original and it
/// has no backup of the last 7 days: say so (once, then again after 30 days).
/// §4.3 first: on a cache, an archive not connected for 7 days or more (its
/// word alone no longer lets this device drop originals: they are kept).
pub fn archive_warning(s: &Session, now: u64) -> Option<String> {
    if let Some((name, days)) = s.unseen_archives().into_iter().next() {
        // The ordinary reason first (it was off), losing the computer last.
        return Some(format!(
            "{} {} {}",
            trf!("보관 기기 '{0}'에 {1}일 동안 연결되지 않았습니다. 그 PC가 꺼져 있었을 뿐이라면 정상입니다. 켜면 저절로 따라잡습니다.", name, days),
            tr("그동안 그 기기만 확인한 원본은 이 기기에서 지우지 않고 남겨 둡니다."),
            tr("그 컴퓨터를 정말 잃었을 때만 기기 목록에서 그 기기의 '연결 끊기'를 하세요.")
        ));
    }
    let devs = s.info_devices();
    let archives: Vec<_> = devs.iter().filter(|d| d.doc.role == gleanash_core::wire::Role::Archive).collect();
    if archives.len() != 1 {
        return None;
    }
    let c = s.backup_config();
    let backed = archives[0].this && c.last.as_ref().is_some_and(|l| l.ok && now.saturating_sub(l.at) < 7 * DAY_MS);
    if backed {
        return None;
    }
    // A phone or tablet has no backup to set up.
    let phone = archives[0].doc.kind == "ios";
    let name = if !archives[0].doc.name.is_empty() { archives[0].doc.name.as_str() } else if phone { "iOS" } else { tr("데스크톱") };
    let help = if phone { tr("컴퓨터에 Gleanash를 설치하고 이 스크랩북에 연결하면 모든 원본이 그 컴퓨터로 복사됩니다.") } else { tr("다른 컴퓨터에도 Gleanash를 설치해 연결하거나, 그 컴퓨터에서 백업을 설정하세요.") };
    Some(format!("{} {help}", trf!("원본은 보관 기기 '{0}'에만 있습니다. 그 기기를 잃으면 원본도 잃습니다.", name)))
}

fn archive_notice(s: &Session, now: u64) {
    let mut c = s.backup_config();
    if now < c.archive_notice_until {
        return;
    }
    if let Some(text) = archive_warning(s, now) {
        c.archive_notice_until = now + 30 * DAY_MS;
        if save(&s.app, &s.dir(), &c).is_ok() {
            s.emit(crate::backend::Reply::Notice(text));
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- the backup key

impl Session {
    /// The backup key BK of the current key epoch: in the
    /// password bundle (`bk`, under the library key of its base epoch) when the bundle's base is the
    /// current epoch, else in the library record's field `bk.<epoch id>` (a rekey's issuer wrote it).
    /// None: not made yet for this epoch.
    pub(crate) fn current_bk(&self) -> Option<Key> {
        let at = self.epoch_id();
        let dk = *self.data_key().get(at.n as usize)?;
        if let Some(kb) = self.store().keys().ok().filter(|b| !b.bk.is_empty() && (b.e, &b.eid) == (at.n, &at.id)) {
            return crypto::open_bk(&dk, &kb.bk);
        }
        if at.n == 0 {
            return None;
        }
        let doc = self.library_doc()?;
        crypto::open_bk(&dk, doc.get(&crypto::bk_field(&at.id))?.as_str()?)
    }

    /// The backup key, made if the library has none for this epoch. Made without the password it is
    /// sealed under the library key only (a member knows it); the password wraps it later.
    pub(crate) fn ensure_bk(&self) -> Res<Key> {
        if let Some(k) = self.current_bk() {
            return Ok(k);
        }
        let at = self.epoch_id();
        let dk = *self.data_key().get(at.n as usize).ok_or("no library key")?;
        let bk: Key = crypto::random();
        let sealed = crypto::seal_bk(&dk, &bk);
        let kb = self.store().keys().map_err(|e| e.to_string())?;
        if (kb.e, &kb.eid) == (at.n, &at.id) {
            // A wrapped key beside no key of the same bundle cannot be this one's.
            self.commit_bundle(&KeyBundle { bk: sealed, wrapped_bk: String::new(), ..kb })?;
        } else {
            self.edit_meta_pub(LIBRARY, kind::META, &mut |m, c, now| {
                m.set(&crypto::bk_field(&at.id), sealed.clone().into(), c, now);
                Ok(())
            })?;
        }
        self.current_bk().ok_or_else(|| "the backup key was not kept".to_string())
    }

    /// `nb` (a bundle of the current epoch under `password`) with the backup key in it: wrapped under
    /// the password and sealed under the library key of the bundle's epoch. A new password change
    /// carries it, so the phone's and the desktop's are the same (the web does the same).
    pub(crate) fn with_backup_key(&self, nb: KeyBundle, password: &str) -> KeyBundle {
        let bk = self.current_bk().unwrap_or_else(crypto::random);
        let ring = self.data_key();
        let base = ring.get(nb.e as usize).copied().unwrap_or_else(|| self.dk());
        crypto::bundle_with_bk(nb, password, &base, &bk)
    }

    /// The backup key under a password, for the manifest of a backup: the bundle's `wrapped_bk` when it
    /// wraps this epoch's key (the bundle's base is the current epoch). None: no password has wrapped it.
    pub(crate) fn bk_entry(&self, now: u64) -> Option<BkEntry> {
        let at = self.epoch_id();
        let kb = self.store().keys().ok()?;
        ((kb.e, &kb.eid) == (at.n, &at.id) && !kb.wrapped_bk.is_empty() && !kb.bk.is_empty()).then(|| BkEntry { at: now, salt: kb.salt, iter: kb.iter, wrapped_bk: kb.wrapped_bk })
    }

    /// Every backup key this device knows without a password: the current one, the bundle's, and the
    /// library record's `bk.<epoch id>` of every epoch this device's key ring opens.
    pub(crate) fn known_bks(&self) -> Vec<Key> {
        let ring = self.data_key();
        let mut out: Vec<Key> = vec![];
        let mut add = |k: Option<Key>| {
            if let Some(k) = k.filter(|k| !out.contains(k)) {
                out.push(k);
            }
        };
        add(self.current_bk());
        if let Some(kb) = self.store().keys().ok().filter(|b| !b.bk.is_empty()) {
            add(ring.get(kb.e as usize).and_then(|dk| crypto::open_bk(dk, &kb.bk)));
        }
        if let Some(doc) = self.library_doc() {
            for (_, v) in doc.fields.iter().filter(|(f, _)| f.starts_with("bk.")) {
                for dk in &ring {
                    add(v.as_str().and_then(|s| crypto::open_bk(dk, s)));
                }
            }
        }
        out
    }

    /// The backup key of a generation, from its seal in the manifest (`seal(DK_e, BK)`): the library key of
    /// its epoch, from this device's key ring. None: no seal, or this device has no key of that epoch.
    fn seal_bk_of(&self, info: &GenInfo) -> Option<Key> {
        let s = info.seal.as_ref()?;
        crypto::open_bk_for(self.data_key().get(s.n as usize)?, &s.eid, &s.sealed)
    }

    /// The keys that may open a generation of the backup folder `dest` without a password: those the library
    /// knows ([`Session::known_bks`]) and those the manifest's seals give.
    pub(crate) fn candidate_bks(&self, dest: &Path) -> Vec<Key> {
        let mut out = self.known_bks();
        for info in gleanash_store::backup::manifest(dest).map(|m| m.gens).unwrap_or_default().values() {
            if let Some(k) = self.seal_bk_of(info).filter(|k| !out.contains(k)) {
                out.push(k);
            }
        }
        out
    }

    /// The generation of `day` in the backup folder `dest`, opened with what this device has: the library
    /// record's backup key, then the manifest's `seal(DK, BK)` of that generation (through the key ring),
    /// then the scrapbook `password` (any it was put under). Of this
    /// library only.
    pub fn open_backup_generation(&self, dest: &Path, day: &str, password: Option<&str>) -> Res<Dump> {
        let mf = gleanash_store::backup::manifest(dest).ok_or_else(|| tr("그 폴더에는 다른 스크랩북이나 백업이 아닌 것이 있습니다").to_string())?;
        if mf.lib != self.lib_id() {
            return Err(tr("그 폴더에는 다른 스크랩북이나 백업이 아닌 것이 있습니다").into());
        }
        let bytes = gleanash_store::backup::read_gen(dest, day).map_err(|e| e.to_string())?;
        let open = |keys: &[Key]| keys.iter().find_map(|k| open_dump(k, &mf.lib, &bytes));
        if let Some(d) = open(&self.known_bks()) {
            return Ok(d);
        }
        if let Some(d) = mf.gens.get(day).and_then(|i| self.seal_bk_of(i)).and_then(|k| open(&[k])) {
            return Ok(d);
        }
        match password.filter(|p| !p.is_empty()) {
            Some(p) => open(&backup_keys(dest, p)).ok_or_else(|| tr("비밀번호가 틀렸습니다").to_string()),
            None => Err(tr("백업을 열지 못했습니다. 열쇠가 다르거나 파일이 손상되었습니다").into()),
        }
    }

    /// The scrapbook password given to put the backup key under it (`set_backup_with`, `backup_now_with`).
    /// Checked; with the key not under a password yet, the same password is set again with the key in the
    /// bundle (one commit; the other devices adopt it and the next password change carries it on).
    pub fn backup_password(&self, password: &str) -> Res<()> {
        let cur = self.store().keys().map_err(|e| e.to_string())?;
        let kr = crate::member::KeyRing::load(&self.dir());
        if crate::member::open_with_password(password, &self.lib_id(), &cur, &kr).ok().and_then(|r| r.last().copied()) != Some(self.dk()) {
            return Err(tr("지금 비밀번호가 틀렸습니다").into());
        }
        self.put_bk_under_password(password)
    }

    /// `password` is the scrapbook's (the caller has checked it): with the backup key not under a password yet
    /// (the bundle's `wrapped_bk` is empty), put it there. The bundle of the current epoch keeps its salt and
    /// its `wrapped_dk` and gains `wrapped_bk` under the same KEK; a bundle behind the epoch is made again.
    fn put_bk_under_password(&self, password: &str) -> Res<()> {
        let bk = self.ensure_bk()?;
        if self.bk_entry(0).is_some() {
            return Ok(());
        }
        let at = self.epoch_id();
        let kb = self.store().keys().map_err(|e| e.to_string())?;
        let kek = if (kb.e, &kb.eid) == (at.n, &at.id) && !kb.bk.is_empty() { crypto::kek(password, &kb.salt, kb.iter).filter(|_| crypto::iter_ok(kb.iter)) } else { None };
        let nb = match kek {
            Some(k) => KeyBundle { wrapped_bk: crypto::seal_bk(&k, &bk), ..kb },
            None => self.with_backup_key(self.password_bundle_for(password), password),
        };
        self.commit_bundle(&nb)
    }

    /// The device has just been given the scrapbook password (the window opened the folder with it, or made it,
    /// or checked it for another device): the backup key goes under it when it is not yet, so the next backup
    /// opens with the password and its old-format files can go. Best effort; nothing on a read-only store.
    pub fn password_given(&self, password: &str) {
        if password.is_empty() || self.store().is_read_only() || self.bk_entry(0).is_some() {
            return;
        }
        if let Err(e) = self.put_bk_under_password(password) {
            eprintln!("the backup key under the password: {e}");
        }
    }
}

// ---------------------------------------------------------------- the dump

pub(crate) const DUMP_VERSION: u32 = 1;
/// What a dump may inflate to: a small deflated stream must not name gigabytes.
const MAX_DUMP: u64 = 4 << 30;

/// A version sealed under a folder password, kept as it is (the backup key does not open it).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SealedVer {
    pub v: String,
    /// The vault record whose key sealed it.
    pub k: Option<String>,
}

/// One document of a dump: a record's merged plaintext (field stamps included), or, for an item of a
/// locked folder, the sealed versions as they were with the vault record's id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DumpDoc {
    pub id: String,
    /// `i` item (a mood board too), `f` folder, `v` lock setting.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sealed: Vec<SealedVer>,
}

/// An entry of "최근 삭제" as the frozen state had it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DumpRecent {
    pub id: String,
    pub kind: String,
    /// When it died on the device that made the backup (ms).
    pub at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sealed: Vec<SealedVer>,
}

/// The documents of one generation, in memory. No key, no dot, no vector, no tomb, no log,
/// no device or member record: nothing that lets a reader into the room.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dump {
    pub v: u32,
    pub lib: String,
    /// The scrapbook's name.
    pub name: String,
    /// When the state was frozen (ms).
    pub at: u64,
    pub docs: Vec<DumpDoc>,
    pub recent: Vec<DumpRecent>,
    /// The checksum of `docs` and `recent` ([`Dump::checksum`]).
    pub sum: String,
}

impl Dump {
    /// SHA-256 (hex) of the documents and the recently deleted, in the order they are in.
    pub fn checksum(&self) -> String {
        use sha2::Digest;
        let b = serde_json::to_vec(&(&self.docs, &self.recent)).unwrap_or_default();
        sha2::Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect()
    }
}

fn dump_aad(lib: &str) -> String {
    format!("gleanash:backup:{lib}")
}

/// The sealed bytes of a dump: JSON, deflated, then the segmented AES-GCM of files under BK.
pub fn seal_dump(bk: &Key, d: &Dump) -> Result<Vec<u8>, String> {
    let json = serde_json::to_vec(d).map_err(|e| e.to_string())?;
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&json).map_err(|e| e.to_string())?;
    let c = z.finish().map_err(|e| e.to_string())?;
    Ok(gleanash_fileseal::seal_bytes(bk, &dump_aad(&d.lib), &c))
}

/// The dump `bytes` hold, if `bk` opens it, it is whole, is of library `lib` and its checksum is right.
pub fn open_dump(bk: &Key, lib: &str, bytes: &[u8]) -> Option<Dump> {
    let c = gleanash_fileseal::open_bytes(bk, &dump_aad(lib), bytes).ok()?;
    let mut json = vec![];
    flate2::read::DeflateDecoder::new(&c[..]).take(MAX_DUMP).read_to_end(&mut json).ok()?;
    let d: Dump = serde_json::from_slice(&json).ok()?;
    (d.v == DUMP_VERSION && d.lib == lib && d.sum == d.checksum()).then_some(d)
}

/// The version `ver` of `rec` opened with the keys held: its folder key, or the library key of its epoch.
fn open_ver(keys: &crypto::Keys, rec: &Record, ver: &Version) -> Option<String> {
    let k = keys.for_version(ver.k.as_deref(), ver.e)?;
    crypto::open_record(k, &rec.kind, &rec.id, &ver.v)
}

/// A record as a dump holds it: its merged plaintext, or its sealed versions when a folder password
/// seals it. None: it cannot be opened with the keys held (not in the dump, and counted).
fn dump_of(keys: &crypto::Keys, r: &Record, fks: &mut HashMap<String, String>, open_locks: bool) -> Option<(Option<Value>, Vec<SealedVer>)> {
    let mut open = |rec: &Record, v: &Version| open_ver(keys, rec, v);
    // A plain archive writes the locked folders that are open here as the plain documents they are: an item
    // all of whose folder keys are held is not carried sealed (a closed folder's still is).
    let held = |v: &Version| v.k.as_ref().is_none_or(|k| keys.vaults.contains_key(k));
    match r.kind.as_str() {
        kind::ITEM if r.vers.iter().any(|v| v.k.is_some()) && !(open_locks && r.vers.iter().all(held)) => {
            let sealed: Vec<SealedVer> = r.vers.iter().filter(|v| v.k.is_some()).map(|v| SealedVer { v: v.v.clone(), k: v.k.clone() }).collect();
            Some((None, sealed))
        }
        kind::ITEM => {
            let d = merge::merge_item(&merge::decode::<ItemDoc>(r, &mut open)?)?;
            if !d.file.fk.is_empty() {
                fks.insert(r.id.clone(), d.file.fk.clone());
            }
            Some((serde_json::to_value(&d).ok(), vec![]))
        }
        kind::FOLDER => {
            let mut f = merge::merge_folder(&merge::decode::<FolderDoc>(r, &mut open)?)?;
            // The lock of an open folder is not carried by a plain archive: it comes back as an ordinary folder.
            if open_locks && f.lock.as_ref().is_some_and(|k| keys.vaults.contains_key(k)) {
                f.lock = None;
            }
            Some((serde_json::to_value(f).ok(), vec![]))
        }
        // Written once; the smallest dot decides otherwise (as the merged view does).
        merge::kind::VAULT => {
            let d = merge::decode::<VaultDoc>(r, &mut open)?.into_iter().min_by(|a, b| a.0.cmp(&b.0))?.1;
            Some((serde_json::to_value(&d).ok(), vec![]))
        }
        _ => None,
    }
}

/// What the live records of a state are as a dump holds them.
pub(crate) struct Docs {
    /// Items, folders and lock settings, sorted by kind and id.
    pub docs: Vec<DumpDoc>,
    /// The scrapbook's name.
    pub name: String,
    /// Records that could not be opened with the keys held (not in `docs`).
    pub skipped: u64,
    /// The file key of every item with a file.
    pub fks: HashMap<String, String>,
}

/// The documents of the live records `recs` opened with `keys`: merged plaintext, a locked folder's items as
/// the sealed versions they are.
pub(crate) fn docs_of<'a>(keys: &crypto::Keys, recs: impl Iterator<Item = &'a Record>) -> Docs {
    docs_of_with(keys, recs, false)
}

/// [`docs_of`]; with `open_locks` the locked folders whose keys `keys` holds are written open: their items
/// as plain documents, their lock settings left out (a plain archive).
pub(crate) fn docs_of_with<'a>(keys: &crypto::Keys, recs: impl Iterator<Item = &'a Record>, open_locks: bool) -> Docs {
    let mut out = Docs { docs: vec![], name: String::new(), skipped: 0, fks: HashMap::new() };
    for r in recs.filter(|r| r.is_live()) {
        if r.kind == kind::META && r.id == LIBRARY {
            let m = merge::decode::<MetaDoc>(r, &mut |rec, v| open_ver(keys, rec, v)).and_then(|s| merge::merge_meta(&s));
            out.name = m.and_then(|m| m.0.get("name").and_then(|v| v.as_str().map(String::from))).unwrap_or_default();
            continue;
        }
        if !["i", "f", "v"].contains(&r.kind.as_str()) {
            continue;
        }
        if open_locks && r.kind == kind::VAULT && keys.vaults.contains_key(&r.id) {
            continue;
        }
        match dump_of(keys, r, &mut out.fks, open_locks) {
            Some((doc, sealed)) => out.docs.push(DumpDoc { id: r.id.clone(), kind: r.kind.clone(), doc, sealed }),
            None => out.skipped += 1,
        }
    }
    out.docs.sort_by(|a, b| (&a.kind, &a.id).cmp(&(&b.kind, &b.id)));
    out
}

impl Session {
    /// The dump of a frozen state, not sealed: the documents and "recently deleted" as the state had them,
    /// the records that could not be opened (left out), and the file key of every item with an original.
    /// `open_locks`: a plain archive's (see [`docs_of_with`]).
    pub(crate) fn dump_state(&self, i: &DumpIn, open_locks: bool) -> (Dump, u64, HashMap<String, String>) {
        let keys = self.keys();
        let o = docs_of_with(&keys, i.rep.records(), open_locks);
        let mut d = Dump { v: DUMP_VERSION, lib: i.lib.to_string(), at: i.now, name: o.name, docs: o.docs, ..Default::default() };
        for k in i.kept {
            let r = Record { id: k.id.clone(), kind: k.kind.clone(), vers: k.vers.clone(), tombs: vec![] };
            if let Some((doc, sealed)) = dump_of(&keys, &r, &mut HashMap::new(), open_locks) {
                d.recent.push(DumpRecent { id: k.id.clone(), kind: k.kind.clone(), at: k.at, doc, sealed });
            }
        }
        d.sum = d.checksum();
        (d, o.skipped, o.fks)
    }

    /// The dump of a frozen state, sealed under `bk` (the store's `dump` hook). `fks` takes the file key
    /// of every item with an original, for the check of the copied originals.
    fn make_dump(&self, i: &DumpIn, bk: &Key, fks: &Mutex<HashMap<String, String>>) -> Result<DumpOut, String> {
        let (d, skipped, f) = self.dump_state(i, false);
        *lock(fks) = f;
        Ok(DumpOut { sealed: seal_dump(bk, &d)?, docs: d.docs.len() as u64, skipped, sum: d.sum })
    }
}

// ---------------------------------------------------------------- reading a backup

/// The documents of the generation `prev` that `new` changed or lost (a document of `new` that `prev` lacks is
/// not counted), of how many `prev` had: what a mass change is measured by.
pub fn dump_diff(prev: &Dump, new: &Dump) -> DumpDiff {
    let now: HashMap<(&str, &str), &DumpDoc> = new.docs.iter().map(|d| ((d.kind.as_str(), d.id.as_str()), d)).collect();
    let changed = prev.docs.iter().filter(|p| now.get(&(p.kind.as_str(), p.id.as_str())).is_none_or(|n| *n != *p)).count() as u64;
    DumpDiff { changed, total: prev.docs.len() as u64 }
}

/// The dated copies of the backup folder `dest` (whose manifest is `mf`), newest first.
pub fn generation_views(dest: &Path, mf: &gleanash_store::backup::Manifest) -> Vec<GenView> {
    generations(dest)
        .into_iter()
        .map(|(day, info)| {
            let pin = mf.pinned.get(&day).copied();
            GenView { docs: info.as_ref().map_or(0, |i| i.docs), at: info.as_ref().map_or(0, |i| i.at), pinned: pin.is_some(), until: pin.unwrap_or(0), day }
        })
        .collect()
}

/// The generations of a backup folder, newest first, with what the manifest says of each.
pub fn generations(dest: &Path) -> Vec<(String, Option<gleanash_store::gens::GenInfo>)> {
    gleanash_store::backup::list_gens(dest)
}

/// The generation of `day` opened with the backup key `bk`. Of the library the manifest names.
pub fn open_generation(dest: &Path, day: &str, bk: &Key) -> Res<Dump> {
    let lib = gleanash_store::backup::manifest(dest).map(|m| m.lib).unwrap_or_default();
    let bytes = gleanash_store::backup::read_gen(dest, day).map_err(|e| e.to_string())?;
    open_dump(bk, &lib, &bytes).ok_or_else(|| tr("백업을 열지 못했습니다. 열쇠가 다르거나 파일이 손상되었습니다").to_string())
}

/// Every backup key the password opens from the manifest (`bk`: old and new passwords both, the keys of
/// every generation of disconnected devices). Empty: the password opens none.
pub fn backup_keys(dest: &Path, password: &str) -> Vec<Key> {
    let Some(mf) = gleanash_store::backup::manifest(dest) else { return vec![] };
    let mut out: Vec<Key> = vec![];
    let mut kek_of: HashMap<(String, u32), Option<Key>> = HashMap::new();
    for e in &mf.bk {
        if !crypto::iter_ok(e.iter) {
            continue;
        }
        let k = kek_of.entry((e.salt.clone(), e.iter)).or_insert_with(|| crypto::kek(password, &e.salt, e.iter)).as_ref();
        if let Some(bk) = k.and_then(|k| crypto::open_bk(k, &e.wrapped_bk)) {
            if !out.contains(&bk) {
                out.push(bk);
            }
        }
    }
    out
}

/// The generation of `day` opened with the scrapbook password (any of the passwords the backup has been
/// under). A wrong password, or a generation whose key no password has wrapped (its backup was made
/// before the password was given), is the same answer.
pub fn open_generation_with_password(dest: &Path, day: &str, password: &str) -> Res<Dump> {
    let keys = backup_keys(dest, password);
    if keys.is_empty() {
        return Err(tr("비밀번호가 틀렸습니다").into());
    }
    let lib = gleanash_store::backup::manifest(dest).map(|m| m.lib).unwrap_or_default();
    let bytes = gleanash_store::backup::read_gen(dest, day).map_err(|e| e.to_string())?;
    keys.iter().find_map(|k| open_dump(k, &lib, &bytes)).ok_or_else(|| tr("비밀번호가 틀렸습니다").to_string())
}
