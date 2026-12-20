//! Equal content on the desktop: which record's
//! files to use for a merged entry, "정리" (tidy), the background back-fill
//! of content hashes, and keeping merged entries together when a folder
//! lock changes. The view-level merge itself is `gleanash_core::dedupe`.
//! The other background back-fills, of palette shares and of the date taken,
//! are here too.

use super::*;
use std::time::Instant;

/// Records hashed per commit by the back-fill.
pub const BACKFILL_BATCH: usize = 500;

/// Records given palette shares per commit by that back-fill.
pub const SHARES_BATCH: usize = 200;

/// Records whose originals are read per batch by the date-taken back-fill.
pub const TAKEN_BATCH: usize = 200;

/// The wait before every batch of it, the first included: it spreads what the
/// peers must sync, and lets another archive's shares arrive before this one
/// computes the same.
const SHARES_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 5000 });

#[derive(Default)]
pub(super) struct SharesState {
    running: AtomicBool,
    /// The library has been looked through once (the refresh that built the
    /// merged view ran before the back-fill was switched on).
    looked: AtomicBool,
    /// Records whose preview gave no shares (unreadable, no opaque pixel):
    /// not tried again while this session lasts.
    tried: Mutex<HashSet<String>>,
    /// Records whose preview was not here at the last look, and when the set
    /// was last cleared.
    absent: Mutex<(HashSet<String>, Option<Instant>)>,
}

/// Has colours and a preview to count them on, and no usable shares.
fn wants_shares(f: &gleanash_core::merge::FileInfo) -> bool {
    f.has_preview() && !f.palette.is_empty() && crate::listing::recorded_shares(&f.palette, &f.palette_w).is_none()
}

/// Has an original held here and no date taken yet.
fn wants_taken(f: &gleanash_core::merge::FileInfo) -> bool {
    f.has_original() && f.taken == 0
}

/// The per-library file in app data of originals the date-taken back-fill
/// found no date in, with the explorer rule version it was made under.
fn taken_checked_path(app: &Path, dir: &Path) -> PathBuf {
    app.join("taken").join(format!("{}.json", crate::dpapi::path_hash(dir)))
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct TakenChecked {
    version: u32,
    /// Content hashes of files with no usable date; a record that has no
    /// content hash yet is kept by its id instead.
    ch: BTreeSet<String>,
}

impl TakenChecked {
    fn load(app: &Path, dir: &Path) -> TakenChecked {
        let mut c: TakenChecked = std::fs::read(taken_checked_path(app, dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if c.version != gleanash_core::taken::RULES_VERSION {
            c = TakenChecked { version: gleanash_core::taken::RULES_VERSION, ..Default::default() };
        }
        c
    }
    fn save(&self, app: &Path, dir: &Path) {
        let p = taken_checked_path(app, dir);
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, serde_json::to_vec(self).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

/// Content hash of the file, or the record id while it has none yet (a
/// library from before the hash back-fill).
fn taken_checked_key(id: &str, ch: &str) -> String {
    if ch.is_empty() { id.to_string() } else { ch.to_string() }
}

#[derive(Default)]
pub(super) struct TakenState {
    running: AtomicBool,
    /// The library has been looked through once (the refresh that built the
    /// merged view ran before the back-fill was switched on).
    looked: AtomicBool,
    /// Records whose original could not be opened or written: not tried again
    /// while this session lasts.
    tried: Mutex<HashSet<String>>,
    /// Records whose original was not here at the last look, and when the set
    /// was last cleared.
    absent: Mutex<(HashSet<String>, Option<Instant>)>,
    /// The checked list, loaded on first use.
    checked: Mutex<Option<TakenChecked>>,
}

/// What `reseal_groups` returns: the records handled, their ops, and the
/// base each was built on for the own-edit log (`Session::commit_with_base`).
pub(super) type Regrouped = (HashSet<String>, Vec<Op>, HashMap<String, String>);

impl Session {
    /// The record of entry `id` whose blob of this kind is held here (the
    /// representative first); `id` itself if none is.
    pub fn blob_source(&self, id: &str, kind: BlobKind) -> String {
        let recs = self.entry_records(id);
        recs.iter().find(|r| self.store.has_blob(r, kind)).cloned().unwrap_or_else(|| recs.first().cloned().unwrap_or_else(|| id.to_string()))
    }

    /// The record to open or export the original of entry `id` from: one
    /// held here, else the representative (asked from the peers).
    pub fn original_source(&self, id: &str) -> String {
        self.blob_source(id, BlobKind::Original)
    }

    /// "정리": the entry's merged result written to its representative and
    /// its other records deleted, in one commit (the user's delete; the
    /// files go after the usual grace period). Returns how many records were
    /// deleted. The own-edit log keeps it as an intent (`EditOp::Tidy`: the
    /// content hash, the lock scope, the record kept): a follower plans it
    /// again on the new epoch's base, so neither another device's fields nor
    /// a removed device's post-cut writes enter the log.
    pub fn tidy(&self, id: &str) -> Res<usize> {
        let recs = self.entry_records(id);
        if recs.len() < 2 {
            return Ok(0);
        }
        // Keep a record whose original is here (the representative if it is):
        // the copy of the file surely somewhere is the one that stays.
        // A clip or a link item has no original (its file key seals its preview): the one that stays is a
        // record whose preview is here, else the first (two devices that made the same clip).
        let keep = if self.item_of(id).is_some_and(|it| it.clip.is_some() || it.link) {
            recs.iter().find(|r| self.store.has_blob(r, BlobKind::Thumb)).or(recs.first()).cloned().ok_or(tr("항목이 없습니다"))?
        } else {
            recs.iter().find(|r| self.store.has_blob(r, BlobKind::Original)).cloned().ok_or(tr("이 기기에 원본이 있어야 정리할 수 있습니다"))?
        };
        let keys = self.keys();
        let now = now_ms();
        let mut n = 0;
        type Planned = (Vec<Op>, HashMap<String, String>, HashMap<String, Vec<carry::EditOp>>);
        self.commit_with_log(|rep| -> Res<Planned> {
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            let mut docs = vec![];
            for r in recs.iter().filter(|r| rep.record(r).is_some_and(|x| x.is_live() && x.kind == kind::ITEM)) {
                docs.push((r.clone(), self.item_doc(&keys, rep, r)?));
            }
            let Some(t) = dedupe::plan_tidy(&docs, Some(&keep), &mut lock(&self.clock), now) else { return Ok(Default::default()) };
            let fs: Vec<String> = t.keep.1.folder_list().into_iter().filter(|f| tree.folders.contains_key(f)).collect();
            let mut instead = HashMap::new();
            instead.insert(t.keep.0.clone(), vec![carry::EditOp::Tidy { ch: t.keep.1.file.ch.clone(), scope: tree.scope_of(&fs) }]);
            let mut ops = vec![item_op(&keys, &t.keep.0, &t.keep.1, key_for(&tree, &t.keep.1).as_deref())?];
            n = t.delete.len();
            for id in t.delete {
                instead.insert(id.clone(), vec![]); // part of the intent
                ops.push(Op::Delete { id });
            }
            Ok((ops, HashMap::new(), instead))
        })
        .map_err(store_err)??;
        self.refresh();
        Ok(n)
    }

    /// When a folder change re-seals items: every merged entry whose records
    /// are not all sealed with the key its merged folders now need is
    /// written as one (each record gets the merged document, `plan_edit`), so
    /// the entry moves into or out of a locked folder whole instead of being
    /// split by the records' own folder lists. Returns the records handled.
    pub(super) fn reseal_groups(&self, keys: &Keys, rep: &Replica, t1: &Tree, open: &BTreeSet<String>) -> Res<Regrouped> {
        let groups: Vec<Vec<String>> = lock(&self.merger).view().groups.values().map(|g| g.item.members.clone()).collect();
        let (mut done, mut ops, mut base) = (HashSet::new(), vec![], HashMap::new());
        for g in groups {
            let recs: Vec<&Record> = g.iter().filter_map(|id| rep.record(id).filter(|r| r.is_live() && r.kind == kind::ITEM)).collect();
            if recs.len() < 2 || !recs.iter().all(|r| merge::readable(&r.vers, open)) {
                continue;
            }
            let mut docs = vec![];
            for r in &recs {
                docs.push((r.id.clone(), self.item_doc(keys, rep, &r.id)?));
            }
            let (w, _) = dedupe::plan_edit(&docs, &mut lock(&self.clock), now_ms(), |_, _, _| ());
            let k = key_for(t1, &w[0].1);
            done.extend(g.iter().cloned());
            if recs.iter().all(|r| r.vers.iter().all(|v| v.k == k)) && docs.iter().all(|(_, d)| key_for(t1, d) == k) {
                continue;
            }
            for (id, d) in &w {
                ops.push(item_op(keys, id, d, k.as_deref())?);
                // No user change: the own-edit log gets nothing from it (commit_with_base).
                base.insert(id.clone(), serde_json::to_string(d).map_err(|e| e.to_string())?);
            }
        }
        Ok((done, ops, base))
    }

    /// Content hashes for up to `max` shown records that have a file but no
    /// hash and whose original is held here (an archive holds every
    /// original; a cache only what it added or opened), in one commit.
    /// Records whose original cannot be opened are skipped for this session;
    /// records of locked folders not opened are not shown and wait until
    /// they are. Returns how many were written.
    pub fn backfill_hashes(&self, max: usize) -> usize {
        let todo: Vec<(String, String)> = {
            let (tried, absent) = (lock(&self.backfill_tried), lock(&self.backfill_absent));
            let m = lock(&self.merger);
            m.view().items.values().filter(|v| v.file.has_original() && v.file.ch.is_empty() && !tried.contains(&v.id) && !absent.0.contains(&v.id)).map(|v| (v.id.clone(), v.file.fk.clone())).collect()
        };
        let mut found: Vec<(String, String, String)> = vec![];
        for (id, fk) in todo {
            if found.len() >= max || self.stop.load(Ordering::Relaxed) {
                break;
            }
            let Some(_) = self.store.blob_len(&id, BlobKind::Original) else {
                // Not here (a cache, or an archive still receiving it): looked at again later.
                lock(&self.backfill_absent).0.insert(id);
                continue;
            };
            lock(&self.backfill_tried).insert(id.clone());
            // Streaming: the hash of the plaintext, a segment at a time.
            let Some(key) = crypto::b64d(&fk).and_then(|b| crypto::key_from(&b)) else { continue };
            let Ok(gleanash_store::BlobData::File(f)) = self.store.open_blob(&id, BlobKind::Original) else { continue };
            let Ok(r) = gleanash_fileseal::Opener::new(f, &key, &crypto::file_aad(&id, "original")) else { continue };
            let mut h = HashWriter::default();
            if r.copy_to(&mut h).is_err() {
                continue;
            }
            found.push((id, fk, crypto::b64e(&h.finish())));
        }
        if found.is_empty() {
            return 0;
        }
        let keys = self.keys();
        let now = now_ms();
        let r = self.commit_with(|rep| -> Res<Vec<Op>> {
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            let mut c = lock(&self.clock);
            let mut ops = vec![];
            for (id, fk, ch) in &found {
                let Ok(mut doc) = self.item_doc(&keys, rep, id) else { continue };
                // Only for the file hashed: a fill or another back-fill may have won meanwhile.
                if !doc.file.ch.is_empty() || doc.file.fk != *fk {
                    continue;
                }
                doc.set_ch(ch, &mut c, now);
                if let Ok(op) = item_op(&keys, id, &doc, key_for(&tree, &doc).as_deref()) {
                    ops.push(op);
                }
            }
            Ok(ops)
        });
        let n = match r {
            Ok(Ok(ids)) => ids.len(),
            _ => 0,
        };
        self.refresh();
        n
    }

    /// Run [`Session::backfill_hashes`] in batches on its own thread until
    /// nothing is left. Throttled: after each batch it pauses twice as long
    /// as the batch took (at least 200 ms), so it keeps at most about a third
    /// of one core busy, window shown or not; it never holds the store
    /// between batches, and stops with the session. Started after a refresh
    /// that could have brought work (the first one, or changed records
    /// without a hash: cost proportional to the change, not the library),
    /// and every 10 minutes while originals that were missing may have arrived.
    pub(super) fn backfill_in_background(&self, ch: &merge::Changes) {
        let wake = ch.full || {
            let m = lock(&self.merger);
            ch.items.iter().any(|id| m.view().items.get(id).is_some_and(|v| v.file.has_original() && v.file.ch.is_empty()))
        };
        let retry = {
            let mut a = lock(&self.backfill_absent);
            let due = !a.0.is_empty() && a.1.is_none_or(|t| t.elapsed() > Duration::from_secs(600));
            if due {
                a.0.clear();
                a.1 = Some(Instant::now());
            } else if a.1.is_none() {
                a.1 = Some(Instant::now());
            }
            due
        };
        if !(wake || retry) || self.backfilling.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("hash-backfill".into()).spawn(move || {
            loop {
                let Some(s) = me.upgrade() else { return };
                if s.stop.load(Ordering::Relaxed) {
                    break;
                }
                let t = Instant::now();
                let n = s.backfill_hashes(BACKFILL_BATCH);
                if n == 0 {
                    s.backfilling.store(false, Ordering::SeqCst);
                    return;
                }
                let pause = (t.elapsed() * 2).max(Duration::from_millis(200));
                drop(s);
                std::thread::sleep(pause);
            }
            if let Some(s) = me.upgrade() {
                s.backfilling.store(false, Ordering::SeqCst);
            }
        });
    }

    /// Palette shares (`palette_w`) for up to `max` shown records that have
    /// colours but no shares and whose preview is here, in one commit: counted
    /// on the preview, the colours and every key kept. Nothing goes into the
    /// own-edit log (no user change: after a follow it is simply done again).
    /// None: nothing here to do, or the commit failed; else how many records
    /// were written (0 when all of them changed meanwhile).
    pub fn backfill_shares(&self, max: usize) -> Option<usize> {
        let mut todo: Vec<(String, String, Vec<[u8; 3]>)> = {
            let (tried, absent) = (lock(&self.shares.tried), lock(&self.shares.absent));
            let m = lock(&self.merger);
            m.view().items.values().filter(|v| wants_shares(&v.file) && !tried.contains(&v.id) && !absent.0.contains(&v.id)).map(|v| (v.id.clone(), v.file.fk.clone(), v.file.palette.clone())).collect()
        };
        // An order of this run's own: two archives filling at once rarely take
        // the same records (which would leave two versions until the next edit).
        let order = std::collections::hash_map::RandomState::new();
        todo.sort_by_cached_key(|t| std::hash::BuildHasher::hash_one(&order, &t.0));
        let mut found = vec![];
        for (id, fk, palette) in todo {
            if found.len() >= max || self.stop.load(Ordering::Relaxed) {
                break;
            }
            if !self.store.has_blob(&id, BlobKind::Thumb) {
                lock(&self.shares.absent).0.insert(id);
                continue;
            }
            let bytes = crypto::b64d(&fk).and_then(|b| crypto::key_from(&b)).and_then(|key| {
                let Ok(gleanash_store::BlobData::Mem(b)) = self.store.open_blob(&id, BlobKind::Thumb) else { return None };
                gleanash_fileseal::Opener::new(b, &key, &crypto::file_aad(&id, "thumb")).ok()?.read_all().ok()
            });
            let weights = bytes.map(|b| crate::demo::shares_of_preview(&b, &palette)).unwrap_or_default();
            if weights.is_empty() {
                lock(&self.shares.tried).insert(id);
                continue;
            }
            found.push((id, fk, palette, weights));
        }
        if found.is_empty() {
            return None;
        }
        let keys = self.keys();
        let r = self.commit_with_log(|rep| -> Res<(Vec<Op>, HashMap<String, String>, HashMap<String, Vec<carry::EditOp>>)> {
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            let c = lock(&self.clock);
            let (mut ops, mut instead) = (vec![], HashMap::new());
            for (id, fk, palette, weights) in &found {
                let Ok(mut doc) = self.item_doc(&keys, rep, id) else {
                    lock(&self.shares.tried).insert(id.clone());
                    continue;
                };
                // Only for the colours and file counted: it may have changed, or got shares, meanwhile.
                if !wants_shares(&doc.file) || doc.file.fk != *fk || doc.file.palette != *palette {
                    continue;
                }
                doc.set_palette_w(weights.clone(), &c);
                match item_op(&keys, id, &doc, key_for(&tree, &doc).as_deref()) {
                    Ok(op) => {
                        ops.push(op);
                        instead.insert(id.clone(), vec![]);
                    }
                    Err(_) => {
                        lock(&self.shares.tried).insert(id.clone());
                    }
                }
            }
            Ok((ops, HashMap::new(), instead))
        });
        let n = match r {
            Ok(Ok(ids)) => ids.len(),
            _ => return None,
        };
        self.refresh();
        Some(n)
    }

    /// Run [`Session::backfill_shares`] in batches of [`SHARES_BATCH`] on its
    /// own thread until nothing is left, waiting [`SHARES_PAUSE`] before each.
    /// Started by the first refresh with the back-fill on (the library
    /// opened), by changes that bring work, and again every 10 minutes for
    /// previews that were not here.
    pub(super) fn backfill_shares_in_background(&self, ch: &merge::Changes) {
        let first = !self.shares.looked.swap(true, Ordering::SeqCst);
        let wake = first || ch.full || {
            let m = lock(&self.merger);
            ch.items.iter().any(|id| m.view().items.get(id).is_some_and(|v| wants_shares(&v.file)))
        };
        let retry = {
            let mut a = lock(&self.shares.absent);
            let due = !a.0.is_empty() && a.1.is_none_or(|t| t.elapsed() > Duration::from_secs(600));
            if due {
                a.0.clear();
            }
            if due || a.1.is_none() {
                a.1 = Some(Instant::now());
            }
            due
        };
        if !(wake || retry) || self.shares.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("shares-backfill".into()).spawn(move || loop {
            std::thread::sleep(SHARES_PAUSE);
            let Some(s) = me.upgrade() else { return };
            if s.stop.load(Ordering::Relaxed) || !s.auto_backfill.load(Ordering::Relaxed) || s.backfill_shares(SHARES_BATCH).is_none() {
                s.shares.running.store(false, Ordering::SeqCst);
                return;
            }
        });
    }

    /// Date taken for up to `max` shown records that have an original held
    /// here, no date yet, and are not on the checked list, in one commit:
    /// each original is read in ranges through its sealed opener (at most
    /// 64 KiB at a time, never opened whole). A date found is written with
    /// [`ItemDoc::set_taken`]; a file with no date is put on the checked list
    /// and no record is written for it. Nothing goes into the own-edit log
    /// (no user change: after a follow it is simply done again). None:
    /// nothing here to do, or the commit failed; else how many records were
    /// written (0 when all of them had no date or changed meanwhile).
    pub fn backfill_taken(&self, max: usize) -> Option<usize> {
        let mut guard = lock(&self.taken.checked);
        let checked = guard.get_or_insert_with(|| TakenChecked::load(&self.app, &self.dir()));
        let mut todo: Vec<(String, String, String)> = {
            let (tried, absent) = (lock(&self.taken.tried), lock(&self.taken.absent));
            let m = lock(&self.merger);
            m.view()
                .items
                .values()
                .filter(|v| wants_taken(&v.file))
                .filter_map(|v| {
                    let ck = taken_checked_key(&v.id, &v.file.ch);
                    (!tried.contains(&v.id) && !absent.0.contains(&v.id) && !checked.ch.contains(&ck)).then(|| (v.id.clone(), v.file.fk.clone(), ck))
                })
                .collect()
        };
        if todo.is_empty() {
            return None;
        }
        // An order of this run's own: two archives filling at once rarely take
        // the same records (which would leave two versions until the next edit).
        let order = std::collections::hash_map::RandomState::new();
        todo.sort_by_cached_key(|t| std::hash::BuildHasher::hash_one(&order, &t.0));
        let now = now_ms() as i64;
        let (mut found, mut seen, mut checked_changed) = (vec![], 0usize, false);
        for (id, fk, ck) in todo {
            if seen >= max || self.stop.load(Ordering::Relaxed) {
                break;
            }
            if checked.ch.contains(&ck) {
                continue;
            }
            if self.store.blob_len(&id, BlobKind::Original).is_none() {
                lock(&self.taken.absent).0.insert(id);
                continue;
            }
            seen += 1;
            let opened = crypto::b64d(&fk).and_then(|b| crypto::key_from(&b)).and_then(|key| {
                let Ok(gleanash_store::BlobData::File(f)) = self.store.open_blob(&id, BlobKind::Original) else { return None };
                let opener = gleanash_fileseal::Opener::new(f, &key, &crypto::file_aad(&id, "original")).ok()?;
                Some(taken_of_sealed(&opener, now))
            });
            match opened {
                None => {
                    lock(&self.taken.tried).insert(id);
                }
                Some(Ok(Some(t))) => found.push((id, fk, t)),
                Some(Ok(None)) => {
                    checked.ch.insert(ck);
                    checked_changed = true;
                }
                Some(Err(())) => {
                    lock(&self.taken.tried).insert(id);
                }
            }
        }
        if checked_changed {
            checked.save(&self.app, &self.dir());
        }
        if found.is_empty() {
            return (seen > 0).then_some(0);
        }
        let keys = self.keys();
        let r = self.commit_with_log(|rep| -> Res<(Vec<Op>, HashMap<String, String>, HashMap<String, Vec<carry::EditOp>>)> {
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            let c = lock(&self.clock);
            let (mut ops, mut instead) = (vec![], HashMap::new());
            for (id, fk, t) in &found {
                let Ok(mut doc) = self.item_doc(&keys, rep, id) else {
                    lock(&self.taken.tried).insert(id.clone());
                    continue;
                };
                // Only for the file read: it may have changed, or got a date, meanwhile.
                if !wants_taken(&doc.file) || doc.file.fk != *fk {
                    continue;
                }
                doc.set_taken(t.taken, t.taken_off, &c);
                match item_op(&keys, id, &doc, key_for(&tree, &doc).as_deref()) {
                    Ok(op) => {
                        ops.push(op);
                        instead.insert(id.clone(), vec![]);
                    }
                    Err(_) => {
                        lock(&self.taken.tried).insert(id.clone());
                    }
                }
            }
            Ok((ops, HashMap::new(), instead))
        });
        let n = match r {
            Ok(Ok(ids)) => ids.len(),
            _ => return None,
        };
        self.refresh();
        Some(n)
    }

    /// Run [`Session::backfill_taken`] in batches of [`TAKEN_BATCH`] on its
    /// own thread until nothing is left, pausing twice as long as each batch
    /// took (at least 200 ms). Started by the first refresh with the
    /// back-fill on (the library opened), by changes that bring work, and
    /// again every 10 minutes for originals that were not here.
    pub(super) fn backfill_taken_in_background(&self, ch: &merge::Changes) {
        let first = !self.taken.looked.swap(true, Ordering::SeqCst);
        let wake = first || ch.full || {
            let m = lock(&self.merger);
            ch.items.iter().any(|id| m.view().items.get(id).is_some_and(|v| wants_taken(&v.file)))
        };
        let retry = {
            let mut a = lock(&self.taken.absent);
            let due = !a.0.is_empty() && a.1.is_none_or(|t| t.elapsed() > Duration::from_secs(600));
            if due {
                a.0.clear();
            }
            if due || a.1.is_none() {
                a.1 = Some(Instant::now());
            }
            due
        };
        if !(wake || retry) || self.taken.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("taken-backfill".into()).spawn(move || loop {
            let Some(s) = me.upgrade() else { return };
            if s.stop.load(Ordering::Relaxed) || !s.auto_backfill.load(Ordering::Relaxed) {
                s.taken.running.store(false, Ordering::SeqCst);
                return;
            }
            let t = Instant::now();
            if s.backfill_taken(TAKEN_BATCH).is_none() {
                s.taken.running.store(false, Ordering::SeqCst);
                return;
            }
            let pause = (t.elapsed() * 2).max(Duration::from_millis(200));
            drop(s);
            std::thread::sleep(pause);
        });
    }
}

#[cfg(test)]
#[path = "session_dedupe_tests.rs"]
mod tests;

/// SHA-256 of what is written to it (the content hash, streaming).
#[derive(Default)]
pub(crate) struct HashWriter(sha2::Sha256);

impl HashWriter {
    pub(crate) fn finish(self) -> [u8; 32] {
        use sha2::Digest;
        self.0.finalize().into()
    }
}

impl std::io::Write for HashWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
