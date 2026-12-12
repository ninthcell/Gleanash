//! "이 날짜로 되돌리기" and "백업에서 원본 채우기":
//! put the open library back to what a dated generation of its backup holds, in the same room.
//!
//! * [`plan`] (pure) compares the documents of the generation with the library's merged ones: what
//!   changed since is "되돌림", what was alive then and is dead now is "다시 살림" (a put after the
//!   delete), what was made since stays as it is (counted only).
//! * [`Session::restore_plan`] is the preview, [`Session::restore_to`] the job, [`Session::fill_originals`]
//!   the originals step alone (a new PC added from a phone after the archive PC was lost).
//!
//! The write is an ordinary commit of new versions, 500 records at a time, sealed under today's key and
//! written as the document of the generation says, **field stamps as they were in the dump**. Nothing here
//! calls `Clock::observe` on a stamp of the library: a device that wrote the ceiling stamp
//! `(0xfff_ffff_ffff, 0xffff)` into every record would otherwise make this clock tick below it for good
//! (`core/src/hlc.rs`). A causal put replaces every sibling without comparing stamps, so the ceiling stamp
//! of a record that is put back is gone from its document.
//!
//! Originals come after the records, outside the commit (a blob write inside a commit hangs): a record
//! whose file key is not the one the library holds gets the sealed bytes that open with the generation's
//! key, found in the backup (`<id>.bin`, then the covered `<id>.<ms>.old`) or put aside in the library
//! (`<id>.bin.bad`). A copy put in before the record would not open with the current key and be put aside
//! again.

use crate::backup::{self, Dump, DumpDoc};
use crate::crypto::{self, Key, Keys};
use crate::i18n::tr;
use crate::session::{item_op, key_for, store_err_pub, Res, Session};
use gleanash_core::merge::{self, kind, FolderDoc, ItemDoc, Tree};
use gleanash_core::{Dot, Op, Record};
use gleanash_fileseal::Opener;
use gleanash_store::{now_ms, quarantine_path, BlobData, BlobKind};
use serde::Serialize;
use serde_json::Value;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Records written per commit.
pub const BATCH: usize = 500;
/// How long the generation saved just before a restore is kept (ms); a person may unpin it earlier.
pub const BEFORE_KEPT_MS: u64 = 90 * backup::DAY_MS;

/// What a record is: its kind (`i` item, mood board included; `f` folder) and id.
pub type At = (String, String);

/// What the library holds of a record now (a dead record is not in the map).
#[derive(Clone, Debug, PartialEq)]
pub enum Now {
    /// The merged document.
    Doc(Value),
    /// Sealed under a folder password that is not open here: its sealed versions, sorted.
    Locked(Vec<String>),
    /// Cannot be opened with the keys held.
    Unreadable,
}

/// What the generation holds of a record.
#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    /// The merged document (the sealed versions of a locked folder's item, opened, when the folder is open).
    Doc(Value),
    /// Sealed under a folder password that is not open here: its sealed versions, sorted.
    Locked(Vec<String>),
    Unreadable,
}

/// One record to write.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub kind: String,
    pub id: String,
    /// The document of the generation.
    pub doc: Value,
}

/// What a restore would do (before the keys of locked folders are looked at).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Records changed since the generation: written back as it had them.
    pub revert: Vec<Step>,
    /// Records alive then and dead now: written again (a put after the delete).
    pub revive: Vec<Step>,
    /// Records alive now that the generation does not have (made since, or dead in it): left as they are.
    pub newer_kept: usize,
    /// Records of a locked folder that is not open, whose state cannot be told or written.
    pub locked_skipped: usize,
    /// Records that cannot be opened (in the generation, or here now).
    pub unreadable: usize,
}

/// The plan: pure, so it is easy to test. `then` is the generation's documents of items and folders, `now`
/// the library's live ones. Devices, members and lock settings are never in either map.
pub fn plan(then: &BTreeMap<At, Then>, now: &BTreeMap<At, Now>) -> Plan {
    let mut p = Plan::default();
    for (at, t) in then {
        let step = |doc: &Value| Step { kind: at.0.clone(), id: at.1.clone(), doc: doc.clone() };
        match (t, now.get(at)) {
            (Then::Unreadable, _) | (_, Some(Now::Unreadable)) => p.unreadable += 1,
            (Then::Doc(d), None) => p.revive.push(step(d)),
            (Then::Doc(d), Some(Now::Doc(c))) => {
                if d != c {
                    p.revert.push(step(d));
                }
            }
            (Then::Doc(_), Some(Now::Locked(_))) => p.locked_skipped += 1,
            (Then::Locked(_), None | Some(Now::Doc(_))) => p.locked_skipped += 1,
            (Then::Locked(a), Some(Now::Locked(b))) => {
                if a != b {
                    p.locked_skipped += 1;
                }
            }
        }
    }
    p.newer_kept = now.keys().filter(|k| !then.contains_key(*k)).count();
    p
}

/// A device that wrote what a restore would replace and is still a member of this generation.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BlockedDevice {
    pub id: String,
    pub member: String,
    pub name: String,
}

/// Why the restore cannot start yet.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Blocked {
    /// `member`: a device that overwrote records is still connected (disconnect it first);
    /// `following`: a disconnect is still being followed; `today`: the generation is today's.
    pub reason: String,
    pub devices: Vec<BlockedDevice>,
    /// The sentence for the person.
    pub text: String,
}

/// The preview (`restore_plan`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PlanView {
    pub day: String,
    /// When the generation was frozen (ms).
    pub at: u64,
    pub revert: usize,
    pub revive: usize,
    pub newer_kept: usize,
    /// Originals the generation's records need that no source has (nothing in the library or the backup opens).
    pub originals_missing: usize,
    pub locked_skipped: usize,
    pub unreadable: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<Blocked>,
}

/// What a restore did (`restore_to`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RestoreResult {
    pub day: String,
    pub reverted: usize,
    pub revived: usize,
    pub newer_kept: usize,
    pub originals_filled: usize,
    pub originals_missing: usize,
    pub previews_filled: usize,
    pub locked_skipped: usize,
    pub unreadable: usize,
    /// The generation holding the state from just before (pinned), "" when nothing had to be done.
    pub before: String,
    /// Stopped between two batches (what was written is kept; run it again to finish).
    pub cancelled: bool,
    /// The sentence for the person.
    pub text: String,
}

/// What `fill_originals` did.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FillResult {
    pub filled: usize,
    /// Still not here: in no backup copy either.
    pub missing: usize,
    pub cancelled: bool,
    pub text: String,
}

/// Why a restore did not run.
#[derive(Clone, Debug, PartialEq)]
pub enum RestoreError {
    Blocked(Blocked),
    Msg(String),
}

impl From<String> for RestoreError {
    fn from(e: String) -> RestoreError {
        RestoreError::Msg(e)
    }
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RestoreError::Blocked(b) => f.write_str(&b.text),
            RestoreError::Msg(m) => f.write_str(m),
        }
    }
}

type R<T> = Result<T, RestoreError>;

/// The report of a long step: phase (`backup`, `records`, `originals`, `previews`), done, total.
pub type Progress<'a> = &'a dyn Fn(&str, usize, usize);

/// The sentences a caller compares an error with.
pub fn text_password_needed() -> &'static str {
    tr("이 날짜의 사본을 열려면 스크랩북 비밀번호가 필요합니다")
}
pub fn text_wrong_password() -> &'static str {
    tr("비밀번호가 틀렸습니다")
}

/// A record to find the original of: its id, the file key to open it with, and what its preview is.
#[derive(Clone, Debug, PartialEq)]
struct Target {
    id: String,
    fk: String,
    /// The record has a file of its own (not a clip, a link or a board).
    original: bool,
    /// The record has a preview, and is a picture (one that can be drawn again from the original).
    thumb: bool,
    image: bool,
}

/// What `prepare` made of the library and the generation.
struct Prepared {
    plan: Plan,
    /// The file key of each item now.
    cur_fk: HashMap<String, String>,
    /// The devices whose dots stand on each live record now.
    devs: BTreeMap<At, Vec<String>>,
}

fn sorted_vers(r: &Record) -> Vec<String> {
    let mut v: Vec<String> = r.vers.iter().map(|x| x.v.clone()).collect();
    v.sort();
    v
}

fn norm<T: serde::de::DeserializeOwned + Serialize>(v: &Value) -> Option<Value> {
    serde_json::to_value(serde_json::from_value::<T>(v.clone()).ok()?).ok()
}

impl Session {
    /// A record as the library holds it now.
    fn now_of(&self, keys: &Keys, open: &BTreeSet<String>, r: &Record) -> Now {
        let mut open_v = |rec: &Record, v: &gleanash_core::Version| self.open_ver(keys, rec, v);
        let doc = match r.kind.as_str() {
            kind::ITEM => {
                if !merge::readable(&r.vers, open) {
                    return Now::Locked(sorted_vers(r));
                }
                merge::decode::<ItemDoc>(r, &mut open_v).and_then(|s| merge::merge_item(&s)).and_then(|d| serde_json::to_value(&d).ok())
            }
            _ => merge::decode::<FolderDoc>(r, &mut open_v).and_then(|s| merge::merge_folder(&s)).and_then(|d| serde_json::to_value(&d).ok()),
        };
        doc.map_or(Now::Unreadable, Now::Doc)
    }

    /// A document of the generation, with the folder keys open here applied to a locked folder's item.
    fn then_of(&self, keys: &Keys, d: &DumpDoc) -> Option<Then> {
        match d.kind.as_str() {
            kind::FOLDER => Some(d.doc.as_ref().and_then(norm::<FolderDoc>).map_or(Then::Unreadable, Then::Doc)),
            kind::ITEM => {
                if let Some(v) = &d.doc {
                    return Some(norm::<ItemDoc>(v).map_or(Then::Unreadable, Then::Doc));
                }
                let mut vs: Vec<String> = d.sealed.iter().map(|s| s.v.clone()).collect();
                vs.sort();
                // Every folder key open here: the sealed versions open and merge as the library's do.
                let sibs: Option<Vec<(Dot, ItemDoc)>> = d
                    .sealed
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let key = keys.vaults.get(s.k.as_deref()?)?;
                        let plain = crypto::open_record(key, kind::ITEM, &d.id, &s.v)?;
                        Some((Dot::new("", i as u64), serde_json::from_str::<ItemDoc>(&plain).ok()?))
                    })
                    .collect();
                Some(match sibs.filter(|s| !s.is_empty()).and_then(|s| merge::merge_item(&s)).and_then(|m| serde_json::to_value(&m).ok()) {
                    Some(v) => Then::Doc(v),
                    None => Then::Locked(vs),
                })
            }
            _ => None,
        }
    }

    /// Compare the generation with the library as it is now.
    fn prepare(&self, dump: &Dump) -> Prepared {
        let keys = self.keys();
        let open: BTreeSet<String> = keys.vaults.keys().cloned().collect();
        let recs: Vec<Record> = self.store.with(|rep| rep.records().filter(|r| r.is_live() && (r.kind == kind::ITEM || r.kind == kind::FOLDER)).cloned().collect());
        let mut now: BTreeMap<At, Now> = BTreeMap::new();
        let mut cur_fk = HashMap::new();
        let mut devs: BTreeMap<At, Vec<String>> = BTreeMap::new();
        for r in &recs {
            let n = self.now_of(&keys, &open, r);
            if let (kind::ITEM, Now::Doc(v)) = (r.kind.as_str(), &n) {
                cur_fk.insert(r.id.clone(), v.get("fk").and_then(|f| f.as_str()).unwrap_or("").to_string());
            }
            let at = (r.kind.clone(), r.id.clone());
            devs.insert(at.clone(), r.vers.iter().map(|v| v.dot.dev.clone()).collect::<BTreeSet<_>>().into_iter().collect());
            now.insert(at, n);
        }
        let then: BTreeMap<At, Then> = dump.docs.iter().filter_map(|d| self.then_of(&keys, d).map(|t| ((d.kind.clone(), d.id.clone()), t))).collect();
        let mut p = plan(&then, &now);
        // A record whose key is not open here cannot be written (an item in a closed locked folder, as the
        // folders will be after the restore).
        let tree = self.store.with(|rep| {
            let mut fs = self.folder_docs_pub(&keys, rep);
            for s in p.revert.iter().chain(&p.revive).filter(|s| s.kind == kind::FOLDER) {
                if let Ok(d) = serde_json::from_value::<FolderDoc>(s.doc.clone()) {
                    fs.insert(s.id.clone(), (d, 1));
                }
            }
            Tree::build(&fs)
        });
        let mut skipped = 0;
        let mut keep = |s: &Step| {
            let ok = s.kind != kind::ITEM || serde_json::from_value::<ItemDoc>(s.doc.clone()).is_ok_and(|d| keys.get(key_for(&tree, &d).as_deref()).is_some());
            skipped += usize::from(!ok);
            ok
        };
        p.revert.retain(&mut keep);
        p.revive.retain(&mut keep);
        p.locked_skipped += skipped;
        Prepared { plan: p, cur_fk, devs }
    }

    /// The backup folder and the generation of `day` opened: with the keys this device holds, else the password.
    fn open_target(&self, day: &str, password: Option<&str>) -> Res<(PathBuf, Dump)> {
        let c = self.backup_config();
        if c.dest.is_empty() {
            return Err(tr("백업 폴더를 먼저 정하세요").into());
        }
        let dest = PathBuf::from(&c.dest);
        let Some(mf) = gleanash_store::backup::manifest(&dest).filter(|m| m.fmt >= gleanash_store::backup::FORMAT) else {
            return Err(tr("이 폴더에는 날짜별 사본이 없습니다. 지금 백업을 한 번 하면 만들어집니다").into());
        };
        if mf.lib != self.lib_id() {
            return Err(tr("이 백업은 다른 스크랩북의 것입니다").into());
        }
        if !backup::generations(&dest).iter().any(|g| g.0 == day) {
            return Err(tr("그 날짜의 사본이 없습니다").into());
        }
        let lib = self.lib_id();
        let bytes = gleanash_store::backup::read_gen(&dest, day).map_err(|e| e.to_string())?;
        let mut keys = self.candidate_bks(&dest);
        let pw = password.filter(|p| !p.is_empty());
        if let Some(p) = pw {
            keys.extend(backup::backup_keys(&dest, p));
        }
        match keys.iter().find_map(|k| backup::open_dump(k, &lib, &bytes)) {
            Some(d) => Ok((dest, d)),
            None if pw.is_some() => Err(text_wrong_password().into()),
            None => Err(text_password_needed().into()),
        }
    }

    /// Why the restore must wait: a disconnect is still followed, or a device that wrote what would be
    /// replaced is still a member of this generation (its later writes would meet the restore: §1.6).
    fn blocked(&self, p: &Prepared) -> Option<Blocked> {
        let mf = self.member_file();
        if mf.follow.is_some() || mf.issuing.is_some() {
            return Some(Blocked { reason: "following".into(), devices: vec![], text: tr("기기 연결 끊기를 마무리하는 중입니다. 끝난 뒤에 되돌리세요").into() });
        }
        let wrote: BTreeSet<&String> = p.plan.revert.iter().filter_map(|s| p.devs.get(&(s.kind.clone(), s.id.clone()))).flatten().collect();
        if wrote.is_empty() {
            return None;
        }
        let members = self.members();
        let devices: Vec<BlockedDevice> = self
            .info_devices()
            .into_iter()
            .filter(|d| !d.this && wrote.contains(&d.id))
            .filter_map(|d| {
                let m = d.member.clone().filter(|m| members.contains_key(m))?;
                Some(BlockedDevice { id: d.id.clone(), member: m, name: d.doc.name.clone() })
            })
            .collect();
        if devices.is_empty() {
            return None;
        }
        let names: Vec<String> = devices.iter().map(|d| if d.name.is_empty() { tr("다른 기기").to_string() } else { d.name.clone() }).collect();
        let text = trf!("그 날짜 뒤 기록을 바꾼 기기가 아직 연결되어 있습니다: {0}. 먼저 그 기기의 연결을 끊으세요", names.join(", "));
        Some(Blocked { reason: "member".into(), devices, text })
    }

    fn today_blocked() -> Blocked {
        Blocked { reason: "today".into(), devices: vec![], text: tr("오늘의 사본은 되돌리기 직전 상태로 바뀌어 쓸 수 없습니다. 어제 이전 날짜를 고르세요").into() }
    }

    /// The records a restore brings back with files: the ones whose file key is not the library's now, and the
    /// ones that are alive again.
    fn targets_of(&self, p: &Prepared) -> Vec<Target> {
        let item = |s: &Step| -> Option<Target> {
            if s.kind != kind::ITEM {
                return None;
            }
            let d: ItemDoc = serde_json::from_value(s.doc.clone()).ok()?;
            let (original, thumb) = (d.file.has_original(), d.file.has_preview());
            (original || thumb).then(|| Target { id: s.id.clone(), fk: d.file.fk.clone(), original, thumb, image: d.file.mime.starts_with("image/") && d.file.size <= crate::session::session_files::INLINE_IMPORT })
        };
        let changed = |s: &&Step| p.cur_fk.get(&s.id).is_none_or(|f| *f != s.doc.get("fk").and_then(|f| f.as_str()).unwrap_or(""));
        p.plan.revert.iter().filter(changed).chain(p.plan.revive.iter()).filter_map(item).collect()
    }

    // ------------------------------------------------------------ the preview

    /// What `restore_to(day)` would do (`restore_plan`).
    pub fn restore_plan(&self, day: &str, password: Option<&str>) -> R<PlanView> {
        let (dest, dump) = self.open_target(day, password)?;
        let p = self.prepare(&dump);
        let blocked = if day == backup::local_day() { Some(Self::today_blocked()) } else { self.blocked(&p) };
        let originals_missing = self.targets_of(&p).into_iter().filter(|t| t.original && self.find_original(&dest, &t.id, &t.fk, false).is_none()).count();
        Ok(PlanView { day: day.into(), at: dump.at, revert: p.plan.revert.len(), revive: p.plan.revive.len(), newer_kept: p.plan.newer_kept, originals_missing, locked_skipped: p.plan.locked_skipped, unreadable: p.plan.unreadable, blocked })
    }

    // ------------------------------------------------------------ the restore

    /// Put the library back to the generation of `day`. Saves and pins the present state first ("되돌리기
    /// 전"), writes the records in batches, then the originals and previews the records need.
    pub fn restore_to(&self, day: &str, password: Option<&str>, cancel: &AtomicBool, progress: Progress) -> R<RestoreResult> {
        if day == backup::local_day() {
            return Err(RestoreError::Blocked(Self::today_blocked()));
        }
        let (dest, dump) = self.open_target(day, password)?;
        let p = self.prepare(&dump);
        if let Some(b) = self.blocked(&p) {
            return Err(RestoreError::Blocked(b));
        }
        let mut res = RestoreResult { day: day.into(), newer_kept: p.plan.newer_kept, locked_skipped: p.plan.locked_skipped, unreadable: p.plan.unreadable, ..Default::default() };
        if p.plan.revert.is_empty() && p.plan.revive.is_empty() {
            res.text = restore_text(&res);
            return Ok(res);
        }
        // The state as it is, saved and pinned: a restore can be undone.
        progress("backup", 0, 1);
        let before = self.backup_now_day(password, &backup::local_day())?;
        if !before.ok {
            return Err(trf!("되돌리기 전 상태를 백업하지 못해 되돌리지 않았습니다: {0}", before.text).into());
        }
        // No other backup copies a half-restored state meanwhile.
        let _hold = self.safety.backup_lock.lock().unwrap_or_else(|e| e.into_inner());
        gleanash_store::backup::pin_gen(&dest, &before.gen, now_ms() + BEFORE_KEPT_MS).map_err(|e| e.to_string())?;
        res.before = before.gen.clone();
        progress("backup", 1, 1);
        // What arrived meanwhile counts: compare again.
        let p = self.prepare(&dump);
        if let Some(b) = self.blocked(&p) {
            return Err(RestoreError::Blocked(b));
        }
        res.newer_kept = p.plan.newer_kept;
        res.locked_skipped = p.plan.locked_skipped;
        res.unreadable = p.plan.unreadable;
        let targets = self.targets_of(&p);
        let steps: Vec<(&Step, bool)> = p.plan.revert.iter().map(|s| (s, false)).chain(p.plan.revive.iter().map(|s| (s, true))).collect();
        // Folders first: the keys of the items are chosen from the folders they will be in.
        let folders: BTreeMap<String, FolderDoc> = steps.iter().filter(|(s, _)| s.kind == kind::FOLDER).filter_map(|(s, _)| Some((s.id.clone(), serde_json::from_value(s.doc.clone()).ok()?))).collect();
        let mut done = 0;
        for chunk in steps.chunks(BATCH) {
            if cancel.load(Ordering::Relaxed) {
                res.cancelled = true;
                break;
            }
            progress("records", done, steps.len());
            let (a, b) = self.put_steps(chunk, &folders)?;
            res.reverted += a;
            res.revived += b;
            done += chunk.len();
            self.refresh();
        }
        progress("records", done, steps.len());
        if !res.cancelled {
            let (filled, missing) = self.fill_all(&dest, &targets, cancel, progress)?;
            res.originals_filled = filled;
            res.originals_missing = missing;
            res.previews_filled = self.fill_previews(&dest, &targets, cancel, progress)?;
            res.cancelled = cancel.load(Ordering::Relaxed);
        }
        progress("done", 1, 1);
        res.text = restore_text(&res);
        Ok(res)
    }

    /// One commit of the records of `chunk`: a new version each, replacing every sibling, as the document of the
    /// generation says (stamps untouched). `(reverted, revived)` actually written.
    fn put_steps(&self, chunk: &[(&Step, bool)], folders: &BTreeMap<String, FolderDoc>) -> Res<(usize, usize)> {
        let keys = self.keys();
        let counts = Cell::new((0, 0));
        self.commit_with_log(|rep| -> Res<(Vec<Op>, HashMap<String, String>, HashMap<String, Vec<gleanash_core::member::carry::EditOp>>)> {
            counts.set((0, 0));
            let mut fs = self.folder_docs_pub(&keys, rep);
            fs.extend(folders.iter().map(|(id, d)| (id.clone(), (d.clone(), 1))));
            let tree = Tree::build(&fs);
            let mut ops = vec![];
            for (s, revive) in chunk {
                let cur = rep.record(&s.id);
                // A revert wants it alive and a revive dead (it may have changed since the plan); never another kind.
                if cur.is_some_and(|r| r.kind != s.kind) || cur.is_some_and(|r| r.is_live()) == *revive {
                    continue;
                }
                let op = if s.kind == kind::FOLDER {
                    let d: FolderDoc = serde_json::from_value(s.doc.clone()).map_err(|e| e.to_string())?;
                    Op::Put { id: s.id.clone(), kind: kind::FOLDER.into(), v: crypto::seal_record(&keys.dk, kind::FOLDER, &s.id, &serde_json::to_vec(&d).map_err(|e| e.to_string())?), k: None }
                } else {
                    let d: ItemDoc = serde_json::from_value(s.doc.clone()).map_err(|e| e.to_string())?;
                    match item_op(&keys, &s.id, &d, key_for(&tree, &d).as_deref()) {
                        Ok(op) => op,
                        Err(_) => continue, // its folder is closed: not written
                    }
                };
                let c = counts.get();
                counts.set(if *revive { (c.0, c.1 + 1) } else { (c.0 + 1, c.1) });
                ops.push(op);
            }
            Ok((ops, HashMap::new(), HashMap::new()))
        })
        .map_err(store_err_pub)??;
        Ok(counts.get())
    }

    // ------------------------------------------------------------ originals and previews

    /// A copy of the original of record `id` that opens with `fk`: the one the library holds, else the backup's
    /// (`<id>.bin`, then the covered `.old` ones, newest first), else the one the library put aside. `full`:
    /// every segment is checked (before a copy is put in); else the first one (a preview of the plan).
    fn find_original(&self, dest: &Path, id: &str, fk: &str, full: bool) -> Option<Source> {
        let key = crypto::b64d(fk).and_then(|b| crypto::key_from(&b))?;
        let aad = crypto::file_aad(id, "original");
        if self.store.has_blob(id, BlobKind::Original) {
            if let Ok(BlobData::File(f)) = self.store.open_blob(id, BlobKind::Original) {
                if opens(&f, &key, &aad, false) {
                    return Some(Source::Held);
                }
            }
        }
        let mut from = vec![gleanash_store::original_path(dest, id)];
        from.extend(gleanash_store::backup::old_copies(dest, id).into_iter().map(|c| c.1));
        from.push(quarantine_path(&self.dir(), id, BlobKind::Original));
        from.into_iter().find(|p| std::fs::File::open(p).is_ok_and(|f| opens(&f, &key, &aad, full))).map(Source::Copy)
    }

    /// Put in the originals of `targets` that do not open here. `(filled, still missing)`.
    fn fill_all(&self, dest: &Path, targets: &[Target], cancel: &AtomicBool, progress: Progress) -> Res<(usize, usize)> {
        let mut filled: Vec<&Target> = vec![];
        let mut missing = 0;
        let originals: Vec<&Target> = targets.iter().filter(|t| t.original).collect();
        for (i, t) in originals.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Ok((filled.len(), missing));
            }
            progress("originals", i, originals.len());
            match self.fill_one(dest, &t.id, &t.fk)? {
                Fill::Had => {}
                Fill::Put => filled.push(t),
                Fill::None => missing += 1,
            }
        }
        // The merge after the records re-checks a re-keyed item's files in the background and puts aside one
        // that does not open: a check that began before a copy was put in may do that to the new copy. Once more.
        if !filled.is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(250));
            for t in &filled {
                self.fill_one(dest, &t.id, &t.fk)?;
            }
        }
        progress("originals", originals.len(), originals.len());
        Ok((filled.len(), missing))
    }

    fn fill_one(&self, dest: &Path, id: &str, fk: &str) -> Res<Fill> {
        match self.find_original(dest, id, fk, true) {
            Some(Source::Held) => Ok(Fill::Had),
            Some(Source::Copy(p)) => {
                let mut f = std::fs::File::open(&p).map_err(|e| e.to_string())?;
                self.store.put_original(id, &mut f).map_err(|e| e.to_string())?;
                self.emit(crate::backend::Reply::BlobArrived(id.to_string()));
                Ok(Fill::Put)
            }
            None => Ok(Fill::None),
        }
    }

    /// The previews of `targets` that do not open with their key: the backup's pack has them, or they are drawn
    /// again from the original that is here.
    fn fill_previews(&self, dest: &Path, targets: &[Target], cancel: &AtomicBool, progress: Progress) -> Res<usize> {
        let want: Vec<&Target> = targets.iter().filter(|t| t.thumb && !t.fk.is_empty()).collect();
        if want.is_empty() {
            return Ok(0);
        }
        let ids: Vec<String> = want.iter().map(|t| t.id.clone()).collect();
        let packed: HashMap<String, Vec<u8>> = gleanash_store::backup::read_previews(dest, &ids).into_iter().collect();
        let mut n = 0;
        for (i, t) in want.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            progress("previews", i, want.len());
            let Some(key) = crypto::b64d(&t.fk).and_then(|b| crypto::key_from(&b)) else { continue };
            let aad = crypto::file_aad(&t.id, "thumb");
            if let Ok(BlobData::Mem(b)) = self.store.open_blob(&t.id, BlobKind::Thumb) {
                if gleanash_fileseal::open_bytes(&key, &aad, &b).is_ok() {
                    continue;
                }
            }
            if let Some(b) = packed.get(&t.id).filter(|b| gleanash_fileseal::open_bytes(&key, &aad, b).is_ok()) {
                self.store.put_preview(&t.id, b).map_err(|e| e.to_string())?;
                n += 1;
                continue;
            }
            // From the original, when it is a picture and is here now.
            if !t.image {
                continue;
            }
            let Ok(BlobData::File(f)) = self.store.open_blob(&t.id, BlobKind::Original) else { continue };
            let Some(plain) = Opener::new(f, &key, &crypto::file_aad(&t.id, "original")).ok().and_then(|o| o.read_all().ok()) else { continue };
            if let Some((thumb, ..)) = crate::backend::make_preview(&plain) {
                self.store.put_preview(&t.id, &crypto::seal_file(&key, &t.id, "thumb", &thumb)).map_err(|e| e.to_string())?;
                n += 1;
            }
        }
        progress("previews", want.len(), want.len());
        Ok(n)
    }

    /// "백업에서 원본 채우기": put in the originals this device lacks from the backup folder, the ones that open
    /// with the key the record holds now. `day` and `password` are for a generation to be checked first (a
    /// wrong password is told); the originals themselves are sealed under the records' own keys.
    pub fn fill_originals(&self, day: Option<&str>, password: Option<&str>, cancel: &AtomicBool, progress: Progress) -> R<FillResult> {
        let c = self.backup_config();
        if c.dest.is_empty() {
            return Err(tr("백업 폴더를 먼저 정하세요").to_string().into());
        }
        let dest = PathBuf::from(&c.dest);
        if let Some(d) = day.filter(|d| !d.is_empty()) {
            self.open_target(d, password)?;
        }
        let targets: Vec<Target> = self
            .missing_originals()
            .into_iter()
            .filter_map(|id| self.item_of(&id).map(|i| Target { id: id.clone(), fk: i.fk.clone(), original: true, thumb: false, image: false }))
            .collect();
        let (filled, missing) = self.fill_all(&dest, &targets, cancel, progress)?;
        let mut r = FillResult { filled, missing, cancelled: cancel.load(Ordering::Relaxed), text: String::new() };
        r.text = fill_text(&r);
        Ok(r)
    }
}

enum Source {
    /// The library's own copy opens.
    Held,
    Copy(PathBuf),
}

enum Fill {
    Had,
    Put,
    None,
}

/// Does `f` open with `key`? `full`: every segment; else the first one is enough.
fn opens(f: &std::fs::File, key: &Key, aad: &str, full: bool) -> bool {
    if full {
        return gleanash_fileseal::verify(f, key, aad).is_ok();
    }
    Opener::new(f, key, aad).is_ok_and(|o| o.is_legacy() || o.is_empty() || o.segment(0).is_ok())
}

fn restore_text(r: &RestoreResult) -> String {
    let mut s = trf!("바뀐 기록 {0}개를 되돌리고 지워진 {1}개를 되살렸습니다. 그 날짜 뒤 새로 생긴 {2}개는 그대로 두었습니다.", r.reverted, r.revived, r.newer_kept);
    if r.originals_filled > 0 {
        s += &format!(" {}", trf!("원본 {0}개를 백업에서 다시 채웠습니다.", r.originals_filled));
    }
    if r.originals_missing > 0 {
        s += &format!(" {}", trf!("원본 {0}개는 백업에서 찾지 못했습니다. 다른 기기에서 받아 옵니다.", r.originals_missing));
    }
    if r.locked_skipped > 0 {
        s += &format!(" {}", trf!("잠긴 폴더의 {0}개는 건너뛰었습니다. 그 폴더를 연 뒤 다시 되돌리세요.", r.locked_skipped));
    }
    if r.unreadable > 0 {
        s += &format!(" {}", trf!("열 수 없는 {0}개는 건너뛰었습니다.", r.unreadable));
    }
    if r.cancelled {
        s += &format!(" {}", tr("중간에 멈췄습니다. 다시 하면 이어서 합니다."));
    }
    if !r.before.is_empty() {
        s += &format!(" {}", trf!("되돌리기 전 상태는 {0} 사본으로 남겨 두었습니다.", r.before));
    }
    s
}

fn fill_text(r: &FillResult) -> String {
    let mut s = if r.filled > 0 { trf!("원본 {0}개를 백업에서 채웠습니다.", r.filled) } else { tr("백업에서 채울 원본이 없습니다.").to_string() };
    if r.missing > 0 {
        s += &format!(" {}", trf!("{0}개는 백업에서도 찾지 못했습니다. 다른 기기에서 받아 옵니다.", r.missing));
    }
    if r.cancelled {
        s += &format!(" {}", tr("중간에 멈췄습니다. 다시 하면 이어서 합니다."));
    }
    s
}
