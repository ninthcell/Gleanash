//! Locked folders and the folder tree (`merge.rs`: `view`, `access`,
//! `Tree::build`, `Tree::key_of`, `Merger`) against the Lean models
//! verify/SyncModel/Tree.lean and Vault.lean.
//!
//! `locked_folders_match_the_model`: random histories of three devices on
//! real `Replica`s: folders created, moved (cycles arise from concurrent
//! moves), deleted; passwords set, changed, removed; items created, edited,
//! moved in and out of folders, deleted; folder passwords entered and
//! forgotten; deltas both ways; and the automatic re-seal as `Session`
//! issues it (`refresh` → `reseal`, tried once per version set). Writes are
//! made as `Session::edit_items` / `edit_folders` make them (an item is
//! sealed with `key_for`; a tree change re-seals the readable items whose key
//! changes in the same commit, a new vault record first). Sealing is
//! symbolic: the payload is `key|plaintext`, and a device opens a version only
//! with the library key or an opened vault key. At every step, for the acting
//! device (all devices every 8 steps):
//! - `view` = the incremental `Merger`;
//! - the tree equals `Tree.lean`'s `tree` (dangling parent at the top, the
//!   largest `(parent stamp, id)` of each cycle lifted) and has no cycle;
//! - every item is placed where `Vault.lean`'s `classify` puts it, with the
//!   rule the code now follows (VERIFY_FINDINGS C1–C3, the strong reading of
//!   V1 that `shown_single_lock` proves for one lock): the key is `keyOf`
//!   over the stored parent links (each folder visited once: the cycle rule
//!   moves a folder on screen only), an item is shown only if every locked
//!   folder above it is open, and the automatic re-seal goes away from a lock
//!   only when no folder has that password any more. Checked directly as
//!   well: a shown item has every lock above it open, and no lifted folder's
//!   items are shown or re-sealed without the lock above them;
//! - V3: every version sealed with `k` has vault record `k` in the same
//!   replica, and nothing is `broken`.
//! Then the quiescent phase (V2): all devices sync to the same state, the
//! stale set `S` (siblings sealed with another key than the item needs) is
//! fixed, one device has every password; re-seals and syncs interleave until
//! nothing fires. Checked: every re-seal is triggered by a sibling in `S`,
//! targets the key the model computes, lowers the measure `μ` (per device,
//! the stale siblings it has not superseded) by at least one, syncs never
//! raise it, and the count stays ≤ `|devices| · |S|` (`reseal_count_le`).
//! At the end all replicas are equal and every item is sealed with its key.
//!
//! `tree_matches_the_model`: `Tree::build` against `Tree.lean`'s `tree` on
//! every parent map of up to 5 folders and on random sets of up to 40.
//!
//! `VAULT_SEEDS` (default 150) and `VAULT_STEPS` (default 250) tune the first.

use gleanash_core::merge::{decode, merge_folder, merge_item, view, FileInfo, FolderDoc, FolderLock, ItemDoc, Merger, Tree, VaultDoc, View};
use gleanash_core::store::VAULT;
use gleanash_core::{Clock, Dot, Op, Record, Replica, VClock, Version};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Coverage: hidden, needs key, shown, shown + re-seal, lifted folders, nested locks.
static SEEN: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
fn seen(i: usize) {
    SEEN[i].fetch_add(1, Relaxed);
}

struct Rng(u64);

impl Rng {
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
    fn pick<'a, T>(&mut self, v: &'a [T]) -> Option<&'a T> {
        if v.is_empty() {
            None
        } else {
            Some(&v[self.below(v.len())])
        }
    }
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

// ---------------------------------------------------------------- symbolic sealing

fn seal(key: Option<&str>, plain: &impl serde::Serialize) -> String {
    format!("{}|{}", key.unwrap_or("DK"), serde_json::to_string(plain).unwrap())
}

/// Opens a version iff it is sealed with the library key or with an opened key.
fn opener(keys: &BTreeSet<String>) -> impl FnMut(&Record, &Version) -> Option<String> + '_ {
    move |_, x| {
        let (k, p) = x.v.split_once('|')?;
        let ok = match &x.k {
            None => k == "DK",
            Some(kk) => k == kk && keys.contains(kk),
        };
        ok.then(|| p.to_string())
    }
}

fn readable(r: &Record, open: &BTreeSet<String>) -> bool {
    r.vers.iter().all(|x| x.k.as_ref().map_or(true, |k| open.contains(k)))
}

// ---------------------------------------------------------------- the models (Tree.lean, Vault.lean)

type Folders = BTreeMap<String, (FolderDoc, usize)>;

/// `Tree.tree`: the dangling rule (`eff`), and on each cycle of `eff` the
/// folder with the largest `(parent stamp, id)` lifted (`Lifted`).
fn model_tree(fs: &BTreeMap<String, (Option<String>, String)>) -> (BTreeMap<String, Option<String>>, BTreeSet<String>) {
    let eff: BTreeMap<&str, Option<&str>> = fs.iter().map(|(id, (p, _))| (id.as_str(), p.as_deref().filter(|p| fs.contains_key(*p)))).collect();
    let key = |f: &str| (fs[f].1.clone(), f.to_string());
    let mut lifted = BTreeSet::new();
    for x in fs.keys() {
        // Orbit of x, and whether x is on a cycle (`OnCycle`).
        let mut orbit = vec![x.as_str()];
        let mut cur = eff[x.as_str()];
        let mut on = false;
        for _ in 0..=fs.len() {
            match cur {
                Some(c) if c == x => {
                    on = true;
                    break;
                }
                Some(c) => {
                    orbit.push(c);
                    cur = eff[c];
                }
                None => break,
            }
        }
        if on && orbit.iter().all(|y| key(y) <= key(x)) {
            lifted.insert(x.clone());
        }
    }
    let tree = eff.iter().map(|(id, p)| (id.to_string(), if lifted.contains(*id) { None } else { p.map(String::from) })).collect();
    (tree, lifted)
}

fn tree_input(fs: &Folders) -> BTreeMap<String, (Option<String>, String)> {
    fs.iter().map(|(id, (d, _))| (id.clone(), (d.parent.clone(), d.h.get("parent").cloned().unwrap_or_default()))).collect()
}

/// `Vault.nearest` with fuel `n`.
fn model_nearest(tree: &BTreeMap<String, Option<String>>, lock: &BTreeMap<String, Option<String>>, f: &str, n: usize) -> Option<String> {
    let mut cur = f.to_string();
    for _ in 0..n {
        if lock[&cur].is_some() {
            return Some(cur);
        }
        match &tree[&cur] {
            None => return None,
            Some(g) => cur = g.clone(),
        }
    }
    None
}

/// `Vault.keyOf` (`mem`: merged membership of existing folders, sorted).
#[allow(dead_code)]
fn model_key_of(tree: &BTreeMap<String, Option<String>>, lock: &BTreeMap<String, Option<String>>, mem: &BTreeSet<String>) -> Option<String> {
    mem.iter().find_map(|f| model_nearest(tree, lock, f, tree.len() + 1)).and_then(|v| lock[&v].clone())
}

/// The folders above an item along the stored parent links (`raw`: the
/// stored parent if that folder exists), its folders in id order, each folder
/// once (C1).
fn model_above(raw: &BTreeMap<String, Option<String>>, mem: &BTreeSet<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for f in mem {
        let mut cur = Some(f.clone());
        while let Some(c) = cur {
            if !seen.insert(c.clone()) {
                break;
            }
            cur = raw[&c].clone();
            out.push(c);
        }
    }
    out
}

/// The sealing key (the first lock above) and every lock above.
fn model_keys(raw: &BTreeMap<String, Option<String>>, lock: &BTreeMap<String, Option<String>>, mem: &BTreeSet<String>) -> (Option<String>, BTreeSet<String>) {
    let above = model_above(raw, mem);
    let key = above.iter().find_map(|f| lock[f].clone());
    (key, above.iter().filter_map(|f| lock[f].clone()).collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Hidden,
    NeedsKey(BTreeSet<String>),
    Broken,
    Shown(Option<Option<String>>),
}

/// `Vault.classify`, with the strong lock rule (C1–C3): `keys` gives the
/// sealing key and every lock above.
fn model_classify(vers: &[Option<String>], vaults: &BTreeSet<String>, current: &BTreeSet<String>, open: &BTreeSet<String>, keys: impl FnOnce() -> (Option<String>, BTreeSet<String>)) -> Place {
    let missing: BTreeSet<String> = vers.iter().flatten().filter(|k| !open.contains(*k)).cloned().collect();
    if missing.is_empty() {
        let (key, locks) = keys();
        if key.as_ref().map_or(true, |k| open.contains(k)) && locks.iter().all(|k| open.contains(k)) {
            let reseal = if vers.iter().all(|v| *v == key) {
                None
            } else if key.is_some() || vers.iter().flatten().all(|k| !current.contains(k)) {
                Some(key)
            } else {
                None // away from a lock that is still some folder's password: no
            };
            Place::Shown(reseal)
        } else {
            Place::Hidden
        }
    } else if missing.iter().any(|k| !vaults.contains(k)) {
        Place::Broken
    } else if missing.iter().any(|k| current.contains(k)) {
        Place::Hidden
    } else {
        Place::NeedsKey(missing)
    }
}

fn place_in(v: &View, id: &str) -> Option<Place> {
    if v.items.contains_key(id) {
        Some(Place::Shown(v.reseal.get(id).cloned()))
    } else if v.hidden.contains(id) {
        Some(Place::Hidden)
    } else if let Some(m) = v.needs_key.get(id) {
        Some(Place::NeedsKey(m.clone()))
    } else if v.broken.contains(id) {
        Some(Place::Broken)
    } else {
        None
    }
}

// ---------------------------------------------------------------- devices, written as `Session` writes

struct Dev {
    rep: Replica,
    clock: Clock,
    open: BTreeSet<String>,
    tried: HashSet<(String, Vec<Dot>)>,
    merger: Merger,
}

#[derive(Default)]
struct World {
    now: u64,
    next_id: u64,
    /// Every dot: its record and the vector its writer had (`Event.ctx`).
    log: HashMap<Dot, (String, VClock)>,
}

impl World {
    fn id(&mut self, p: &str) -> String {
        self.next_id += 1;
        format!("{p}{}", self.next_id)
    }
}

fn commit(d: &mut Dev, w: &mut World, ops: Vec<Op>) {
    if ops.is_empty() {
        return;
    }
    let mut ctx = d.rep.vector().clone();
    let dots = d.rep.commit(&ops).unwrap_or_else(|e| panic!("commit refused: {e:?} {ops:?}"));
    for (op, dot) in ops.iter().zip(dots) {
        if let Some(dot) = dot {
            let id = match op {
                Op::Put { id, .. } | Op::Delete { id } => id.clone(),
            };
            w.log.insert(dot.clone(), (id, ctx.clone()));
            ctx.raise(&dot.dev, dot.n);
        }
    }
}

fn folder_docs(rep: &Replica) -> Folders {
    let none = BTreeSet::new();
    rep.records()
        .filter(|r| r.is_live() && r.kind == "f")
        .filter_map(|r| decode::<FolderDoc>(r, &mut opener(&none)).and_then(|s| merge_folder(&s)).map(|d| (r.id.clone(), (d, r.vers.len()))))
        .collect()
}

fn item_doc(rep: &Replica, id: &str, open: &BTreeSet<String>) -> Option<ItemDoc> {
    let r = rep.record(id).filter(|r| r.is_live() && r.kind == "i")?;
    if !readable(r, open) {
        return None;
    }
    merge_item(&decode::<ItemDoc>(r, &mut opener(open))?)
}

fn key_for(tree: &Tree, doc: &ItemDoc) -> Option<String> {
    let fs: Vec<String> = doc.folder_list().into_iter().filter(|f| tree.folders.contains_key(f)).collect();
    tree.key_of(&fs)
}

fn put_item(id: &str, doc: &ItemDoc, key: Option<&str>) -> Op {
    Op::Put { id: id.into(), kind: "i".into(), v: seal(key, doc), k: key.map(Into::into) }
}

/// `Session::edit_folders`.
fn edit_folders(d: &mut Dev, w: &mut World, f: impl FnOnce(&mut Folders, &mut Vec<Op>, &mut Vec<String>, &mut Clock, u64) -> bool) {
    let mut fs = folder_docs(&d.rep);
    let before = fs.clone();
    let mut ops = vec![];
    let mut added = vec![];
    if !f(&mut fs, &mut ops, &mut added, &mut d.clock, w.now) {
        return;
    }
    for (id, (doc, _)) in &fs {
        if before.get(id).map(|b| &b.0) != Some(doc) {
            ops.push(Op::Put { id: id.clone(), kind: "f".into(), v: seal(None, doc), k: None });
        }
    }
    let (t0, t1) = (Tree::build(&before), Tree::build(&fs));
    let ids: BTreeSet<&String> = before.keys().chain(fs.keys()).collect();
    if !ids.iter().all(|id| t0.key_of(&[(*id).clone()]) == t1.key_of(&[(*id).clone()])) {
        let mut open = d.open.clone();
        open.extend(added.iter().cloned());
        for r in d.rep.records().filter(|r| r.is_live() && r.kind == "i") {
            if !readable(r, &open) {
                continue;
            }
            let doc = item_doc(&d.rep, &r.id, &open).unwrap();
            let k = key_for(&t1, &doc);
            if r.vers.iter().any(|v| v.k != k) {
                if k.as_ref().is_some_and(|k| !open.contains(k)) {
                    return; // `item_op` fails: the whole edit is refused
                }
                ops.push(put_item(&r.id, &doc, k.as_deref()));
            }
        }
    }
    commit(d, w, ops);
    d.open.extend(added);
}

/// `Session::refresh`'s re-seal: what `view` says, once per version set.
/// Returns the re-sealed items with their target key and the sibling keys before.
fn reseal(d: &mut Dev, w: &mut World) -> Vec<(String, Option<String>, Vec<(Dot, Option<String>)>)> {
    let v = view(&d.rep, &d.open, opener(&d.open));
    let mut ops = vec![];
    let mut done = vec![];
    for (id, k) in &v.reseal {
        let r = d.rep.record(id).unwrap();
        let dots: Vec<Dot> = r.vers.iter().map(|x| x.dot.clone()).collect();
        if !d.tried.insert((id.clone(), dots)) {
            continue;
        }
        let Some(doc) = item_doc(&d.rep, id, &d.open) else { continue };
        if k.as_ref().is_some_and(|k| !d.open.contains(k)) {
            continue;
        }
        done.push((id.clone(), k.clone(), r.vers.iter().map(|x| (x.dot.clone(), x.k.clone())).collect()));
        ops.push(put_item(id, &doc, k.as_deref()));
    }
    commit(d, w, ops);
    done
}

fn sync(devs: &mut [Dev], i: usize, j: usize) {
    if i == j {
        return;
    }
    let delta = devs[j].rep.delta_for(devs[i].rep.vector());
    match delta.and_then(|dl| devs[i].rep.apply_delta(&dl)) {
        Ok(_) => {}
        Err(_) => {
            let l = devs[j].rep.listing().unwrap();
            let wants = devs[i].rep.full_wants(&l);
            let fetched = devs[j].rep.fetch(&wants).unwrap();
            devs[i].rep.apply_full(&l, &fetched).unwrap();
        }
    }
}

fn live_ids(rep: &Replica, kind: &str) -> Vec<String> {
    rep.records().filter(|r| r.is_live() && r.kind == kind).map(|r| r.id.clone()).collect()
}

// ---------------------------------------------------------------- user operations

fn user_op(d: &mut Dev, w: &mut World, rng: &mut Rng) {
    w.now += 1 + rng.below(3) as u64;
    let fs = folder_docs(&d.rep);
    let tree = Tree::build(&fs);
    let fids: Vec<String> = fs.keys().cloned().collect();
    let items = live_ids(&d.rep, "i");
    match rng.below(15) {
        0 | 1 => {
            // New folder (at the top or inside an existing one).
            let id = w.id("f");
            let parent = if rng.below(2) == 0 { rng.pick(&fids).cloned() } else { None };
            edit_folders(d, w, |fs, _, _, c, now| {
                fs.insert(id.clone(), (FolderDoc::new(&id, parent.as_deref(), c, now), 1));
                true
            });
        }
        2 | 14 => {
            // Move a folder (the web's single-device cycle check).
            let (Some(id), p) = (rng.pick(&fids).cloned(), if rng.below(3) == 0 { None } else { rng.pick(&fids).cloned() }) else { return };
            let mut cur = p.clone();
            while let Some(x) = cur {
                if x == id {
                    return;
                }
                cur = tree.folders.get(&x).and_then(|f| f.parent.clone());
            }
            let shown = tree.folders[&id].parent.clone();
            edit_folders(d, w, |fs, _, _, c, now| {
                let doc = &mut fs.get_mut(&id).unwrap().0;
                if p != shown || p != doc.parent {
                    doc.set_parent(p.as_deref(), c, now);
                }
                true
            });
        }
        3 => {
            // Delete a folder (its key must be open); sub-folders move up.
            let Some(id) = rng.pick(&fids).cloned() else { return };
            if tree.folders[&id].lock.as_ref().is_some_and(|k| !d.open.contains(k)) {
                return;
            }
            let up = tree.folders[&id].parent.clone();
            edit_folders(d, w, |fs, ops, _, c, now| {
                fs.remove(&id);
                for (cid, (doc, _)) in fs.iter_mut() {
                    if tree.folders.get(cid).and_then(|f| f.parent.as_deref()) == Some(id.as_str()) {
                        doc.set_parent(up.as_deref(), c, now);
                    }
                }
                ops.push(Op::Delete { id: id.clone() });
                true
            });
        }
        4 | 5 => {
            // Set or change a folder password: a new vault record first.
            let Some(id) = rng.pick(&fids).cloned() else { return };
            if tree.folders[&id].lock.as_ref().is_some_and(|k| !d.open.contains(k)) {
                return;
            }
            let kid = w.id("v");
            let vault = VaultDoc { folder: id.clone(), lock: FolderLock { salt: kid.clone(), iter: 1, check: "c".into() }, created: w.now as i64 };
            edit_folders(d, w, |fs, ops, added, c, now| {
                fs.get_mut(&id).unwrap().0.set_lock(Some(&kid), c, now);
                ops.push(Op::Put { id: kid.clone(), kind: VAULT.into(), v: seal(None, &vault), k: None });
                added.push(kid.clone());
                true
            });
        }
        6 => {
            // Remove a folder password.
            let Some(id) = rng.pick(&fids).cloned() else { return };
            match &tree.folders[&id].lock {
                Some(k) if d.open.contains(k) => {}
                _ => return,
            }
            edit_folders(d, w, |fs, _, _, c, now| {
                fs.get_mut(&id).unwrap().0.set_lock(None, c, now);
                true
            });
        }
        7 | 8 => {
            // New item in 0–2 folders, sealed with its key.
            let id = w.id("i");
            let mut doc = ItemDoc::new(&id, FileInfo::default(), &mut d.clock, w.now);
            for _ in 0..rng.below(3) {
                if let Some(f) = rng.pick(&fids) {
                    doc.add_folder(f, &mut d.clock, w.now);
                }
            }
            let k = key_for(&tree, &doc);
            if k.as_ref().is_some_and(|k| !d.open.contains(k)) {
                return;
            }
            commit(d, w, vec![put_item(&id, &doc, k.as_deref())]);
        }
        9 | 10 => {
            // Edit an item (`edit_items`): rename, add to / remove from / move to a folder.
            let Some(id) = rng.pick(&items).cloned() else { return };
            let Some(mut doc) = item_doc(&d.rep, &id, &d.open) else { return };
            let (c, now) = (&mut d.clock, w.now);
            match rng.below(4) {
                0 => doc.set_name(&format!("n{}", rng.below(5)), c, now),
                1 => {
                    if let Some(f) = rng.pick(&fids) {
                        doc.add_folder(f, c, now)
                    }
                }
                2 => {
                    if let Some(f) = rng.pick(&doc.folder_list()).cloned() {
                        doc.remove_folder(&f, c, now)
                    }
                }
                _ => {
                    for f in doc.folder_list() {
                        doc.remove_folder(&f, c, now);
                    }
                    if let Some(f) = rng.pick(&fids) {
                        doc.add_folder(f, c, now)
                    }
                }
            }
            let k = key_for(&tree, &doc);
            if k.as_ref().is_some_and(|k| !d.open.contains(k)) {
                return;
            }
            commit(d, w, vec![put_item(&id, &doc, k.as_deref())]);
        }
        11 => {
            let Some(id) = rng.pick(&items).cloned() else { return };
            commit(d, w, vec![Op::Delete { id }]);
        }
        12 => {
            // The user enters a folder password (any vault record held here).
            let vs = live_ids(&d.rep, VAULT);
            if let Some(k) = rng.pick(&vs) {
                d.open.insert(k.clone());
            }
        }
        _ => {
            // Close a folder again.
            let open: Vec<String> = d.open.iter().cloned().collect();
            if let Some(k) = rng.pick(&open) {
                d.open.remove(k);
            }
        }
    }
}

// ---------------------------------------------------------------- checks

fn check(d: &mut Dev, ctx: &str) {
    let rep = &d.rep;
    let open = &d.open;
    let v = view(rep, open, opener(open));
    // The incremental view is the same.
    // (`VAULT_SKIP_MERGER`: check `view` against the model alone, for mutations.)
    if std::env::var_os("VAULT_SKIP_MERGER").is_none() {
        d.merger.update(rep, None, open, opener(open));
        assert!(*d.merger.view() == v, "{ctx}: Merger differs from view");
    }
    // V4: the tree is the model's.
    let fs = folder_docs(rep);
    let (tree, lifted) = model_tree(&tree_input(&fs));
    assert_eq!(v.tree.folders.len(), fs.len(), "{ctx}: folders");
    for (id, f) in &v.tree.folders {
        assert_eq!(f.parent, tree[id], "{ctx}: parent of {id}");
    }
    assert_eq!(v.tree.lifted.iter().cloned().collect::<BTreeSet<_>>(), lifted, "{ctx}: lifted");
    if !lifted.is_empty() {
        seen(4);
    }
    let lock: BTreeMap<String, Option<String>> = fs.iter().map(|(id, (d, _))| (id.clone(), d.lock.clone())).collect();
    let raw: BTreeMap<String, Option<String>> = fs.iter().map(|(id, (d, _))| (id.clone(), d.parent.clone().filter(|p| fs.contains_key(p)))).collect();
    let current: BTreeSet<String> = lock.values().flatten().cloned().collect();
    let vaults: BTreeSet<String> = live_ids(rep, VAULT).into_iter().collect();
    if fs.iter().any(|(id, (d, _))| d.lock.is_some() && tree[id].as_ref().is_some_and(|p| model_nearest(&tree, &lock, p, fs.len() + 1).is_some())) {
        seen(5);
    }
    for r in rep.records().filter(|r| r.is_live()) {
        // V3: a version sealed with k comes with vault record k.
        for x in &r.vers {
            if let Some(k) = &x.k {
                assert!(rep.record(k).is_some_and(|vr| vr.is_live() && vr.kind == VAULT), "{ctx}: {} sealed with {k}, no vault record", r.id);
            }
        }
        if r.kind != "i" {
            continue;
        }
        let keys: Vec<Option<String>> = r.vers.iter().map(|x| x.k.clone()).collect();
        let mem_of = |r: &Record| -> Option<BTreeSet<String>> {
            let doc = merge_item(&decode::<ItemDoc>(r, &mut opener(open))?)?;
            Some(doc.folder_list().into_iter().filter(|f| fs.contains_key(f)).collect())
        };
        let want = model_classify(&keys, &vaults, &current, open, || model_keys(&raw, &lock, &mem_of(r).unwrap()));
        seen(match &want {
            Place::Hidden => 0,
            Place::NeedsKey(_) => 1,
            Place::Shown(None) => 2,
            Place::Shown(Some(_)) => 3,
            Place::Broken => unreachable!(),
        });
        let got = place_in(&v, &r.id);
        assert_eq!(got.as_ref(), Some(&want), "{ctx}: item {} placed differently from the model", r.id);
        // V1 directly, strong form: a shown item has every key it needs open,
        // and every lock above it (through the stored parents) is open.
        if let Some(iv) = v.items.get(&r.id) {
            assert!(keys.iter().flatten().all(|k| open.contains(k)), "{ctx}: {} shown with an unopened sibling", r.id);
            assert!(v.tree.key_of(&iv.folders).map_or(true, |k| open.contains(&k)), "{ctx}: {} shown, its folder key not open", r.id);
            let mem: BTreeSet<String> = iv.folders.iter().cloned().collect();
            let (_, locks) = model_keys(&raw, &lock, &mem);
            assert!(locks.iter().all(|k| open.contains(k)), "{ctx}: {} shown with a lock above it not open (C2/C3)", r.id);
            // A cycle never unlocks (C1): a re-seal to the library key happens
            // only when no folder has the sibling's password any more.
            if v.reseal.get(&r.id) == Some(&None) {
                assert!(keys.iter().flatten().all(|k| !current.contains(k)), "{ctx}: {} re-sealed away from a lock still in place", r.id);
            }
            if locks.len() > 1 {
                seen(5);
            }
        }
    }
    assert!(v.broken.is_empty(), "{ctx}: broken {:?}", v.broken);
}

/// Stale set `S` of an item at the start of the quiescent phase: live
/// versions sealed with another key than it needs. `None`: nobody can tell,
/// or no re-seal is due (away from a lock still in place, C1).
fn target_key(rep: &Replica, id: &str) -> Option<Option<String>> {
    let all: BTreeSet<String> = live_ids(rep, VAULT).into_iter().collect();
    let doc = item_doc(rep, id, &all)?;
    let tree = Tree::build(&folder_docs(rep));
    let key = key_for(&tree, &doc);
    let current = tree.current_keys();
    let r = rep.record(id)?;
    if key.is_none() && r.vers.iter().any(|x| x.k.as_ref().is_some_and(|k| current.contains(k))) {
        return None;
    }
    Some(key)
}

/// `Gone`: device has seen a write to the same record that had seen `d`.
fn gone(w: &World, rep: &Replica, rec: &str, d: &Dot) -> bool {
    w.log.iter().any(|(h, (r, ctx))| r == rec && ctx.covers(d) && rep.vector().covers(h))
}

fn mu(w: &World, devs: &[Dev], rec: &str, s: &BTreeSet<Dot>) -> usize {
    devs.iter().map(|d| s.iter().filter(|x| !gone(w, &d.rep, rec, x)).count()).sum()
}

fn run(seed: u64, steps: u64) -> (usize, usize) {
    const N: usize = 3;
    let mut rng = Rng(seed);
    let mut w = World { now: 1_000_000, ..Default::default() };
    let mut devs: Vec<Dev> = (0..N)
        .map(|i| Dev { rep: Replica::new("L", format!("d{i}")), clock: Clock::new(format!("d{i}")), open: BTreeSet::new(), tried: HashSet::new(), merger: Merger::new() })
        .collect();
    for step in 0..steps {
        let i = rng.below(N);
        match rng.below(10) {
            0..=2 => {
                let j = rng.below(N);
                sync(&mut devs, i, j);
            }
            3 => {
                reseal(&mut devs[i], &mut w);
            }
            _ => {
                user_op(&mut devs[i], &mut w, &mut rng);
                if rng.below(2) == 0 {
                    reseal(&mut devs[i], &mut w); // `after_local` → `refresh`
                }
            }
        }
        check(&mut devs[i], &format!("seed {seed} step {step} dev {i}"));
        if step % 8 == 0 {
            for (k, d) in devs.iter_mut().enumerate() {
                check(d, &format!("seed {seed} step {step} dev {k}"));
            }
        }
    }
    // ---- Quiescent phase (V2): same state everywhere, then re-seals only.
    for _ in 0..2 {
        for i in 0..N {
            for j in 0..N {
                sync(&mut devs, i, j);
            }
        }
    }
    let all: BTreeSet<String> = live_ids(&devs[0].rep, VAULT).into_iter().collect();
    devs[0].open = all.clone(); // one device knows every password
    let rep0 = devs[0].rep.clone();
    let mut stale: BTreeMap<String, (Option<String>, BTreeSet<Dot>)> = BTreeMap::new();
    for id in live_ids(&rep0, "i") {
        if let Some(k) = target_key(&rep0, &id) {
            let s: BTreeSet<Dot> = rep0.record(&id).unwrap().vers.iter().filter(|x| x.k != k).map(|x| x.dot.clone()).collect();
            stale.insert(id, (k, s));
        }
    }
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let mut rounds = 0;
    loop {
        rounds += 1;
        assert!(rounds < 60, "seed {seed}: re-seals do not quiesce");
        let mut fired = false;
        let mut order: Vec<usize> = (0..N).collect();
        for k in (1..N).rev() {
            order.swap(k, rng.below(k + 1));
        }
        for &i in &order {
            let before: BTreeMap<String, usize> = stale.iter().map(|(id, (_, s))| (id.clone(), mu(&w, &devs, id, s))).collect();
            let done = reseal(&mut devs[i], &mut w);
            for (id, k, sibs) in &done {
                fired = true;
                let (want, s) = &stale[id];
                assert_eq!(k, want, "seed {seed}: re-seal of {id} with another key than the model's");
                assert!(sibs.iter().any(|(dot, kk)| kk != want && s.contains(dot)), "seed {seed}: re-seal of {id} not triggered by a stale sibling");
                *count.entry(id.clone()).or_default() += 1;
                let after = mu(&w, &devs, id, s);
                assert!(after + 1 <= before[id], "seed {seed}: re-seal of {id} did not lower the measure ({} → {after})", before[id]);
            }
            // Partial syncs in between.
            let j = rng.below(N);
            let before: BTreeMap<String, usize> = stale.iter().map(|(id, (_, s))| (id.clone(), mu(&w, &devs, id, s))).collect();
            sync(&mut devs, i, j);
            for (id, (_, s)) in &stale {
                assert!(mu(&w, &devs, id, s) <= before[id], "seed {seed}: a sync raised the measure of {id}");
            }
        }
        for i in 0..N {
            for j in 0..N {
                sync(&mut devs, i, j);
            }
        }
        let same = devs.iter().all(|d| d.rep.digest() == devs[0].rep.digest());
        if !fired && same {
            // Nothing fires anywhere any more?
            let quiet = devs.iter().all(|d| view(&d.rep, &d.open, opener(&d.open)).reseal.is_empty());
            if quiet {
                break;
            }
        }
    }
    let mut total = 0;
    for (id, (k, s)) in &stale {
        let c = count.get(id).copied().unwrap_or(0);
        assert!(c <= N * s.len(), "seed {seed}: {id} re-sealed {c} times, bound {}", N * s.len());
        total += c;
        // Every surviving version is sealed with the item's key.
        if let Some(r) = devs[0].rep.record(id).filter(|r| r.is_live()) {
            assert!(r.vers.iter().all(|x| x.k == *k), "seed {seed}: {id} not converged to its key");
        }
    }
    // All devices show the same with the same keys.
    let v0 = view(&devs[0].rep, &all, opener(&all));
    for d in &devs {
        assert!(view(&d.rep, &all, opener(&all)) == v0, "seed {seed}: devices differ");
    }
    for (k, d) in devs.iter_mut().enumerate() {
        check(d, &format!("seed {seed} end dev {k}"));
    }
    (total, stale.values().map(|(_, s)| s.len()).sum())
}

#[test]
fn locked_folders_match_the_model() {
    let seeds = env("VAULT_SEEDS", 150);
    let steps = env("VAULT_STEPS", 250);
    let (mut reseals, mut stale) = (0, 0);
    for seed in 0..seeds {
        let (r, s) = run(seed, steps);
        reseals += r;
        stale += s;
    }
    let s: Vec<usize> = SEEN.iter().map(|x| x.load(Relaxed)).collect();
    eprintln!("placements checked: hidden {}, needs key {}, shown {}, shown + re-seal {}; states with a lifted folder {}, with nested locks {}", s[0], s[1], s[2], s[3], s[4], s[5]);
    eprintln!("quiescent phase: {reseals} re-seals for {stale} stale siblings");
}

// ---------------------------------------------------------------- the tree alone

fn check_tree(parents: &[(String, Option<String>, String)]) {
    let merged: Folders = parents
        .iter()
        .map(|(id, par, s)| {
            let mut d = FolderDoc { name: id.clone(), parent: par.clone(), ..Default::default() };
            if !s.is_empty() {
                d.h.insert("parent".into(), s.clone());
            }
            (id.clone(), (d, 1))
        })
        .collect();
    let t = Tree::build(&merged);
    let (tree, lifted) = model_tree(&tree_input(&merged));
    assert_eq!(t.folders.len(), parents.len(), "{parents:?}: a folder went missing");
    for (id, v) in &t.folders {
        assert_eq!(v.parent, tree[id], "{parents:?}: parent of {id}");
    }
    assert_eq!(t.lifted.iter().cloned().collect::<BTreeSet<_>>(), lifted, "{parents:?}: lifted");
    // `reaches_top`: at most |folders| steps.
    for id in t.folders.keys() {
        let mut cur = Some(id.clone());
        for _ in 0..parents.len() {
            cur = cur.and_then(|c| t.folders[&c].parent.clone());
        }
        assert!(cur.is_none(), "{parents:?}: cycle through {id}");
    }
}

#[test]
fn tree_matches_the_model() {
    for n in 1..=5usize {
        let ids: Vec<String> = (0..n).map(|i| ((b'a' + i as u8) as char).to_string()).collect();
        let choices = n + 2;
        for code in 0..choices.pow(n as u32) {
            for stamps in 0..3 {
                let mut c = code;
                let parents: Vec<(String, Option<String>, String)> = ids
                    .iter()
                    .enumerate()
                    .map(|(i, id)| {
                        let pick = c % choices;
                        c /= choices;
                        let par = match pick {
                            0 => None,
                            1 => Some("gone".to_string()),
                            k => Some(ids[k - 2].clone()),
                        };
                        let s = match stamps {
                            0 => "1".to_string(),
                            1 => format!("{i}"),
                            _ => format!("{}", n - i),
                        };
                        (id.clone(), par, s)
                    })
                    .collect();
                check_tree(&parents);
            }
        }
    }
    let mut rng = Rng(11);
    for _ in 0..20_000 {
        let n = 6 + rng.below(35);
        let parents: Vec<(String, Option<String>, String)> = (0..n)
            .map(|i| {
                let par = match rng.below(n + 2) {
                    0 => None,
                    1 => Some("gone".to_string()),
                    k => Some(format!("f{:02}", k - 2)),
                };
                (format!("f{i:02}"), par, format!("{:03}", rng.below(2 * n)))
            })
            .collect();
        check_tree(&parents);
    }
}
