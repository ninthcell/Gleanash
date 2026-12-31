//! Data safety on the desktop: out of space (§1),
//! recently deleted (§2), and the session's side of backup and restore
//! (`backup.rs`). Kept out of `session.rs`: the session only holds a
//! [`SafetyState`] and calls [`tick`] from its watcher.

use crate::crypto;
use crate::i18n::tr;
use crate::session::{Res, Session};
use gleanash_core::merge::{self, kind, FolderDoc, ItemDoc, Tree};
use gleanash_core::{Op, Record};
use gleanash_store::{now_ms, Full, Kept};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the session remembers between ticks.
#[derive(Default)]
pub struct SafetyState {
    /// The "no space" episode already told about (drive), if any.
    told_full: Mutex<Option<String>>,
    /// Scheduled backups (backup.rs): when to look again, one at a time.
    pub(crate) next_check: Mutex<u64>,
    pub(crate) backing_up: std::sync::atomic::AtomicBool,
    /// One backup at a time: "지금 백업" and a scheduled one never copy into the same folder together.
    pub(crate) backup_lock: Mutex<()>,
}

// ---------------------------------------------------------------- §1 out of space

/// The space state for the window (`space` command, the banner).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SpaceState {
    /// Out of space: the drive, what failed, bytes needed, free bytes.
    pub full: Option<FullView>,
    /// Opened read-only (the disk was full when it was opened).
    pub read_only: bool,
    /// A change is shown here but not saved yet (waits for space).
    pub unsaved: bool,
    /// The sentence for the banner ("" when all is well).
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FullView {
    pub drive: String,
    pub what: String,
    pub need: u64,
    pub free: Option<u64>,
}

fn mb(n: u64) -> String {
    format!("{}", n.div_ceil(1024 * 1024).max(1))
}

/// The person's sentence for a full drive: which drive, how much to free.
pub fn full_text(f: &Full, read_only: bool) -> String {
    let need = mb(f.need.max(gleanash_store::SPACE_MARGIN));
    if read_only {
        trf!("{0} 드라이브에 공간이 없어 스크랩북을 읽기 전용으로 열었습니다. {1} MB 이상 비운 뒤 다시 여세요", f.drive, need)
    } else {
        trf!("{0} 드라이브에 공간이 없어 저장과 받기를 멈췄습니다. {1} MB 이상 비우면 이어서 저장합니다", f.drive, need)
    }
}

impl Session {
    pub fn space(&self) -> SpaceState {
        let st = self.store().status();
        let full = self.store().full();
        let read_only = st.read_only;
        let text = match (&full, read_only) {
            (Some(f), ro) => full_text(f, ro),
            (None, true) => tr("디스크 공간이 부족해 스크랩북을 읽기 전용으로 열었습니다. 공간을 비운 뒤 다시 여세요").to_string(),
            (None, false) => String::new(),
        };
        SpaceState { full: full.map(|f| FullView { drive: f.drive, what: f.what, need: f.need, free: f.free }), read_only, unsaved: self.store().unsaved(), text }
    }
}

/// Called by the session's watcher about twice a second: tell the person
/// once per episode that the drive is full, and once that it is not any more.
pub(crate) fn tick(s: &Session) {
    crate::backup::tick(s);
    let full = s.store().full();
    let mut told = lock(&s.safety.told_full);
    match (&full, told.as_ref()) {
        (Some(f), None) => {
            *told = Some(f.drive.clone());
            drop(told);
            s.trim_soon(std::time::Duration::ZERO); // a cache makes room
            s.emit(crate::backend::Reply::Notice(full_text(f, false)));
        }
        (None, Some(_)) => {
            *told = None;
            drop(told);
            s.emit(crate::backend::Reply::Notice(tr("공간이 생겨 저장과 받기를 이어 갑니다").to_string()));
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- §2 recently deleted

/// One row of "최근 삭제".
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DeletedRow {
    pub id: String,
    /// `item` or `folder`.
    pub kind: String,
    /// The name, "" when it cannot be read here (locked folder not open).
    pub name: String,
    /// In a locked folder whose password is not open here: restorable once it is.
    pub locked: bool,
    /// When it was deleted here (ms) and the days left to restore it.
    pub at: u64,
    pub days_left: u64,
    /// Preview / original still on this device.
    pub preview_here: bool,
    pub original_here: bool,
    pub mime: String,
}

const GRACE_DAYS: u64 = 30;
const DAY_MS: u64 = 24 * 3600 * 1000;

fn kind_name(k: &str) -> &'static str {
    if k == kind::FOLDER {
        "folder"
    } else {
        "item"
    }
}

impl Session {
    /// The record as it was kept (its last live versions), for decoding.
    fn kept_record(k: &Kept) -> Record {
        Record { id: k.id.clone(), kind: k.kind.clone(), vers: k.vers.clone(), tombs: vec![] }
    }

    pub fn recently_deleted(&self) -> Vec<DeletedRow> {
        let keys = self.keys();
        let now = now_ms();
        let open: BTreeSet<String> = keys.vaults.keys().cloned().collect();
        self.store()
            .recently_deleted()
            .into_iter()
            .map(|k| {
                let r = Session::kept_record(&k);
                let readable = merge::readable(&r.vers, &open);
                let mut open_v = |rec: &Record, v: &gleanash_core::Version| self.open_ver(&keys, rec, v);
                let (name, mime) = if !readable {
                    (String::new(), String::new())
                } else if k.kind == kind::ITEM {
                    merge::decode::<ItemDoc>(&r, &mut open_v).and_then(|s| merge::merge_item(&s)).map(|d| (d.name.clone(), d.file.shown().mime)).unwrap_or_default()
                } else {
                    (merge::decode::<FolderDoc>(&r, &mut open_v).and_then(|s| merge::merge_folder(&s)).map(|d| d.name).unwrap_or_default(), String::new())
                };
                let left = (k.at + GRACE_DAYS * DAY_MS).saturating_sub(now);
                DeletedRow {
                    id: k.id.clone(),
                    kind: kind_name(&k.kind).into(),
                    name,
                    locked: !readable,
                    at: k.at,
                    days_left: left.div_ceil(DAY_MS),
                    preview_here: self.store().has_blob(&k.id, gleanash_store::BlobKind::Thumb),
                    original_here: self.store().has_blob(&k.id, gleanash_store::BlobKind::Original),
                    mime,
                }
            })
            .collect()
    }

    /// Bring deleted records back: one commit
    /// of new versions (a put after the delete: same id, a new dot), sealed
    /// with today's key, content as kept (merged), out of the trash. Ids not
    /// kept here (expired, never here, alive again) are skipped; a locked
    /// folder's item needs that folder open. Returns the restored ids.
    pub fn restore_deleted(&self, ids: &[String]) -> Res<Vec<String>> {
        let keys = self.keys();
        let now = now_ms();
        let open: BTreeSet<String> = keys.vaults.keys().cloned().collect();
        let kept: Vec<Kept> = ids.iter().filter_map(|id| self.store().kept(id)).collect();
        if kept.is_empty() {
            return Ok(vec![]);
        }
        if let Some(k) = kept.iter().find(|k| !merge::readable(&k.vers, &open)) {
            let _ = k;
            return Err(tr("잠긴 폴더의 항목입니다. 그 폴더를 먼저 열어 주세요").into());
        }
        let r = self
            .commit_with_log(|rep| -> Res<(Vec<Op>, HashMap<String, String>, HashMap<String, Vec<gleanash_core::member::carry::EditOp>>)> {
                let tree = Tree::build(&self.folder_docs_pub(&keys, rep));
                let mut ops = vec![];
                for k in &kept {
                    if rep.record(&k.id).is_some_and(|r| r.is_live()) {
                        continue; // came back meanwhile (a concurrent edit)
                    }
                    let r = Session::kept_record(k);
                    let mut open_v = |rec: &Record, v: &gleanash_core::Version| self.open_ver(&keys, rec, v);
                    if k.kind == kind::ITEM {
                        let mut doc = merge::decode::<ItemDoc>(&r, &mut open_v).and_then(|s| merge::merge_item(&s)).ok_or(tr("이 항목을 열 수 없습니다"))?;
                        if doc.deleted != 0 {
                            doc.set_trashed(false, &mut self.clock_pub(), now);
                        }
                        let fs: Vec<String> = doc.folder_list().into_iter().filter(|f| tree.folders.contains_key(f)).collect();
                        let kid = tree.key_of(&fs);
                        let key = keys.get(kid.as_deref()).ok_or(tr("잠긴 폴더를 먼저 열어 주세요"))?;
                        let v = crypto::seal_record(key, kind::ITEM, &k.id, &serde_json::to_vec(&doc).map_err(|e| e.to_string())?);
                        ops.push(Op::Put { id: k.id.clone(), kind: kind::ITEM.into(), v, k: kid });
                    } else if k.kind == kind::FOLDER {
                        let doc = merge::decode::<FolderDoc>(&r, &mut open_v).and_then(|s| merge::merge_folder(&s)).ok_or(tr("이 항목을 열 수 없습니다"))?;
                        let v = crypto::seal_record(&keys.dk, kind::FOLDER, &k.id, &serde_json::to_vec(&doc).map_err(|e| e.to_string())?);
                        ops.push(Op::Put { id: k.id.clone(), kind: kind::FOLDER.into(), v, k: None });
                    }
                }
                Ok((ops, HashMap::new(), HashMap::new()))
            })
            .map_err(|e| crate::session::store_err_pub(e))??;
        self.refresh();
        Ok(r)
    }

    /// "Delete now" (this device only; other devices keep theirs for their 30 days).
    pub fn forget_deleted(&self, ids: &[String]) -> Res<usize> {
        self.store().forget_deleted(ids).map_err(crate::session::store_err_pub)
    }
}
