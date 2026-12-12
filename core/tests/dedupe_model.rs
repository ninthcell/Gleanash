//! Refinement test for `verify/SyncModel/Dedupe.lean` (G1–G8) on the real
//! `dedupe::{merge_entry, in_trash, covers, plan_edit}` and `merge::view`.
//!
//! Random groups of records with one content hash are made by several
//! devices editing with real HLC clocks (stamps unique, as `Hist` assumes),
//! and at every step the model's definitions are recomputed independently
//! and compared with the code:
//! - `entryDoc` (G1, G4): each of `name`, `star`, `annotation`, `url` shows the
//!   value of the member holding the field's largest stamp; tags and folders
//!   join add and remove stamps; the result does not depend on member order
//!   and `merge_entry([m, m]) = m` on the merged fields;
//!   `entry_lost_only_to_later`: a member value not shown has a strictly later
//!   stamp elsewhere.
//! - `InTrash` (G5) as the Lean definition (every member trashed, or out only
//!   before a covering trash), and `trash_iff_all` when nothing covers.
//! - `plan_edit` (G6): one stamp, above every member stamp, the same value
//!   written to every member; each member keeps its file and trash state; the
//!   merged result shows the edit (`plan_edit_shown`); a member carrying it
//!   makes the entry show it on a device that holds only that member.
//! - `merge::view` on a real replica (G2 = E2′/E4(b)′, G3, G1's representative):
//!   no two entries with one (scope, hash), every shown record in exactly one
//!   entry, the representative is the least member id.
//!
//! `DEDUPE_MODEL_SEEDS`, `DEDUPE_MODEL_STEPS`.

use gleanash_core::dedupe::{covers, in_trash, merge_entry, plan_edit};
use gleanash_core::merge::{self, FileInfo, ItemDoc};
use gleanash_core::{Clock, Replica};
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
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
}

fn env(name: &str, d: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

fn st<'a>(d: &'a ItemDoc, k: &str) -> &'a str {
    d.h.get(k).map(String::as_str).unwrap_or("")
}

const FIELDS: [&str; 4] = ["name", "star", "annotation", "url"];

fn field(d: &ItemDoc, k: &str) -> String {
    match k {
        "name" => d.name.clone(),
        "star" => d.star.to_string(),
        "annotation" => d.annotation.clone(),
        _ => d.url.clone(),
    }
}

/// Lean `entryDoc` on one field: the value of a member with the largest stamp.
fn lean_field(ms: &[(&str, &ItemDoc)], k: &str) -> (String, String) {
    let top = ms.iter().map(|(_, d)| st(d, k)).max().unwrap_or("").to_string();
    let v = ms.iter().find(|(_, d)| st(d, k) == top).map(|(_, d)| field(d, k)).unwrap();
    (v, top)
}

/// The code's `out_stamp` (Lean leaves `out` abstract).
fn out_stamp(d: &ItemDoc) -> String {
    match d.h.get("deleted") {
        Some(s) => s.clone(),
        None => d.h.values().min().cloned().unwrap_or_default(),
    }
}

/// Lean `InTrash`.
fn lean_in_trash(ms: &[&ItemDoc]) -> bool {
    let lean_covers = |c: &ItemDoc| c.deleted > 0 && !c.file.ch.is_empty() && st(c, "file") < st(c, "deleted");
    !ms.is_empty() && ms.iter().all(|d| d.deleted > 0 || ms.iter().any(|c| lean_covers(c) && out_stamp(d).as_str() < st(c, "deleted")))
}

fn edit(d: &mut ItemDoc, c: &mut Clock, now: u64, rng: &mut Rng) {
    match rng.below(9) {
        0 => d.set_name(&format!("n{}", rng.below(5)), c, now),
        1 => d.set_star(rng.below(6) as u8, c, now),
        2 => d.set_annotation(&format!("a{}", rng.below(5)), c, now),
        3 => d.set_url(&format!("u{}", rng.below(5)), c, now),
        4 => d.add_tag(&format!("t{}", rng.below(3)), c, now),
        5 => d.remove_tag(&format!("t{}", rng.below(3)), c, now),
        6 => d.add_folder(&format!("f{}", rng.below(3)), c, now),
        7 => d.set_trashed(rng.chance(0.5), c, now),
        _ => d.set_ch("H", c, now),
    }
}

fn check_entry(ms: &[(&str, &ItemDoc)], seed: u64, step: u64) {
    let m = merge_entry(ms).unwrap();
    // G1: order.
    let mut rev: Vec<(&str, &ItemDoc)> = ms.to_vec();
    rev.reverse();
    assert_eq!(merge_entry(&rev).unwrap(), m, "seed {seed} step {step}: order matters");
    for k in FIELDS {
        let (v, s) = lean_field(ms, k);
        assert_eq!((field(&m, k), st(&m, k).to_string()), (v, s), "seed {seed} step {step}: field {k}");
        // G4: hidden only behind a later stamp.
        for (_, d) in ms {
            if field(d, k) != field(&m, k) {
                assert!(ms.iter().any(|(_, z)| st(z, k) > st(d, k)), "seed {seed} step {step}: {k} lost without a later stamp");
            }
        }
    }
    // G4 for tags: add / remove stamps are the members' maxima.
    let tags: BTreeSet<&String> = ms.iter().flat_map(|(_, d)| d.tags.keys()).collect();
    for t in tags {
        let a = ms.iter().filter_map(|(_, d)| d.tags.get(t).map(|x| x.0.clone())).max().unwrap_or_default();
        let r = ms.iter().filter_map(|(_, d)| d.tags.get(t).and_then(|x| x.1.clone())).max();
        let got = m.tags.get(t).cloned().unwrap_or_default();
        assert_eq!(got.0, a, "seed {seed} step {step}: tag add");
        assert_eq!(got.1, r, "seed {seed} step {step}: tag remove");
    }
    // G1: idempotent on the merged fields.
    let mm = merge_entry(&[("a", &m), ("b", &m)]).unwrap();
    for k in FIELDS {
        assert_eq!(field(&mm, k), field(&m, k));
    }
    assert_eq!(mm.tags, m.tags);
    // G5.
    let docs: Vec<&ItemDoc> = ms.iter().map(|(_, d)| *d).collect();
    assert_eq!(in_trash(&docs), lean_in_trash(&docs), "seed {seed} step {step}: trash rule");
    if !docs.iter().any(|d| covers(d)) {
        assert_eq!(in_trash(&docs), docs.iter().all(|d| d.deleted > 0), "seed {seed} step {step}: trash_iff_all");
    }
    assert_eq!(m.deleted > 0, in_trash(&docs));
}

#[test]
fn dedupe_model_random() {
    let seeds = env("DEDUPE_MODEL_SEEDS", 200);
    let steps = env("DEDUPE_MODEL_STEPS", 300);
    let mut stats: BTreeMap<&str, u64> = BTreeMap::new();
    for seed in 0..seeds {
        let mut rng = Rng(seed);
        let mut clocks: Vec<Clock> = (0..3).map(|i| Clock::new(format!("d{i}"))).collect();
        let mut now = 1_000_000u64;
        let n = 2 + rng.below(3);
        let mut recs: Vec<(String, ItemDoc)> = (0..n)
            .map(|i| {
                let f = FileInfo { ch: "H".into(), fk: format!("k{i}"), ..Default::default() };
                let c = &mut clocks[rng.below(3)];
                (format!("r{}", (b'a' + (i as u8 * 7 + seed as u8) % 26) as char), ItemDoc::new("x", f, c, now))
            })
            .collect();
        recs.sort_by(|a, b| a.0.cmp(&b.0));
        recs.dedup_by(|a, b| a.0 == b.0);
        for step in 0..steps {
            now += 1 + rng.below(1000) as u64;
            let ci = rng.below(3);
            if rng.chance(0.25) {
                // G6: an edit of the entry, written to every member.
                let before: Vec<String> = recs.iter().flat_map(|(_, d)| d.h.values().cloned()).collect();
                let max_before = before.iter().max().cloned().unwrap_or_default();
                let kf = FIELDS[rng.below(4)];
                let v = format!("e{step}");
                let (out, ()) = plan_edit(&recs, &mut clocks[ci], now, |m, c, t| match kf {
                    "name" => m.set_name(&v, c, t),
                    "star" => m.set_star((step % 6) as u8, c, t),
                    "annotation" => m.set_annotation(&v, c, t),
                    _ => m.set_url(&v, c, t),
                });
                let s = st(&out[0].1, kf).to_string();
                assert!(s > max_before, "seed {seed} step {step}: the edit's stamp is not above what it saw");
                for ((id, d), (id0, d0)) in out.iter().zip(&recs) {
                    assert_eq!(id, id0);
                    assert_eq!(st(d, kf), s, "one stamp to every member");
                    assert_eq!(field(d, kf), field(&out[0].1, kf), "one value to every member");
                    assert_eq!(d.file, d0.file, "own file kept");
                    assert_eq!(st(d, "file"), st(d0, "file"), "own file stamp kept");
                    assert_eq!((d.deleted, st(d, "deleted")), (d0.deleted, st(d0, "deleted")), "own trash kept");
                }
                let refs: Vec<(&str, &ItemDoc)> = out.iter().map(|(i, d)| (i.as_str(), d)).collect();
                let m = merge_entry(&refs).unwrap();
                assert_eq!(field(&m, kf), field(&out[0].1, kf), "plan_edit_shown");
                // A device holding only one member (plus older others) shows it too.
                let j = rng.below(out.len());
                let mut partial: Vec<(&str, &ItemDoc)> = vec![(out[j].0.as_str(), &out[j].1)];
                for (k, r) in recs.iter().enumerate() {
                    if k != j && rng.chance(0.5) {
                        partial.push((r.0.as_str(), &r.1));
                    }
                }
                let pm = merge_entry(&partial).unwrap();
                assert_eq!(field(&pm, kf), field(&out[0].1, kf), "plan_edit_keeps on a partial device");
                recs = out;
                *stats.entry("edits").or_default() += 1;
            } else {
                // A device edits one member record on its own (observing it first).
                let i = rng.below(recs.len());
                let c = &mut clocks[ci];
                edit(&mut recs[i].1, c, now, &mut rng);
                *stats.entry("member_edits").or_default() += 1;
            }
            let refs: Vec<(&str, &ItemDoc)> = recs.iter().map(|(i, d)| (i.as_str(), d)).collect();
            check_entry(&refs, seed, step);
            if refs.iter().any(|(_, d)| covers(d)) {
                *stats.entry("covering").or_default() += 1;
            }
            if in_trash(&refs.iter().map(|(_, d)| *d).collect::<Vec<_>>()) {
                *stats.entry("in_trash").or_default() += 1;
            }
        }
    }
    eprintln!("dedupe_model: {stats:?}");
    for k in ["edits", "covering", "in_trash"] {
        assert!(stats.get(k).copied().unwrap_or(0) > 0, "{k} not exercised");
    }
}

/// G2, G3 and the representative on the real `view`.
#[test]
fn view_groups_like_the_model() {
    let seeds = env("DEDUPE_MODEL_SEEDS", 200);
    for seed in 0..seeds {
        let mut rng = Rng(seed ^ 0xdead);
        let mut rep = Replica::new("L", "dd");
        let mut c = Clock::new("dd");
        let mut now = 1_000_000;
        let mut chs: BTreeMap<String, String> = BTreeMap::new();
        for _ in 0..(5 + rng.below(25)) {
            now += 10;
            let id = format!("i{:02}", rng.below(40));
            let ch = if rng.chance(0.2) { String::new() } else { format!("H{}", rng.below(4)) };
            let f = FileInfo { ch: ch.clone(), ..Default::default() };
            let mut d = ItemDoc::new("x", f, &mut c, now);
            if rng.chance(0.2) {
                d.set_trashed(true, &mut c, now);
            }
            rep.put(&id, "i", &serde_json::to_string(&d).unwrap(), None).unwrap();
            chs.insert(id, ch);
        }
        let v = merge::view(&rep, &BTreeSet::new(), |_, x| Some(x.v.clone()));
        // The model's entries: per key the least id; records without a hash alone.
        let mut by_key: BTreeMap<(Option<String>, String), Vec<String>> = BTreeMap::new();
        for (id, it) in &v.items {
            if !it.file.ch.is_empty() {
                by_key.entry((it.scope.clone(), it.file.ch.clone())).or_default().push(id.clone());
            }
        }
        let mut lean: BTreeSet<String> = v.items.iter().filter(|(_, it)| it.file.ch.is_empty()).map(|(i, _)| i.clone()).collect();
        lean.extend(by_key.values().map(|ids| ids.iter().min().unwrap().clone()));
        let code: BTreeSet<String> = v.entries().map(|e| e.id.clone()).collect();
        assert_eq!(code, lean, "seed {seed}: entries");
        // G2: no two entries with one key.
        let mut keys = BTreeSet::new();
        for e in v.entries().filter(|e| !e.file.ch.is_empty()) {
            assert!(keys.insert((e.scope.clone(), e.file.ch.clone())), "seed {seed}: two entries with one key");
        }
        // G3: every shown record in exactly one entry.
        for id in v.items.keys() {
            let s = v.shown_as(id).unwrap();
            let n = v.entries().filter(|e| v.members_of(&e.id).contains(id)).count();
            assert_eq!(n, 1, "seed {seed}: {id} in {n} entries");
            assert!(v.members_of(s).contains(id));
        }
    }
}
