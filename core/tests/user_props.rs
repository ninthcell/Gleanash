//! The owner's propositions on the real code (verify/SyncModel/UserProps.lean,
//! verify/notes/user-props.md).
//!
//! `e1_e4a_on_replicas`: real `Replica`s through random commits, deltas
//! (fresh, stale and wrong peer vectors), full reconciles and tomb pruning,
//! as in `model_refinement.rs`. After every step, on every replica:
//! - E1 (`never_deleted`): for every record no covered write deleted, every
//!   covered write of it is held or was replaced by a held version.
//! - E1 converse (`gone_only_by_delete`): a record with a covered write and
//!   no held version has a covered delete that is, or replaced, each of its
//!   covered writes.
//! - E1 along the run (`held_stays`): a record the replica held before the
//!   step and does not hold after it has a covered delete.
//! - E4: no record id twice, no version held twice.
//! - E4(a) (`held_was_committed`): every held version is a dot a local
//!   `put` issued, under the record id and with the payload that put wrote.
//! - E4(a) (`sync_vers_sub`, `sync_rids_sub`): an exchange adds no version
//!   and no record id neither side held before.
//!
//! `e5a_on_merge_item`: random histories of one item on three devices with
//! skewed and restarting clocks (as in `merge_model.rs`); for random sibling
//! sets and a random extra version `y` of the history: for every field
//! whose stamp in `y` is not later than the shown one, adding `y` changes
//! neither its value nor its stamp (`older_never_changes`); the same for tag
//! and folder membership (`older_never_changes_elem`).
//!
//! `USER_SEEDS` (default 100), `USER_STEPS` (default 300) tune both.

use gleanash_core::merge::{merge_item, ItemDoc};
use gleanash_core::{Clock, Dot, Error, Replica, VClock};
use std::collections::{BTreeMap, BTreeSet};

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
    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// What a dot wrote (the model's `Event`), plus the payload of a put.
struct Ev {
    rid: String,
    put: bool,
    ctx: VClock,
    payload: String,
}

type History = BTreeMap<Dot, Ev>;

/// `Below d k`: `k` is `d` or replaced it.
fn below(hist: &History, d: &Dot, k: &Dot) -> bool {
    d == k || (hist[k].rid == hist[d].rid && hist[k].ctx.covers(d))
}

/// Record ids holding a version.
fn held_ids(r: &Replica) -> BTreeSet<String> {
    r.records().filter(|x| x.is_live()).map(|x| x.id.clone()).collect()
}

fn held_dots(r: &Replica) -> BTreeSet<Dot> {
    r.records().flat_map(|x| x.vers.iter().map(|v| v.dot.clone())).collect()
}

#[derive(Default)]
struct Stats {
    e1_records: u64,
    e1_gone: u64,
    e1_dropped_by_step: u64,
    deltas: u64,
    fulls: u64,
    pruned: u64,
}

fn check(r: &Replica, hist: &History, at: &str, st: &mut Stats) {
    let v = r.vector();
    let mut covered: BTreeMap<&str, Vec<&Dot>> = BTreeMap::new();
    for d in hist.keys().filter(|d| v.covers(d)) {
        covered.entry(hist[d].rid.as_str()).or_default().push(d);
    }
    let mut held: BTreeMap<&str, Vec<&Dot>> = BTreeMap::new();
    // E4: one record id is one record, a version is held once.
    let ids: Vec<&str> = r.records().map(|x| x.id.as_str()).collect();
    assert_eq!(ids.len(), ids.iter().collect::<BTreeSet<_>>().len(), "{at}: a record id listed twice");
    let n_vers: usize = r.records().map(|x| x.vers.len()).sum();
    assert_eq!(n_vers, held_dots(r).len(), "{at}: a version held twice");
    for rec in r.records() {
        for x in &rec.vers {
            // E4(a): issued by a local put, same record, same payload.
            let ev = hist.get(&x.dot).unwrap_or_else(|| panic!("{at}: version {} no device committed", x.dot));
            assert!(ev.put, "{at}: version {} was a delete", x.dot);
            assert_eq!(ev.rid, rec.id, "{at}: version {} under another record id", x.dot);
            assert_eq!(ev.payload, x.v, "{at}: version {} carries another payload", x.dot);
            held.entry(rec.id.as_str()).or_default().push(&x.dot);
        }
    }
    for (rid, dots) in &covered {
        let deletes: Vec<&&Dot> = dots.iter().filter(|d| !hist[**d].put).collect();
        let mine = held.get(rid).cloned().unwrap_or_default();
        if deletes.is_empty() {
            // E1: every covered write is held or replaced by a held version.
            st.e1_records += 1;
            for d in dots {
                assert!(mine.iter().any(|x| below(hist, d, x)), "{at}: record {rid} never deleted, but {d} has no held successor");
            }
        }
        if mine.is_empty() {
            // E1 converse: gone only behind a covered delete that saw each write.
            st.e1_gone += 1;
            for d in dots {
                assert!(deletes.iter().any(|t| below(hist, d, t)), "{at}: record {rid} gone, no covered delete replaced {d}");
            }
        }
    }
}

/// `b.apply_full(a's listing)`, the way the engine does it.
fn full(a: &Replica, b: &mut Replica) {
    let l = a.listing().expect("listing");
    let wants = b.full_wants(&l);
    let fetched = a.fetch(&wants).expect("fetch");
    b.apply_full(&l, &fetched).expect("apply_full");
}

fn pair(reps: &mut [Replica], a: usize, b: usize) -> (&Replica, &mut Replica) {
    assert_ne!(a, b);
    if a < b {
        let (l, r) = reps.split_at_mut(b);
        (&l[a], &mut r[0])
    } else {
        let (l, r) = reps.split_at_mut(a);
        (&r[0], &mut l[b])
    }
}

fn covers_delete_of(r: &Replica, hist: &History, rid: &str) -> bool {
    hist.iter().any(|(d, e)| !e.put && e.rid == rid && r.vector().covers(d))
}

fn run(seed: u64, steps: u64, st: &mut Stats) {
    const N: usize = 3;
    const RECORDS: usize = 6;
    let mut rng = Rng(seed);
    let mut reps: Vec<Replica> = (0..N).map(|i| Replica::new("lib", format!("d{i}"))).collect();
    for r in &mut reps {
        r.set_tomb_cap(1 + rng.below(3));
    }
    let mut beliefs = vec![vec![VClock::new(); N]; N];
    let mut hist = History::new();
    for step in 0..steps {
        let i = rng.below(N);
        let j = (i + 1 + rng.below(N - 1)) % N;
        let roll = rng.below(100);
        let before: Vec<BTreeSet<String>> = reps.iter().map(held_ids).collect();
        let before_dots: Vec<BTreeSet<Dot>> = reps.iter().map(held_dots).collect();
        let hz: u64 = reps.iter().flat_map(|r| r.horizon().iter().map(|(_, &n)| n)).sum();
        // The replica that received (j) and the one it heard from (i), if a sync.
        let mut exchange = false;
        if roll < 45 {
            let rid = format!("r{}", rng.below(RECORDS));
            let put = rng.chance(85);
            let ctx = reps[i].vector().clone();
            let payload = format!("{seed}/{step}");
            let dot = if put { Some(reps[i].put(&rid, "i", &payload, None).expect("put")) } else { reps[i].delete(&rid).expect("delete") };
            if let Some(dot) = dot {
                assert!(hist.insert(dot, Ev { rid, put, ctx, payload }).is_none(), "dot issued twice");
            }
        } else if roll < 85 {
            exchange = true;
            let f = match rng.below(10) {
                0 => reps[rng.below(N)].vector().clone(),
                1..=4 => reps[j].vector().clone(),
                _ => beliefs[i][j].clone(),
            };
            match reps[i].delta_for(&f) {
                Ok(d) => match reps[j].apply_delta(&d) {
                    Ok(_) => st.deltas += 1,
                    Err(Error::Gap) => {}
                    Err(e) => panic!("seed {seed} step {step}: apply_delta: {e}"),
                },
                Err(Error::NeedFull) => {
                    let (a, b) = pair(&mut reps, i, j);
                    full(a, b);
                    st.fulls += 1;
                }
                Err(e) => panic!("seed {seed} step {step}: delta_for: {e}"),
            }
            beliefs[i][j] = reps[j].vector().clone();
        } else {
            exchange = true;
            let (a, b) = pair(&mut reps, i, j);
            full(a, b);
            st.fulls += 1;
            beliefs[i][j] = reps[j].vector().clone();
        }
        let hz2: u64 = reps.iter().flat_map(|r| r.horizon().iter().map(|(_, &n)| n)).sum();
        if hz2 > hz {
            st.pruned += 1;
        }
        for (k, r) in reps.iter().enumerate() {
            let at = format!("seed {seed} step {step} replica {k}");
            check(r, &hist, &at, st);
            // E1 along the run.
            let now = held_ids(r);
            for rid in before[k].difference(&now) {
                st.e1_dropped_by_step += 1;
                assert!(covers_delete_of(r, &hist, rid), "{at}: record {rid} dropped by a step with no covered delete");
            }
        }
        if exchange {
            // E4(a): an exchange adds nothing neither side had.
            let at = format!("seed {seed} step {step}: exchange {i} -> {j}");
            for x in held_dots(&reps[j]) {
                assert!(before_dots[i].contains(&x) || before_dots[j].contains(&x), "{at}: new version {x}");
            }
            for rid in held_ids(&reps[j]) {
                assert!(before[i].contains(&rid) || before[j].contains(&rid), "{at}: new record {rid}");
            }
        }
    }
}

#[test]
fn e1_e4a_on_replicas() {
    let seeds = env("USER_SEEDS", 100);
    let steps = env("USER_STEPS", 300);
    let mut st = Stats::default();
    for seed in 0..seeds {
        run(seed, steps, &mut st);
    }
    eprintln!(
        "{seeds} seeds × {steps} steps: E1 checked on {} (replica, record) pairs with no covered delete, converse on {} gone records, {} records dropped by a step; {} deltas, {} full reconciles, {} pruning steps",
        st.e1_records, st.e1_gone, st.e1_dropped_by_step, st.deltas, st.fulls, st.pruned
    );
    assert!(st.e1_records > 0 && st.e1_gone > 0 && st.e1_dropped_by_step > 0 && st.deltas > 0 && st.fulls > 0 && st.pruned > 0);
}

// ---------------------------------------------------------------- E5(a)

const FIELDS: [&str; 6] = ["name", "star", "annotation", "url", "deleted", "file"];

fn field(d: &ItemDoc, k: &str) -> String {
    match k {
        "name" => d.name.clone(),
        "star" => d.star.to_string(),
        "annotation" => d.annotation.clone(),
        "url" => d.url.clone(),
        "deleted" => d.deleted.to_string(),
        "file" => format!("{:?}", d.file),
        _ => unreachable!(),
    }
}

fn stamp<'a>(d: &'a ItemDoc, k: &str) -> &'a str {
    d.h.get(k).map(String::as_str).unwrap_or("")
}

struct Version {
    doc: ItemDoc,
    dot: Dot,
    ancestors: BTreeSet<usize>,
}

/// A random history of one item on three devices (as `merge_model.rs`).
fn history(rng: &mut Rng, steps: u64) -> Vec<Version> {
    const DEVS: usize = 3;
    let skew: [i64; DEVS] = [0, -3_600_000, rng.below(600_000) as i64];
    let mut clocks: Vec<Clock> = (0..DEVS).map(|i| Clock::new(format!("d{i}"))).collect();
    let mut counters = [1u64, 0, 0];
    let mut now: i64 = 1_800_000_000_000;
    let mut hist = vec![Version { doc: ItemDoc::new("a.jpg", Default::default(), &mut clocks[0], now as u64), dot: Dot::new("d0", 1), ancestors: BTreeSet::new() }];
    let mut sibs: Vec<BTreeSet<usize>> = vec![BTreeSet::from([0]); DEVS];
    for _ in 0..steps {
        now += rng.below(4) as i64;
        let i = rng.below(DEVS);
        if rng.below(10) < 3 {
            let j = (i + 1 + rng.below(DEVS - 1)) % DEVS;
            let all: BTreeSet<usize> = sibs[i].union(&sibs[j]).copied().collect();
            let replaced: BTreeSet<usize> = all.iter().flat_map(|&v| hist[v].ancestors.iter().copied()).collect();
            sibs[i] = all.difference(&replaced).copied().collect();
            continue;
        }
        if rng.below(20) == 0 {
            clocks[i] = Clock::new(format!("d{i}"));
        }
        let pairs: Vec<(Dot, ItemDoc)> = sibs[i].iter().map(|&v| (hist[v].dot.clone(), hist[v].doc.clone())).collect();
        let base = merge_item(&pairs).unwrap();
        let mut d = base.clone();
        let t = (now + skew[i]).max(0) as u64;
        let c = &mut clocks[i];
        let tag = ["cat", "dog", "sky"][rng.below(3)];
        match rng.below(10) {
            0 => d.set_name(["a", "b", "c"][rng.below(3)], c, t),
            1 => d.set_star(rng.below(6) as u8, c, t),
            2 => d.set_annotation(&format!("note {}", rng.below(4)), c, t),
            3 => d.set_url(["", "https://x"][rng.below(2)], c, t),
            4 => d.set_trashed(rng.below(2) == 0, c, t),
            5 | 6 => d.add_tag(tag, c, t),
            7 | 8 => d.remove_tag(tag, c, t),
            _ => {
                if rng.below(2) == 0 {
                    d.add_folder("f1", c, t)
                } else {
                    d.remove_folder("f1", c, t)
                }
            }
        }
        if d == base {
            continue;
        }
        counters[i] += 1;
        let ancestors: BTreeSet<usize> = sibs[i].iter().flat_map(|&v| hist[v].ancestors.iter().copied().chain([v])).collect();
        hist.push(Version { doc: d, dot: Dot::new(format!("d{i}"), counters[i]), ancestors });
        sibs[i] = BTreeSet::from([hist.len() - 1]);
    }
    hist
}

#[test]
fn e5a_on_merge_item() {
    let seeds = env("USER_SEEDS", 100) * 3;
    let steps = env("USER_STEPS", 300) / 5;
    let (mut fields, mut strictly_older, mut elems) = (0u64, 0u64, 0u64);
    for seed in 0..seeds {
        let mut rng = Rng(seed);
        let hist = history(&mut rng, steps);
        for _ in 0..60 {
            let set: Vec<usize> = (0..hist.len()).filter(|_| rng.below(3) == 0).collect();
            if set.is_empty() {
                continue;
            }
            let y = rng.below(hist.len());
            if set.contains(&y) {
                continue;
            }
            let pairs: Vec<(Dot, ItemDoc)> = set.iter().map(|&v| (hist[v].dot.clone(), hist[v].doc.clone())).collect();
            let shown = merge_item(&pairs).unwrap();
            let mut more = pairs.clone();
            more.push((hist[y].dot.clone(), hist[y].doc.clone()));
            let after = merge_item(&more).unwrap();
            let yd = &hist[y].doc;
            for k in FIELDS {
                if stamp(yd, k) <= stamp(&shown, k) {
                    fields += 1;
                    if stamp(yd, k) < stamp(&shown, k) {
                        strictly_older += 1;
                    }
                    assert_eq!(field(&after, k), field(&shown, k), "seed {seed}: older sibling changed {k}");
                    assert_eq!(stamp(&after, k), stamp(&shown, k), "seed {seed}: older sibling changed the stamp of {k}");
                }
            }
            for (mine, theirs, after_s) in [(&shown.tags, &yd.tags, &after.tags), (&shown.folders, &yd.folders, &after.folders)] {
                for (e, a) in theirs {
                    let m = mine.get(e).cloned().unwrap_or_default();
                    if a.0 <= m.0 && a.1 <= m.1 {
                        elems += 1;
                        assert_eq!(after_s.get(e).cloned().unwrap_or_default(), m, "seed {seed}: older sibling changed element {e}");
                    }
                }
            }
        }
    }
    eprintln!("E5(a): {fields} field checks ({strictly_older} strictly older), {elems} element checks");
    assert!(strictly_older > 0 && elems > 0);
}
