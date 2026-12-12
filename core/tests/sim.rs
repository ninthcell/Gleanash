//! Simulation test (the acceptance test of P1).
//!
//! N devices edit one library at random and sync in random pairs, with
//! dropped and delayed deltas, long absences with aggressive tomb pruning
//! (forcing full reconciles), locked folders, restarts and restores of old
//! backups (device-id rollback). The sealer is non-deterministic (a fresh
//! nonce per call), so an automatic re-seal that should not happen shows up
//! as a never-ending stream of new siblings.
//!
//! Half the devices use the durability gate (a desktop store that fsyncs
//! later than it applies): they expose nothing beyond their last flush, and
//! a power cut returns them to that flush without a device-id rotation; the
//! check is that no peer (and no message in flight) has seen a lost dot.
//! Folder passwords are write-once vault records; unlocking, deleting a
//! locked folder and changing its password race with devices still sealing
//! under the old password, which must end up "needs the old password" and
//! re-sealed once it is entered, never broken.
//!
//! Checked during the run: equal vectors ⇒ equal digests, and the digest
//! kept incrementally equals the recomputed one. Checked at the end, after
//! syncing to quiescence: equal vectors, digests and merged views; the set of
//! live versions is exactly "every write the final vector covers, minus the
//! ones a covered write replaced" (nothing lost, nothing resurrected); and no
//! permanently deleted record came back unless a concurrent edit existed.
//!
//! Equal content: most items carry a content hash
//! from a small pool, so devices add the same content concurrently; old
//! items without one get it back-filled (by several devices at once); edits,
//! trash and permanent deletes go to a whole merged entry or to one record,
//! and "정리" collapses an entry. At every step the incremental entries
//! (groups, representatives, the change report and the "now shown as"
//! replacements) equal the full merge, every shown record is in exactly one
//! entry, no two entries share a key (G1–G3), and merging writes nothing (G8).
//!
//! `SIM_SEEDS` (default 40), `SIM_STEPS` (default 3000) and `SIM_SEED0`
//! (first seed) tune the run; a failing seed is printed and can be rerun
//! alone with `SIM_SEED0=<seed> SIM_SEEDS=1` (`SIM_TRACE=1` logs rollbacks and
//! rotations, `SIM_PRINT=1` a per-seed fingerprint to compare native and wasm).

use gleanash_core::dedupe;
use gleanash_core::merge::{self, FolderDoc, FolderLock, ItemDoc, MetaDoc, Tree, VaultDoc};
use gleanash_core::store::VAULT;
use gleanash_core::wire::{delta_messages, listing_messages, Assembled, Assembler, Msg};
use gleanash_core::{Clock, Dot, Error, Op, Replica, Snapshot, VClock, Version};
use std::collections::{BTreeMap, BTreeSet};

struct Rng(u64);

impl Rng {
    /// splitmix64
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
    fn pick<T: Clone>(&mut self, v: &[T]) -> Option<T> {
        if v.is_empty() {
            None
        } else {
            Some(v[self.below(v.len())].clone())
        }
    }
}

/// Fake sealer: `nonce|key|plaintext`. The nonce makes every seal unique.
fn seal(nonce: &mut u64, key: Option<&str>, plain: &str) -> String {
    *nonce += 1;
    format!("{:x}|{}|{}", nonce, key.unwrap_or("DK"), plain)
}
fn open_with(keys: &BTreeSet<String>, v: &Version) -> Option<String> {
    let mut it = v.v.splitn(3, '|');
    let (_, key, plain) = (it.next()?, it.next()?, it.next()?);
    let ok = match &v.k {
        None => key == "DK",
        Some(k) => key == k && keys.contains(k),
    };
    ok.then(|| plain.to_string())
}

const TAGS: [&str; 6] = ["cat", "dog", "sky", "red", "고양이", "old"];

#[derive(Default, Debug)]
struct Stats {
    writes: u64,
    deltas: u64,
    fulls: u64,
    forced_fulls: u64,
    gaps: u64,
    broken: u64,
    delayed: u64,
    rotations: u64,
    rollbacks: u64,
    auto_reseals: u64,
    lifted: u64,
    siblings_seen: u64,
    pruned_horizons: u64,
    flushes: u64,
    held: u64,
    power_cuts: u64,
    lost_unexposed: u64,
    needs_key: u64,
    password_changes: u64,
    /// Merged entries (groups) in the final views, and their records.
    merged: u64,
    merged_records: u64,
}

struct Dev {
    rep: Replica,
    clock: Clock,
    keys: BTreeSet<String>,
    skew: i64,
    cap: usize,
    absent_until: u64,
    backups: Vec<String>,
    must_hello: bool,
    base: String,
    rotations: u32,
    /// Durability gate on: `disk` is the state at the last flush.
    gated: bool,
    disk: Option<Replica>,
    /// The incremental view (P5) and the records changed since its last
    /// update (`reset`: the replica was replaced, check every record).
    merger: merge::Merger,
    dirty: BTreeSet<String>,
    reset: bool,
}

struct World {
    seed: u64,
    rng: Rng,
    devs: Vec<Dev>,
    step: u64,
    nonce: u64,
    next_id: u64,
    belief: Vec<Vec<VClock>>,
    flight: Vec<(usize, usize, Vec<Msg>)>,
    issued: BTreeSet<Dot>,
    killed: BTreeMap<Dot, Vec<Dot>>,
    deletes: Vec<(String, Dot, VClock)>,
    vaults: BTreeSet<String>,
    stats: Stats,
}

macro_rules! fail {
    ($w:expr, $($t:tt)*) => { panic!("seed {} step {}: {}", $w.seed, $w.step, format!($($t)*)) };
}

impl World {
    fn new(seed: u64, n: usize) -> World {
        let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 0x1234);
        let caps = [3usize, 8, 40, 100_000];
        let devs = (0..n)
            .map(|i| {
                let base = format!("d{i}");
                let mut rep = Replica::new("lib", base.clone());
                let cap = caps[rng.below(caps.len())];
                rep.set_tomb_cap(cap);
                // Some devices have clocks far off.
                let skew = match rng.below(4) {
                    0 => -3_600_000,
                    1 => 86_400_000,
                    _ => rng.below(5000) as i64,
                };
                let gated = rng.chance(0.5);
                rep.set_gated(gated);
                let disk = gated.then(|| rep.clone());
                Dev { rep, clock: Clock::new(base.clone()), keys: BTreeSet::new(), skew, cap, absent_until: 0, backups: vec![], must_hello: false, base, rotations: 0, gated, disk, merger: merge::Merger::new(), dirty: BTreeSet::new(), reset: false }
            })
            .collect();
        World {
            seed,
            rng,
            devs,
            step: 0,
            nonce: 0,
            next_id: 0,
            belief: vec![vec![VClock::new(); n]; n],
            flight: vec![],
            issued: BTreeSet::new(),
            killed: BTreeMap::new(),
            deletes: vec![],
            vaults: BTreeSet::new(),
            stats: Stats::default(),
        }
    }

    fn now(&self, i: usize) -> u64 {
        (1_700_000_000_000i64 + self.step as i64 * 997 + self.devs[i].skew).max(1) as u64
    }

    fn opener(keys: &BTreeSet<String>) -> impl FnMut(&gleanash_core::Record, &Version) -> Option<String> + '_ {
        move |_, v| open_with(keys, v)
    }

    fn folder_docs(&self, i: usize) -> BTreeMap<String, (FolderDoc, usize)> {
        let d = &self.devs[i];
        let mut open = Self::opener(&d.keys);
        d.rep
            .records()
            .filter(|r| r.kind == "f" && r.is_live())
            .filter_map(|r| merge::decode::<FolderDoc>(r, &mut open).and_then(|s| merge::merge_folder(&s)).map(|f| (r.id.clone(), (f, r.vers.len()))))
            .collect()
    }

    /// The merged item, if this device can open every sibling.
    fn item_doc(&self, i: usize, id: &str) -> Option<ItemDoc> {
        let d = &self.devs[i];
        let r = d.rep.record(id).filter(|r| r.is_live() && r.kind == "i")?;
        if !merge::readable(&r.vers, &d.keys) {
            return None;
        }
        merge::decode::<ItemDoc>(r, &mut Self::opener(&d.keys)).and_then(|s| merge::merge_item(&s))
    }

    /// The records of the entry record `id` is shown in on device i (just
    /// `id` if it is not shown).
    fn entry_members(&self, i: usize, id: &str) -> Vec<String> {
        let keys = &self.devs[i].keys;
        let v = merge::view(&self.devs[i].rep, keys, Self::opener(keys));
        match v.shown_as(id) {
            Some(r) => v.members_of(r),
            None => vec![id.to_string()],
        }
    }

    /// The key (vault record id) the item must be sealed with.
    fn key_for(tree: &Tree, doc: &ItemDoc) -> Option<String> {
        let fs: Vec<String> = doc.folder_list().into_iter().filter(|f| tree.folders.contains_key(f)).collect();
        tree.key_of(&fs)
    }

    /// The background writer of a gated device: everything so far is on disk.
    fn flush(&mut self, i: usize) {
        let d = &mut self.devs[i];
        if d.gated {
            let c = d.rep.counter();
            d.rep.mark_durable(c);
            d.disk = Some(d.rep.clone());
            self.stats.flushes += 1;
        }
    }

    /// May device i send now? A gated device with unflushed own dots either
    /// flushes first (`flush_now`) or sits this one out.
    fn ready(&mut self, i: usize, reliable: bool) -> bool {
        if self.devs[i].rep.exposable() {
            return true;
        }
        if reliable || self.rng.chance(0.5) {
            self.flush(i);
            true
        } else {
            self.stats.held += 1;
            false
        }
    }

    fn live_ids(&self, i: usize, kind: &str) -> Vec<String> {
        self.devs[i].rep.records().filter(|r| r.kind == kind && r.is_live()).map(|r| r.id.clone()).collect()
    }

    fn rotate(&mut self, i: usize) {
        if !self.devs[i].rep.exposable() {
            self.flush(i);
        }
        let d = &mut self.devs[i];
        d.rotations += 1;
        let id = format!("{}r{}", d.base, d.rotations);
        if std::env::var("SIM_TRACE").is_ok() {
            eprintln!("step {} rotate {} -> {id} at counter {}", self.step, d.rep.device(), d.rep.counter());
        }
        d.rep.rotate(id.clone()).unwrap_or_else(|e| panic!("seed {}: rotate: {e:?}", self.seed));
        d.clock.set_device(id);
        // The store makes a rotation durable at once: after a power cut the
        // old id (which needed replacing) must not come back.
        self.flush(i);
        self.stats.rotations += 1;
    }

    /// A local commit, with the bookkeeping for the final checks.
    fn commit(&mut self, i: usize, ops: Vec<Op>) {
        if ops.is_empty() {
            return;
        }
        if self.devs[i].must_hello {
            // Mode B after a restore: compare counters with every peer first.
            for j in 0..self.devs.len() {
                if j != i && self.devs[i].rep.peer_saw_more(&self.devs[j].rep.hello_vector()) {
                    self.rotate(i);
                }
            }
            self.devs[i].must_hello = false;
        }
        if self.devs[i].rep.needs_rotation() {
            self.rotate(i);
        }
        let before: Vec<Vec<Dot>> = ops
            .iter()
            .map(|op| {
                let id = match op {
                    Op::Put { id, .. } | Op::Delete { id } => id,
                };
                self.devs[i].rep.record(id).map(|r| r.vers.iter().map(|x| x.dot.clone()).collect()).unwrap_or_default()
            })
            .collect();
        let v_before = self.devs[i].rep.vector().clone();
        let dots = match self.devs[i].rep.commit(&ops) {
            Ok(d) => d,
            Err(e) => fail!(self, "commit on {i}: {e:?}"),
        };
        for (op, dot) in ops.iter().zip(&dots) {
            if let (Op::Put { id, .. } | Op::Delete { id }, Some(_)) = (op, dot) {
                self.devs[i].dirty.insert(id.clone());
            }
        }
        for ((op, dot), prev) in ops.iter().zip(dots).zip(before) {
            let Some(dot) = dot else { continue };
            self.stats.writes += 1;
            for x in prev {
                self.killed.entry(x).or_default().push(dot.clone());
            }
            match op {
                Op::Put { .. } => {
                    self.issued.insert(dot);
                }
                Op::Delete { id } => self.deletes.push((id.clone(), dot, v_before.clone())),
            }
        }
    }

    fn put_item(&mut self, i: usize, id: &str, doc: &ItemDoc, tree: &Tree) -> Option<Op> {
        let key = Self::key_for(tree, doc);
        if let Some(k) = &key {
            if !self.devs[i].keys.contains(k) {
                return None; // the app would ask for the folder password first
            }
        }
        let plain = serde_json::to_string(doc).unwrap();
        Some(Op::Put { id: id.into(), kind: "i".into(), v: seal(&mut self.nonce, key.as_deref(), &plain), k: key })
    }

    /// A new folder password: its vault record op; the key is known here.
    fn new_vault(&mut self, i: usize, fid: &str, now: u64) -> (String, Op) {
        self.next_id += 1;
        let e = format!("e{}", self.next_id);
        let doc = VaultDoc { folder: fid.into(), lock: FolderLock { salt: e.clone(), iter: 1, check: "ok".into() }, created: now as i64 };
        let plain = serde_json::to_string(&doc).unwrap();
        self.vaults.insert(e.clone());
        self.devs[i].keys.insert(e.clone());
        (e.clone(), Op::Put { id: e, kind: VAULT.into(), v: seal(&mut self.nonce, None, &plain), k: None })
    }

    /// Ops that write a folder change and re-seal the items whose vault it
    /// changes (setting / removing a lock, deleting a locked folder).
    fn folder_change(&mut self, i: usize, fid: &str, new: Option<FolderDoc>, vault: Option<Op>) {
        let mut docs = self.folder_docs(i);
        let mut ops: Vec<Op> = vault.into_iter().collect();
        match &new {
            Some(f) => {
                docs.insert(fid.into(), (f.clone(), 1));
                let plain = serde_json::to_string(f).unwrap();
                ops.push(Op::Put { id: fid.into(), kind: "f".into(), v: seal(&mut self.nonce, None, &plain), k: None });
            }
            None => {
                docs.remove(fid);
                ops.push(Op::Delete { id: fid.into() });
            }
        }
        let tree = Tree::build(&docs);
        for id in self.live_ids(i, "i") {
            let Some(doc) = self.item_doc(i, &id) else { continue };
            let key = Self::key_for(&tree, &doc);
            let vers = &self.devs[i].rep.record(&id).unwrap().vers;
            if vers.iter().any(|x| x.k != key) {
                match self.put_item(i, &id, &doc, &tree) {
                    Some(op) => ops.push(op),
                    None => return, // cannot re-seal: the app refuses the change
                }
            }
        }
        self.commit(i, ops);
    }

    fn user_op(&mut self, i: usize) {
        let now = self.now(i);
        let docs = self.folder_docs(i);
        let tree = Tree::build(&docs);
        let fids: Vec<String> = tree.folders.keys().cloned().collect();
        let items = self.live_ids(i, "i");
        match self.rng.below(100) {
            0..=14 => {
                self.next_id += 1;
                let id = format!("i{}", self.next_id);
                // Most new items know their content; it repeats across devices.
                let ch = if self.rng.chance(0.7) { format!("h{}", self.rng.below(6)) } else { String::new() };
                let file = merge::FileInfo { ext: "jpg".into(), size: self.rng.below(9999) as u64, fk: format!("fk-{id}"), added: now as i64, ch, ..Default::default() };
                let mut doc = ItemDoc::new(&format!("pic {}", self.next_id), file, &mut self.devs[i].clock, now);
                for _ in 0..self.rng.below(3) {
                    let t = TAGS[self.rng.below(TAGS.len())];
                    doc.add_tag(t, &mut self.devs[i].clock, now);
                }
                if let Some(f) = self.rng.pick(&fids).filter(|_| self.rng.chance(0.5)) {
                    doc.add_folder(&f, &mut self.devs[i].clock, now);
                }
                if let Some(op) = self.put_item(i, &id, &doc, &tree) {
                    self.commit(i, vec![op]);
                }
            }
            15..=59 => {
                let Some(id) = self.rng.pick(&items) else { return };
                // Half the edits go to the merged entry the record is shown in
                // (every member, as the apps do), half to the record alone (an
                // older app, or a device that did not see the duplicates yet).
                let members = if self.rng.chance(0.5) { self.entry_members(i, &id) } else { vec![id.clone()] };
                let docs: Vec<(String, ItemDoc)> = members.iter().filter_map(|m| self.item_doc(i, m).map(|d| (m.clone(), d))).collect();
                if docs.is_empty() {
                    return;
                }
                let choice = self.rng.below(12);
                let (n, r) = (self.rng.below(1000), self.rng.next() as usize);
                let tag = TAGS[self.rng.below(TAGS.len())];
                let fid = self.rng.pick(&fids);
                let file2 = merge::FileInfo { ext: "png".into(), size: 7, fk: format!("fk2-{id}"), has_thumb: true, ch: if r % 3 == 0 { format!("h{}", n % 6) } else { String::new() }, ..Default::default() };
                if choice == 11 {
                    // 정리: the merged result to the representative, the rest deleted.
                    let Some(t) = dedupe::plan_tidy(&docs, None, &mut self.devs[i].clock, now) else { return };
                    let Some(op) = self.put_item(i, &t.keep.0, &t.keep.1, &tree) else { return };
                    let mut ops = vec![op];
                    ops.extend(t.delete.into_iter().map(|id| Op::Delete { id }));
                    self.commit(i, ops);
                    return;
                }
                let edit = |doc: &mut ItemDoc, c: &mut Clock, now: u64| match choice {
                    0 => doc.set_name(&format!("n{n}"), c, now),
                    1 => doc.set_star((n % 6) as u8, c, now),
                    2 => doc.set_annotation(&format!("note {}", n % 100), c, now),
                    3 => doc.set_url(&format!("https://x/{}", n % 100), c, now),
                    4 => doc.set_trashed(doc.deleted == 0, c, now),
                    5 => doc.add_tag(tag, c, now),
                    6 => {
                        let ts = doc.tag_list();
                        if !ts.is_empty() {
                            doc.remove_tag(&ts[r % ts.len()], c, now);
                        }
                    }
                    7 => {
                        if let Some(f) = &fid {
                            doc.add_folder(f, c, now);
                        }
                    }
                    8 => {
                        let fs = doc.folder_list();
                        if !fs.is_empty() {
                            doc.remove_folder(&fs[r % fs.len()], c, now);
                        }
                    }
                    // Back-fill of the content hash (several devices may do it at once).
                    10 => {
                        if doc.file.ch.is_empty() && !doc.file.fk.is_empty() {
                            let h = format!("h{}", doc.file.fk.bytes().map(|b| b as usize).sum::<usize>() % 6);
                            doc.set_ch(&h, c, now);
                        }
                    }
                    _ => doc.set_file(file2.clone(), c, now),
                };
                let (w, _) = dedupe::plan_edit(&docs, &mut self.devs[i].clock, now, edit);
                let mut ops = vec![];
                for (mid, d) in &w {
                    match self.put_item(i, mid, d, &tree) {
                        Some(op) => ops.push(op),
                        None => return,
                    }
                }
                self.commit(i, ops);
            }
            60..=67 => {
                // Permanent delete of 1–3 visible items (empty trash), some as
                // whole entries.
                let mut ops = vec![];
                for _ in 0..1 + self.rng.below(3) {
                    let Some(id) = self.rng.pick(&items) else { break };
                    let ids = if self.rng.chance(0.5) { self.entry_members(i, &id) } else { vec![id] };
                    for id in ids {
                        let Some(doc) = self.item_doc(i, &id) else { continue };
                        let vis = Self::key_for(&tree, &doc).map_or(true, |k| self.devs[i].keys.contains(&k));
                        if vis && !ops.iter().any(|o| matches!(o, Op::Delete { id: x } if *x == id)) {
                            ops.push(Op::Delete { id });
                        }
                    }
                }
                self.commit(i, ops);
            }
            68..=73 => {
                self.next_id += 1;
                let id = format!("f{}", self.next_id);
                let parent = self.rng.pick(&fids).filter(|_| self.rng.chance(0.5));
                let f = FolderDoc::new(&id, parent.as_deref(), &mut self.devs[i].clock, now);
                let plain = serde_json::to_string(&f).unwrap();
                let op = Op::Put { id, kind: "f".into(), v: seal(&mut self.nonce, None, &plain), k: None };
                self.commit(i, vec![op]);
            }
            74..=89 => {
                let Some(fid) = self.rng.pick(&fids) else { return };
                let mut f = docs[&fid].0.clone();
                let open = f.lock.as_ref().map_or(true, |k| self.devs[i].keys.contains(k));
                let mut vault = None;
                let c = &mut self.devs[i].clock;
                match self.rng.below(8) {
                    0 => f.set_name(&format!("folder {}", self.rng.below(100)), c, now),
                    1 => f.set_color("#ff0000", c, now),
                    2 | 3 => {
                        // Move anywhere, including under its own descendants.
                        let p = self.rng.pick(&fids).filter(|_| self.rng.chance(0.8));
                        f.set_parent(p.as_deref(), &mut self.devs[i].clock, now);
                    }
                    4 | 5 => {
                        // Set a password, or change it (knowing the current one).
                        if !open {
                            return;
                        }
                        if f.lock.is_some() {
                            self.stats.password_changes += 1;
                        }
                        let (e, op) = self.new_vault(i, &fid, now);
                        f.set_lock(Some(&e), &mut self.devs[i].clock, now);
                        vault = Some(op);
                    }
                    6 => {
                        if f.lock.is_some() && open {
                            f.set_lock(None, c, now);
                        } else {
                            return;
                        }
                    }
                    _ => {
                        if open {
                            self.folder_change(i, &fid, None, None);
                        }
                        return;
                    }
                }
                self.folder_change(i, &fid, Some(f), vault);
            }
            90..=93 => {
                // Library name.
                let mut doc = self
                    .devs[i]
                    .rep
                    .record("lib")
                    .filter(|r| r.is_live())
                    .and_then(|r| merge::decode::<MetaDoc>(r, &mut Self::opener(&self.devs[i].keys)))
                    .and_then(|s| merge::merge_meta(&s))
                    .map(|m| m.0)
                    .unwrap_or_default();
                doc.set("name", format!("Library {}", self.rng.below(50)).into(), &mut self.devs[i].clock, now);
                let plain = serde_json::to_string(&doc).unwrap();
                let op = Op::Put { id: "lib".into(), kind: "n".into(), v: seal(&mut self.nonce, None, &plain), k: None };
                self.commit(i, vec![op]);
            }
            _ => {
                // Enter or forget a folder password.
                if self.rng.chance(0.6) {
                    if let Some(v) = self.rng.pick(&self.vaults.iter().cloned().collect::<Vec<_>>()) {
                        self.devs[i].keys.insert(v);
                    }
                } else if let Some(v) = self.rng.pick(&self.devs[i].keys.iter().cloned().collect::<Vec<_>>()) {
                    self.devs[i].keys.remove(&v);
                }
            }
        }
    }

    /// The one automatic write: re-seal items sealed for the wrong vault.
    fn auto_reseal(&mut self, i: usize) -> usize {
        let keys = self.devs[i].keys.clone();
        let view = merge::view(&self.devs[i].rep, &keys, Self::opener(&keys));
        self.stats.needs_key += view.needs_key.len() as u64;
        if !view.broken.is_empty() {
            fail!(self, "device {i}: broken records {:?}", view.broken);
        }
        let tree = view.tree.clone();
        let mut ops = vec![];
        for id in view.reseal.keys() {
            let doc = self.item_doc(i, id).unwrap();
            if let Some(op) = self.put_item(i, id, &doc, &tree) {
                ops.push(op);
            }
        }
        let n = ops.len();
        self.stats.auto_reseals += n as u64;
        self.commit(i, ops);
        n
    }

    fn roundtrip(m: Msg) -> Msg {
        serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap()
    }

    fn hello(&mut self, a: usize, b: usize) {
        let (va, vb) = (self.devs[a].rep.hello_vector(), self.devs[b].rep.hello_vector());
        if self.devs[a].rep.peer_saw_more(&vb) {
            self.rotate(a);
        }
        if self.devs[b].rep.peer_saw_more(&va) {
            self.rotate(b);
        }
        self.belief[a][b] = vb;
        self.belief[b][a] = va;
    }

    /// a sends to b. `reliable` = no loss, no delay, fresh hello.
    fn sync(&mut self, a: usize, b: usize, reliable: bool) {
        if !self.ready(a, reliable) {
            return;
        }
        if reliable || self.rng.chance(0.6) || self.belief[a][b].is_empty() {
            self.hello(a, b);
        }
        let for_v = self.belief[a][b].clone();
        match self.devs[a].rep.delta_for(&for_v) {
            Err(Error::NeedFull) => self.full(a, b),
            Err(e) => fail!(self, "delta_for: {e:?}"),
            Ok(d) => {
                let mut msgs = delta_messages(&d, 600);
                if !reliable && self.rng.chance(0.05) {
                    let k = self.rng.below(msgs.len());
                    msgs.remove(k);
                }
                if !reliable && self.rng.chance(0.08) {
                    self.stats.delayed += 1;
                    self.flight.push((a, b, msgs));
                } else {
                    self.deliver(a, b, msgs);
                }
            }
        }
    }

    fn deliver(&mut self, a: usize, b: usize, msgs: Vec<Msg>) {
        let mut asm = Assembler::new();
        let mut got = None;
        for m in msgs {
            match asm.push(Self::roundtrip(m)) {
                Assembled::Delta(d) => got = Some(d),
                Assembled::Broken => {}
                _ => {}
            }
        }
        let Some(d) = got else {
            self.stats.broken += 1;
            return;
        };
        // The by-value apply (P5) gives exactly the same replica and report.
        let mut twin = self.devs[b].rep.clone();
        let owned = twin.apply_delta_owned(d.clone());
        let res = self.devs[b].rep.apply_delta(&d);
        let same = match (&owned, &res) {
            (Ok(x), Ok(y)) => x == y && twin.vector() == self.devs[b].rep.vector() && twin.digest() == self.devs[b].rep.digest() && twin.records().eq(self.devs[b].rep.records()) && twin.horizon() == self.devs[b].rep.horizon() && twin.tomb_count() == self.devs[b].rep.tomb_count(),
            (Err(x), Err(y)) => x == y,
            _ => false,
        };
        if !same {
            fail!(self, "apply_delta_owned differs from apply_delta: {owned:?} vs {res:?}");
        }
        match res {
            Ok(ap) => {
                self.devs[b].dirty.extend(ap.changed.iter().cloned());
                self.stats.deltas += 1;
                if ap.rotate {
                    self.rotate(b);
                }
                self.belief[a][b] = self.devs[b].rep.hello_vector(); // ack
            }
            Err(Error::Gap) => {
                self.stats.gaps += 1;
                self.belief[a][b] = self.devs[b].rep.hello_vector(); // hello again
            }
            Err(e) => fail!(self, "apply_delta {a}->{b}: {e:?}"),
        }
    }

    fn full(&mut self, a: usize, b: usize) {
        let l = self.devs[a].rep.listing().unwrap_or_else(|e| fail!(self, "listing: {e:?}"));
        let mut asm = Assembler::new();
        let mut got = None;
        for m in listing_messages(&l, 600) {
            if let Assembled::Listing(x) = asm.push(Self::roundtrip(m)) {
                got = Some(x);
            }
        }
        let l = got.expect("listing reassembles");
        let wants = self.devs[b].rep.full_wants(&l);
        let fetched = self.devs[a].rep.fetch(&wants).unwrap_or_else(|e| fail!(self, "fetch: {e:?}"));
        let fetched: Vec<_> = match Self::roundtrip(Msg::FullData { records: fetched, last: true }) {
            Msg::FullData { records, .. } => records,
            _ => unreachable!(),
        };
        match self.devs[b].rep.apply_full(&l, &fetched) {
            Ok(ap) => {
                self.devs[b].dirty.extend(ap.changed.iter().cloned());
                self.stats.fulls += 1;
                if ap.rotate {
                    self.rotate(b);
                }
                self.belief[a][b] = self.devs[b].rep.hello_vector();
            }
            Err(e) => fail!(self, "apply_full {a}->{b}: {e:?}"),
        }
    }

    fn restore(&mut self, i: usize, json: &str) {
        let snap: Snapshot = serde_json::from_str(json).unwrap();
        let cap = self.devs[i].cap;
        let mut rep = Replica::restore(&snap, cap).unwrap_or_else(|e| fail!(self, "restore: {e:?}"));
        let d = &mut self.devs[i];
        rep.set_gated(d.gated);
        d.clock = Clock::new(rep.device().to_string());
        d.disk = d.gated.then(|| rep.clone());
        d.rep = rep;
        d.reset = true;
    }

    /// Power cut on a gated device: back to its last flush, keeping its id.
    /// Only dots nobody has seen may be lost, so no rotation is needed.
    fn power_cut(&mut self, i: usize) {
        let Some(disk) = self.devs[i].disk.clone() else { return };
        self.stats.power_cuts += 1;
        assert_eq!(disk.device(), self.devs[i].rep.device(), "rotations are flushed at once");
        // The dots this cut loses: (disk counter, counter before the cut].
        let (dev, n, before) = (disk.device().to_string(), disk.counter(), self.devs[i].rep.counter());
        self.stats.lost_unexposed += before - n;
        self.flight.retain(|(from, _, _)| *from != i);
        let d = &mut self.devs[i];
        d.clock = Clock::new(disk.device().to_string());
        d.rep = disk;
        d.reset = true;
        self.forget_lost_dots();
        // (A peer may have seen more of this id for another reason: a restored
        // backup that has not met it yet. Only the lost range counts here.)
        for j in 0..self.devs.len() {
            if j != i && self.devs[j].rep.vector().get(&dev).min(before) > n {
                fail!(self, "power cut on {i} lost a dot that device {j} has seen");
            }
        }
        for (_, _, msgs) in &self.flight {
            for m in msgs {
                if let Msg::DeltaEnd { vs, .. } = m {
                    if vs.get(&dev).min(before) > n {
                        fail!(self, "power cut on {i} lost a dot that is in flight");
                    }
                }
            }
        }
    }

    /// Restore an old backup: everything written since is lost on this device.
    fn rollback(&mut self, i: usize) {
        if self.devs[i].backups.is_empty() {
            return;
        }
        // Backups taken after the restored one describe a history that no
        // longer exists (restoring one later would be a copy of the store,
        // not a rollback): drop them, so the remaining ones are ancestors.
        let k = self.rng.below(self.devs[i].backups.len());
        self.devs[i].backups.truncate(k + 1);
        let json = self.devs[i].backups[k].clone();
        self.stats.rollbacks += 1;
        if std::env::var("SIM_TRACE").is_ok() {
            eprintln!("step {} rollback dev {i} ({})", self.step, self.devs[i].rep.device());
        }
        self.flight.retain(|(from, _, _)| *from != i);
        self.restore(i, &json);
        let dev = self.devs[i].rep.device().to_string();
        let seen_by_others = (0..self.devs.len()).filter(|&j| j != i).map(|j| self.devs[j].rep.vector().get(&dev)).max().unwrap_or(0);
        self.forget_lost_dots();
        if self.rng.chance(0.5) {
            // Mode A (recommended): a restored store always takes a new id.
            self.rotate(i);
        } else {
            // Mode B (§2.6-2): keep the id until counters were compared.
            self.devs[i].must_hello = true;
            if std::env::var("SIM_TRACE").is_ok() {
                eprintln!("  restored {} counter {} V {:?}, others saw {seen_by_others}", dev, self.devs[i].rep.counter(), self.devs[i].rep.vector().get(&dev));
            }
        }
    }

    /// After a rollback, dots no replica covers any more (they lived only
    /// in the rolled-back state, possibly of several devices) are gone for
    /// good, and a device that kept its id may issue the same numbers again.
    /// Backups are ancestors of the current state and in-flight deltas come
    /// from devices whose vectors still cover them, so the replicas'
    /// vectors are the whole universe.
    fn forget_lost_dots(&mut self) {
        let mut top = VClock::new();
        for d in &self.devs {
            top.join(d.rep.vector());
        }
        let gone = |d: &Dot| !top.covers(d);
        self.issued.retain(|d| !gone(d));
        self.killed.retain(|d, _| !gone(d));
        for ks in self.killed.values_mut() {
            ks.retain(|d| !gone(d));
        }
        self.deletes.retain(|(_, t, _)| !gone(t));
    }

    /// The incremental view (P5) brought up to date with the ids the store
    /// reported equals the full merge, and its change report names every
    /// item, tree and meta difference from its previous state.
    fn check_merger(&mut self, i: usize) {
        let d = &mut self.devs[i];
        let keys = d.keys.clone();
        let (vector, digest) = (d.rep.vector().clone(), d.rep.digest());
        let old = d.merger.view().clone();
        let ids = std::mem::take(&mut d.dirty);
        let reset = std::mem::replace(&mut d.reset, false);
        let ch = if reset {
            d.merger.update(&d.rep, None, &keys, Self::opener(&keys))
        } else {
            d.merger.update(&d.rep, Some(&mut ids.iter().map(String::as_str)), &keys, Self::opener(&keys))
        };
        let full = merge::view(&d.rep, &keys, Self::opener(&keys));
        let new = d.merger.view();
        if *new != full {
            let diff: Vec<&String> = full.items.keys().chain(new.items.keys()).filter(|id| full.items.get(*id) != new.items.get(*id)).collect();
            fail!(
                self,
                "device {i}: incremental view differs from the full merge (ids {ids:?}, reset {reset}): items {diff:?}, tree {}, meta {}, hidden {}, needs_key {}, reseal {}, vaults {}, broken {:?} vs {:?}",
                new.tree == full.tree,
                new.meta == full.meta,
                new.hidden == full.hidden,
                new.needs_key == full.needs_key,
                new.reseal == full.reseal,
                new.vaults == full.vaults,
                new.broken,
                full.broken
            );
        }
        let moved = |id: &String| old.items.get(id) != new.items.get(id) || old.hidden.contains(id) != new.hidden.contains(id) || old.needs_key.get(id) != new.needs_key.get(id) || old.reseal.get(id) != new.reseal.get(id) || old.broken.contains(id) != new.broken.contains(id);
        let ids_all: BTreeSet<&String> = old.items.keys().chain(new.items.keys()).chain(old.hidden.iter()).chain(new.hidden.iter()).chain(old.needs_key.keys()).chain(new.needs_key.keys()).chain(old.reseal.keys()).chain(new.reseal.keys()).collect();
        let item_ids: BTreeSet<&String> = ids_all.into_iter().filter(|id| d.rep.record(id).map_or(true, |r| r.kind == "i")).collect();
        for id in item_ids {
            if moved(id) && !ch.items.contains(id) && !ch.full {
                fail!(self, "device {i}: item {id} changed in the view but is not in the change report");
            }
        }
        if (old.tree != new.tree || old.vaults != new.vaults) && !ch.tree && !ch.full {
            fail!(self, "device {i}: tree changed but not reported");
        }
        let others = |v: &merge::View| v.broken.iter().filter(|id| d.rep.record(id).is_some_and(|r| r.kind != "i")).cloned().collect::<BTreeSet<_>>();
        if (old.meta != new.meta || others(&old) != others(new)) && !ch.meta && !ch.full {
            fail!(self, "device {i}: meta changed but not reported");
        }
        // Entries: every changed one reported, replacements exactly as shown.
        let ents = |v: &merge::View| v.entries().map(|e| e.id.clone()).collect::<BTreeSet<_>>();
        let (eo, en) = (ents(&old), ents(new));
        for id in eo.union(&en) {
            if old.entry(id) != new.entry(id) && !ch.full && !ch.entries.contains(id) {
                fail!(self, "device {i}: entry {id} changed but is not in the change report");
            }
        }
        if !ch.full {
            for (a, b) in &ch.replaced {
                if new.entry(a).is_some() || new.entry(b).is_none() {
                    fail!(self, "device {i}: replacement {a} -> {b} does not hold");
                }
            }
            for a in eo.difference(&en) {
                let want = old.members_of(a).iter().find_map(|m| new.shown_as(m).map(String::from));
                if want.is_some() && ch.replaced.get(a) != want.as_ref() {
                    fail!(self, "device {i}: entry {a} is now shown as {want:?} but the report says {:?}", ch.replaced.get(a));
                }
            }
        }
        if let Err(e) = check_entries(new) {
            fail!(self, "device {i}: {e}");
        }
        if *d.rep.vector() != vector || d.rep.digest() != digest {
            fail!(self, "device {i}: merging wrote to the store (G8)");
        }
    }

    fn check_pairs(&mut self) {
        let n = self.devs.len();
        for a in 0..n {
            for b in a + 1..n {
                if self.devs[a].rep.vector() == self.devs[b].rep.vector() && self.devs[a].rep.digest() != self.devs[b].rep.digest() {
                    fail!(self, "devices {a} and {b} have equal vectors but different digests");
                }
            }
        }
    }

    fn run(&mut self, steps: u64) {
        let n = self.devs.len();
        for step in 0..steps {
            self.step = step;
            let i = self.rng.below(n);
            let present = |w: &World, k: usize| w.devs[k].absent_until <= step;
            match self.rng.below(1000) {
                0..=449 => self.user_op(i),
                450..=799 => {
                    let j = self.rng.below(n);
                    if i != j && present(self, i) && present(self, j) {
                        self.sync(i, j, false);
                    }
                }
                800..=859 => {
                    if !self.flight.is_empty() {
                        let k = self.rng.below(self.flight.len());
                        let (a, b, msgs) = self.flight.remove(k);
                        if present(self, b) {
                            self.deliver(a, b, msgs);
                        }
                    }
                }
                860..=874 => {
                    let j = self.rng.below(n);
                    if i != j && present(self, i) && present(self, j) && self.ready(i, false) {
                        self.stats.forced_fulls += 1;
                        self.full(i, j);
                    }
                }
                875..=904 => {
                    self.auto_reseal(i);
                }
                905..=929 => {
                    // A copy of the folder holds what is on disk.
                    let src = self.devs[i].disk.as_ref().unwrap_or(&self.devs[i].rep);
                    let json = serde_json::to_string(&src.snapshot()).unwrap();
                    let b = &mut self.devs[i].backups;
                    if b.len() >= 3 {
                        b.remove(0);
                    }
                    b.push(json);
                }
                930..=939 => {
                    // Clean restart: write out and load again, nothing lost.
                    self.flush(i);
                    let json = serde_json::to_string(&self.devs[i].rep.snapshot()).unwrap();
                    let digest = self.devs[i].rep.digest();
                    self.restore(i, &json);
                    assert_eq!(self.devs[i].rep.digest(), digest);
                }
                940..=943 => self.rollback(i),
                944..=946 => self.power_cut(i),
                947..=954 => {
                    if self.devs[i].absent_until <= step {
                        self.devs[i].absent_until = step + 200 + self.rng.below(800) as u64;
                    }
                }
                955..=959 => {
                    let caps = [2usize, 5, 30, 100_000];
                    let cap = caps[self.rng.below(caps.len())];
                    self.devs[i].cap = cap;
                    let h = self.devs[i].rep.horizon().clone();
                    self.devs[i].rep.set_tomb_cap(cap);
                    if self.devs[i].rep.horizon() != &h {
                        self.stats.pruned_horizons += 1;
                    }
                }
                960..=979 => self.flush(i),
                _ => self.user_op(i),
            }
            self.check_pairs();
            // The incremental view: the device that acted, and now and then all.
            self.check_merger(i);
            if step % 50 == 0 {
                for k in 0..n {
                    self.check_merger(k);
                }
            }
            if step % 97 == 0 {
                for (k, d) in self.devs.iter().enumerate() {
                    if d.rep.recompute_digest() != d.rep.digest_raw() {
                        fail!(self, "device {k}: incremental digest drifted");
                    }
                }
            }
        }
    }

    fn all_equal(&self) -> bool {
        self.devs.windows(2).all(|w| w[0].rep.vector() == w[1].rep.vector() && w[0].rep.digest() == w[1].rep.digest())
    }

    fn converge(&mut self) {
        let n = self.devs.len();
        for _ in 0..20 {
            for a in 0..n {
                for b in 0..n {
                    if a != b {
                        self.sync(a, b, true);
                    }
                }
            }
            if self.all_equal() {
                return;
            }
        }
        fail!(self, "sync did not converge");
    }

    /// Sync to quiescence, letting devices do their automatic re-seals,
    /// and check that the automatic writes stop.
    fn quiesce(&mut self) {
        let n = self.devs.len();
        self.flight.clear();
        for d in &mut self.devs {
            d.absent_until = 0;
        }
        for round in 0.. {
            self.converge();
            let writes: usize = (0..n).map(|i| self.auto_reseal(i)).sum();
            if writes == 0 {
                return;
            }
            if round > 4 {
                fail!(self, "automatic re-seals do not stop ({writes} in round {round})");
            }
        }
    }

    fn final_checks(&mut self) {
        self.step = u64::MAX;
        self.quiesce();
        // Then every device opens every vault: the stragglers get re-sealed once.
        let all = self.vaults.clone();
        for d in &mut self.devs {
            d.keys = all.clone();
        }
        self.quiesce();
        let n = self.devs.len();
        for i in 0..n {
            self.flush(i);
        }
        let v = self.devs[0].rep.vector().clone();
        for i in 1..n {
            assert_eq!(self.devs[i].rep.vector(), &v, "seed {}: vectors", self.seed);
            assert_eq!(self.devs[i].rep.digest(), self.devs[0].rep.digest(), "seed {}: digests", self.seed);
            assert_eq!(self.devs[i].rep.listing().unwrap().entries.iter().filter(|e| !e.vers.is_empty()).map(|e| (&e.id, &e.vers)).collect::<Vec<_>>(), self.devs[0].rep.listing().unwrap().entries.iter().filter(|e| !e.vers.is_empty()).map(|e| (&e.id, &e.vers)).collect::<Vec<_>>());
        }
        // Merged views agree, with all keys and with none.
        for keys in [all.clone(), BTreeSet::new()] {
            let v0 = merge::view(&self.devs[0].rep, &keys, Self::opener(&keys));
            assert!(v0.broken.is_empty(), "seed {}: broken records {:?}", self.seed, v0.broken);
            if keys == all {
                assert!(v0.reseal.is_empty(), "seed {}: re-seal pending after quiescence", self.seed);
                assert!(v0.hidden.is_empty() && v0.needs_key.is_empty());
            }
            for i in 1..n {
                let vi = merge::view(&self.devs[i].rep, &keys, Self::opener(&keys));
                if vi != v0 {
                    fail!(self, "merged views differ between 0 and {i}");
                }
            }
            if keys == all {
                self.stats.lifted += v0.tree.lifted.len() as u64;
                self.stats.siblings_seen += v0.items.values().filter(|x| x.siblings > 1).count() as u64;
                self.stats.merged += v0.groups.len() as u64;
                self.stats.merged_records += v0.rep_of.len() as u64;
            }
        }
        // The incremental views, with all keys and then none.
        for keys in [all.clone(), BTreeSet::new()] {
            for i in 0..n {
                self.devs[i].keys = keys.clone();
                self.check_merger(i);
            }
        }
        // Exactly the covered writes that no covered write replaced are alive.
        let alive: BTreeSet<Dot> = self.devs[0].rep.records().flat_map(|r| r.vers.iter().map(|x| x.dot.clone())).collect();
        let expected: BTreeSet<Dot> = self
            .issued
            .iter()
            .filter(|d| v.covers(d) && !self.killed.get(*d).map_or(false, |ks| ks.iter().any(|k| v.covers(k))))
            .cloned()
            .collect();
        if alive != expected {
            let lost: Vec<_> = expected.difference(&alive).collect();
            let back: Vec<_> = alive.difference(&expected).collect();
            fail!(self, "live versions wrong: lost {lost:?}, resurrected or unknown {back:?}");
        }
        // A permanently deleted record only comes back through a concurrent edit.
        for (id, t, vdel) in &self.deletes {
            if !v.covers(t) {
                continue;
            }
            if let Some(r) = self.devs[0].rep.record(id) {
                for x in &r.vers {
                    if vdel.covers(&x.dot) {
                        fail!(self, "{id} resurrected: version {} was seen by the delete {t}", x.dot);
                    }
                }
            }
        }
    }
}

/// G2 (no two entries with the same key) and G3 (every shown record in
/// exactly one entry, every group of two or more records shown merged).
fn check_entries(v: &merge::View) -> Result<(), String> {
    let mut keys = BTreeSet::new();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for e in v.entries() {
        if let Some(k) = dedupe::group_key(e) {
            if !keys.insert(k.clone()) {
                return Err(format!("G2: two entries with key {k:?}"));
            }
        }
        let ms = if e.members.is_empty() { vec![e.id.clone()] } else { e.members.clone() };
        if e.members.len() == 1 || ms[0] != e.id || ms.windows(2).any(|w| w[0] >= w[1]) {
            return Err(format!("entry {} has members {:?}", e.id, e.members));
        }
        for x in ms {
            if seen.insert(x.clone(), e.id.clone()).is_some() {
                return Err(format!("G3: {x} in two entries"));
            }
        }
    }
    if !seen.keys().eq(v.items.keys()) {
        return Err("G3: shown records and entry members differ".into());
    }
    Ok(())
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|s| s.parse().ok()).unwrap_or(default)
}

#[test]
fn simulation() {
    let seeds = env("SIM_SEEDS", 40);
    let steps = env("SIM_STEPS", 3000);
    let seed0 = env("SIM_SEED0", 1);
    let mut total = Stats::default();
    let mut failed = vec![];
    for seed in seed0..seed0 + seeds {
        let n = 3 + (seed % 3) as usize;
        let run = std::panic::catch_unwind(|| {
            let mut w = World::new(seed, n);
            w.run(steps);
            w.final_checks();
            if std::env::var("SIM_PRINT").is_ok() {
                // Fingerprint to compare native and wasm runs of the same seed.
                println!("seed {seed} digest {} vector {:?}", w.devs[0].rep.digest(), w.devs[0].rep.vector());
            }
            w.stats
        });
        let Ok(s) = run else {
            failed.push(seed);
            continue;
        };
        let s = &s;
        total.writes += s.writes;
        total.deltas += s.deltas;
        total.fulls += s.fulls;
        total.forced_fulls += s.forced_fulls;
        total.gaps += s.gaps;
        total.broken += s.broken;
        total.delayed += s.delayed;
        total.rotations += s.rotations;
        total.rollbacks += s.rollbacks;
        total.auto_reseals += s.auto_reseals;
        total.lifted += s.lifted;
        total.siblings_seen += s.siblings_seen;
        total.pruned_horizons += s.pruned_horizons;
        total.flushes += s.flushes;
        total.held += s.held;
        total.power_cuts += s.power_cuts;
        total.lost_unexposed += s.lost_unexposed;
        total.needs_key += s.needs_key;
        total.password_changes += s.password_changes;
        total.merged += s.merged;
        total.merged_records += s.merged_records;
    }
    println!("{seeds} seeds x {steps} steps: {total:?}");
    assert!(failed.is_empty(), "failing seeds: {failed:?}");
    // The run must actually exercise the hard paths.
    assert!(total.fulls > total.forced_fulls, "no full reconcile forced by pruning");
    assert!(total.gaps > 0 && total.broken > 0 && total.rotations > 0 && total.rollbacks > 0);
    assert!(total.auto_reseals > 0 && total.siblings_seen > 0);
    assert!(total.power_cuts > 0 && total.lost_unexposed > 0 && total.held > 0, "the durability gate was not exercised");
    assert!(total.needs_key > 0 && total.password_changes > 0, "old folder passwords were not exercised");
    assert!(total.merged > 0, "no entries with equal content were merged");
}

/// §2.6-2 alone cannot protect a restored copy that writes before it meets
/// the peer that saw its later dots: the same dot gets two contents. The
/// core notices when both reach one replica (or digests differ at equal
/// vectors); a restored store must therefore take a new device id.
#[test]
fn restored_copy_writing_before_hello_collides() {
    let mut a = Replica::new("lib", "a");
    let mut b = Replica::new("lib", "b");
    a.put("x", "i", "v1", None).unwrap();
    let backup = a.snapshot();
    a.put("y", "i", "v2", None).unwrap(); // a:2
    b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
    let mut restored = Replica::restore(&backup, 100).unwrap();
    restored.put("z", "i", "other", None).unwrap(); // a:2 again, different record
    // b does not see the problem by vectors (it covers a:2 already) …
    assert!(!restored.peer_saw_more(b.vector()));
    let d = restored.delta_for(&backup.v).unwrap();
    // … but the dot index does.
    assert_eq!(b.apply_delta(&d), Err(Error::Collision(Dot::new("a", 2))));
}
