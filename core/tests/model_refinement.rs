//! The real `Replica` against the Lean model (verify/SyncModel/Store.lean).
//!
//! The model proves that every state reachable by `commit`, `prune`,
//! `apply_delta` (when neither `Gap` nor `NeedFull` stops it) and
//! `apply_full` satisfies `Inv`. This test drives real replicas through
//! random runs of those operations, records the history the model calls
//! `ev` (each dot's record, put or delete, and its writer's vector), and
//! checks every part of `Inv` on every replica after every step:
//!
//! - `closed`: every covered dot is in the history, and its writer's vector
//!   is covered (causal closure);
//! - `vers_eq`: the held versions are exactly `live V` (covered puts that
//!   no covered write of the same record replaced);
//! - `tombs_ok`: tombs are covered deletes of their record;
//! - `hle`: the horizon is below the vector;
//! - `complete`: every covered dot is held, or replaced by something held,
//!   or under the horizon (itself or its replacement).
//!
//! If the code drifted from the model, a step would break one of these.
//! Deltas are made for stale beliefs and sometimes for another replica's
//! vector, so `Gap` and `NeedFull` are exercised; tomb caps are tiny so
//! pruning and full reconciles happen often.
//!
//! `MODEL_SEEDS` (default 200) and `MODEL_STEPS` (default 300) tune the run.

use gleanash_core::{Dot, Error, Replica, VClock};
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
    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

/// The model's `Event`.
struct Ev {
    rid: String,
    put: bool,
    ctx: VClock,
}

type History = BTreeMap<Dot, Ev>;

/// The model's `Sup d k`: `k` replaced `d`.
fn sup(hist: &History, d: &Dot, k: &Dot) -> bool {
    hist[k].rid == hist[d].rid && hist[k].ctx.covers(d)
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// Every part of the model's `Inv` on one replica.
fn check(r: &Replica, hist: &History, at: &str) {
    let v = r.vector();
    let h = r.horizon();
    // closed: the vector covers only written dots, and their writers' pasts.
    for (dev, &n) in v.iter() {
        for i in 1..=n {
            let d = Dot::new(dev.clone(), i);
            let ev = hist.get(&d).unwrap_or_else(|| panic!("{at}: covers unwritten {d}"));
            assert!(v.dominates(&ev.ctx), "{at}: not causally closed at {d}");
        }
    }
    // Covered dots by record: `Sup` only relates dots of one record.
    let mut by_rid: BTreeMap<&str, Vec<&Dot>> = BTreeMap::new();
    for d in hist.keys().filter(|d| v.covers(d)) {
        by_rid.entry(hist[d].rid.as_str()).or_default().push(d);
    }
    let mut vers = BTreeSet::new();
    let mut held = BTreeSet::new();
    for rec in r.records() {
        for x in &rec.vers {
            assert_eq!(hist[&x.dot].rid, rec.id, "{at}: version {} under the wrong record", x.dot);
            vers.insert(x.dot.clone());
            held.insert(x.dot.clone());
        }
        // tombs_ok
        for t in &rec.tombs {
            let ev = &hist[t];
            assert!(v.covers(t) && !ev.put && ev.rid == rec.id, "{at}: bad tomb {t}");
            held.insert(t.clone());
        }
    }
    // vers_eq
    let mut live = BTreeSet::new();
    for dots in by_rid.values() {
        for d in dots {
            if hist[*d].put && !dots.iter().any(|k| sup(hist, d, k)) {
                live.insert((*d).clone());
            }
        }
    }
    assert_eq!(vers, live, "{at}: held versions differ from live V");
    // hle
    assert!(v.dominates(h), "{at}: horizon above the vector");
    // complete
    let traced = |k: &Dot| held.contains(k) || h.covers(k);
    for dots in by_rid.values() {
        for d in dots {
            assert!(traced(d) || dots.iter().any(|k| sup(hist, d, k) && traced(k)), "{at}: no trace of {d}");
        }
    }
}

#[derive(Default)]
struct Stats {
    commits: u64,
    deltas: u64,
    gaps: u64,
    need_full: u64,
    fulls: u64,
    pruned: u64,
}

fn same(a: &Replica, b: &Replica, at: &str) {
    assert_eq!(a.vector(), b.vector(), "{at}: vector");
    assert_eq!(a.horizon(), b.horizon(), "{at}: horizon");
    assert_eq!(a.digest(), b.digest(), "{at}: digest");
    assert!(a.records().eq(b.records()), "{at}: records");
}

/// `b.apply_full(a's listing)`, the way the engine does it.
fn full(a: &Replica, b: &mut Replica) {
    let l = a.listing().expect("listing");
    let wants = b.full_wants(&l);
    let fetched = a.fetch(&wants).expect("fetch");
    b.apply_full(&l, &fetched).expect("apply_full");
}

fn run(seed: u64, steps: u64, st: &mut Stats) {
    const N: usize = 3;
    const RECORDS: usize = 4;
    let mut rng = Rng(seed);
    let mut reps: Vec<Replica> = (0..N).map(|i| Replica::new("lib", format!("d{i}"))).collect();
    for r in &mut reps {
        r.set_tomb_cap(1 + rng.below(3));
    }
    // beliefs[i][j]: what replica i last learned of j's vector.
    let mut beliefs = vec![vec![VClock::new(); N]; N];
    let mut hist = History::new();
    let horizons = |reps: &[Replica]| -> u64 { reps.iter().flat_map(|r| r.horizon().iter().map(|(_, &n)| n)).sum() };
    for step in 0..steps {
        let i = rng.below(N);
        let j = (i + 1 + rng.below(N - 1)) % N;
        let roll = rng.below(100);
        let h0 = horizons(&reps);
        if roll < 45 {
            let rid = format!("r{}", rng.below(RECORDS));
            let put = rng.chance(70);
            let ctx = reps[i].vector().clone();
            let dot = if put {
                Some(reps[i].put(&rid, "i", &format!("{seed}/{step}"), None).expect("put"))
            } else {
                reps[i].delete(&rid).expect("delete")
            };
            if let Some(dot) = dot {
                assert_eq!(dot.n, ctx.get(&dot.dev) + 1, "next dot of the writer");
                assert!(hist.insert(dot, Ev { rid, put, ctx }).is_none(), "dot issued twice");
                st.commits += 1;
            }
        } else if roll < 85 {
            // A delta from i to j for i's belief of j (stale, fresh, or wrong).
            let f = match rng.below(10) {
                0 => reps[rng.below(N)].vector().clone(),
                1..=4 => reps[j].vector().clone(),
                _ => beliefs[i][j].clone(),
            };
            match reps[i].delta_for(&f) {
                Ok(d) => {
                    // The engine applies deltas with `apply_delta_owned` (its own
                    // copy of the join): it must end exactly where `apply_delta` does.
                    let mut twin = reps[j].clone();
                    let owned = twin.apply_delta_owned(d.clone());
                    let res = reps[j].apply_delta(&d);
                    assert_eq!(res, owned, "seed {seed} step {step}: apply_delta_owned result");
                    same(&reps[j], &twin, &format!("seed {seed} step {step}: apply_delta_owned"));
                    match res {
                        Ok(_) => st.deltas += 1,
                        Err(Error::Gap) => st.gaps += 1,
                        Err(e) => panic!("seed {seed} step {step}: apply_delta: {e}"),
                    }
                }
                Err(Error::NeedFull) => {
                    st.need_full += 1;
                    let (a, b) = pair(&mut reps, i, j);
                    full(a, b);
                }
                Err(e) => panic!("seed {seed} step {step}: delta_for: {e}"),
            }
            beliefs[i][j] = reps[j].vector().clone();
        } else {
            let (a, b) = pair(&mut reps, i, j);
            full(a, b);
            st.fulls += 1;
            beliefs[i][j] = reps[j].vector().clone();
        }
        if horizons(&reps) > h0 {
            st.pruned += 1;
        }
        for (k, r) in reps.iter().enumerate() {
            check(r, &hist, &format!("seed {seed} step {step} replica {k}"));
        }
        // converge: equal vectors ⇒ equal digests.
        for a in 0..N {
            for b in a + 1..N {
                if reps[a].vector() == reps[b].vector() {
                    assert_eq!(reps[a].digest(), reps[b].digest(), "seed {seed} step {step}: equal vectors, different digests");
                }
            }
        }
    }
    // Everyone meets everyone: all vectors and digests become equal.
    for _ in 0..2 {
        for a in 0..N {
            for b in 0..N {
                if a != b {
                    let (x, y) = pair(&mut reps, a, b);
                    full(x, y);
                    check(y, &hist, &format!("seed {seed} final"));
                }
            }
        }
    }
    for r in &reps[1..] {
        assert_eq!(r.vector(), reps[0].vector(), "seed {seed}: not converged");
        assert_eq!(r.digest(), reps[0].digest(), "seed {seed}: not converged");
    }
}

/// `(&reps[a], &mut reps[b])`.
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

#[test]
fn replica_refines_the_lean_model() {
    let seeds = env("MODEL_SEEDS", 100);
    let steps = env("MODEL_STEPS", 300);
    let mut st = Stats::default();
    for seed in 0..seeds {
        run(seed, steps, &mut st);
    }
    eprintln!(
        "{seeds} seeds × {steps} steps: {} commits, {} deltas applied, {} Gap, {} NeedFull, {} full reconciles, {} steps that pruned",
        st.commits, st.deltas, st.gaps, st.need_full, st.fulls, st.pruned
    );
    // The run must reach every path the model covers.
    assert!(st.commits > 0 && st.deltas > 0 && st.gaps > 0 && st.need_full > 0 && st.fulls > 0 && st.pruned > 0);
}
