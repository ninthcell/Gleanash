//! The real merge (`merge.rs`, `hlc.rs`) against the Lean model
//! (verify/SyncModel/Merge.lean).
//!
//! `item_merge_matches_the_model`: random histories of one item edited on
//! three devices whose clocks are skewed (one an hour behind, one ahead) and
//! sometimes restarted (`Clock` is not persisted: hlc.rs says observing the
//! record's stamps is enough). Devices keep sibling sets the way the store
//! does (an edit replaces what it merged; a sync keeps what the other side
//! has not replaced). Checked:
//! - the model's assumption (`Hist`): every stamp names one value per field,
//!   an unset field has the default value, and a new stamp is above every
//!   stamp of what the edit merged (`Above`);
//! - `merge_item` is the model's `merge`: per field the first sibling (dot
//!   order) with the largest stamp, stamps and add/remove stamps joined;
//! - `merge_congr`: sibling order does not matter;
//! - `merge_collapse`: joining some siblings into one changes nothing shown;
//! - `lost_only_to_later` / tag theorems on the shown values.
//!
//! `folder_tree_matches_the_rules`: `Tree::build` on every parent map of up to
//! 4 folders (and random ones of 6) with tied and distinct `parent` stamps:
//! the result has no cycle, keeps every folder, sends a dangling parent to
//! the top, and lifts exactly one folder per cycle: the one with the largest
//! `parent` stamp (ties: larger id).
//!
//! `MERGE_SEEDS` (default 300) and `MERGE_STEPS` (default 60) tune the first.

use gleanash_core::merge::{merge_item, FolderDoc, ItemDoc, Tree};
use gleanash_core::{Clock, Dot};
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
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

const FIELDS: [&str; 6] = ["name", "star", "annotation", "url", "deleted", "file"];

/// The value of a stamped field, as text.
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

/// Every stamp a document carries.
fn stamps(d: &ItemDoc) -> Vec<&str> {
    let mut v: Vec<&str> = d.h.values().map(String::as_str).collect();
    for s in [&d.tags, &d.folders] {
        for a in s.values() {
            v.push(&a.0);
            if let Some(r) = &a.1 {
                v.push(r);
            }
        }
    }
    v
}

/// The model's `merge`, written from its definition.
fn model_merge(sibs: &[(Dot, ItemDoc)]) -> ItemDoc {
    let mut s = sibs.to_vec();
    s.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = ItemDoc::default();
    for k in FIELDS {
        let top = s.iter().map(|(_, d)| stamp(d, k)).max().unwrap();
        let w = &s.iter().find(|(_, d)| stamp(d, k) == top).unwrap().1;
        match k {
            "name" => out.name = w.name.clone(),
            "star" => out.star = w.star,
            "annotation" => out.annotation = w.annotation.clone(),
            "url" => out.url = w.url.clone(),
            "deleted" => out.deleted = w.deleted,
            "file" => out.file = w.file.clone(),
            _ => unreachable!(),
        }
        if !top.is_empty() {
            out.h.insert(k.to_string(), top.to_string());
        }
    }
    for (_, d) in &s {
        for (k, v) in &d.h {
            let e = out.h.entry(k.clone()).or_default();
            if v > e {
                *e = v.clone();
            }
        }
        for (mine, theirs) in [(&mut out.tags, &d.tags), (&mut out.folders, &d.folders)] {
            for (e, a) in theirs {
                let m = mine.entry(e.clone()).or_default();
                if a.0 > m.0 {
                    m.0 = a.0.clone();
                }
                if a.1 > m.1 {
                    m.1 = a.1.clone();
                }
            }
        }
    }
    out
}

struct Version {
    doc: ItemDoc,
    dot: Dot,
    /// Versions this one replaced (transitively).
    ancestors: BTreeSet<usize>,
}

fn run(seed: u64, steps: u64) {
    const DEVS: usize = 3;
    let mut rng = Rng(seed);
    let skew: [i64; DEVS] = [0, -3_600_000, rng.below(600_000) as i64];
    let mut clocks: Vec<Clock> = (0..DEVS).map(|i| Clock::new(format!("d{i}"))).collect();
    let mut counters = [0u64; DEVS];
    let mut now: i64 = 1_800_000_000_000;
    let mut hist: Vec<Version> = vec![];
    let first = ItemDoc::new("a.jpg", Default::default(), &mut clocks[0], now as u64);
    counters[0] += 1;
    hist.push(Version { doc: first, dot: Dot::new("d0", 1), ancestors: BTreeSet::new() });
    let mut sibs: Vec<BTreeSet<usize>> = vec![BTreeSet::from([0]); DEVS];
    for _ in 0..steps {
        now += rng.below(4) as i64; // several writes per millisecond
        let i = rng.below(DEVS);
        if rng.below(10) < 3 {
            // Sync from another device: keep what neither side replaced.
            let j = (i + 1 + rng.below(DEVS - 1)) % DEVS;
            let all: BTreeSet<usize> = sibs[i].union(&sibs[j]).copied().collect();
            let replaced: BTreeSet<usize> = all.iter().flat_map(|&v| hist[v].ancestors.iter().copied()).collect();
            sibs[i] = all.difference(&replaced).copied().collect();
            continue;
        }
        if rng.below(20) == 0 {
            clocks[i] = Clock::new(format!("d{i}")); // a restart
        }
        let pairs: Vec<(Dot, ItemDoc)> = sibs[i].iter().map(|&v| (hist[v].dot.clone(), hist[v].doc.clone())).collect();
        let base = merge_item(&pairs).unwrap();
        let mut d = base.clone();
        let t = (now + skew[i]).max(0) as u64;
        let c = &mut clocks[i];
        let tag = ["cat", "dog", "sky"][rng.below(3)];
        let (key, before) = match rng.below(10) {
            0 => (Some("name"), d.set_name(["a", "b", "c"][rng.below(3)], c, t)),
            1 => (Some("star"), d.set_star(rng.below(6) as u8, c, t)),
            2 => (Some("annotation"), d.set_annotation(&format!("note {}", rng.below(4)), c, t)),
            3 => (Some("url"), d.set_url(["", "https://x"][rng.below(2)], c, t)),
            4 => (Some("deleted"), d.set_trashed(rng.below(2) == 0, c, t)),
            5 | 6 => (None, d.add_tag(tag, c, t)),
            7 | 8 => (None, d.remove_tag(tag, c, t)),
            _ => (None, if rng.below(2) == 0 { d.add_folder("f1", c, t) } else { d.remove_folder("f1", c, t) }),
        };
        let () = before;
        // `Above`: the new stamp is above every stamp of what was merged.
        let base_max = stamps(&base).into_iter().max().unwrap_or("").to_string();
        if let Some(k) = key {
            assert!(stamp(&d, k) > base_max.as_str(), "seed {seed}: new stamp not above the base (clock skew/restart)");
        }
        if d == base {
            continue; // remove_tag of an absent tag writes nothing
        }
        counters[i] += 1;
        let ancestors: BTreeSet<usize> = sibs[i].iter().flat_map(|&v| hist[v].ancestors.iter().copied().chain([v])).collect();
        hist.push(Version { doc: d, dot: Dot::new(format!("d{i}"), counters[i]), ancestors });
        sibs[i] = BTreeSet::from([hist.len() - 1]);
    }
    // The model's assumption: a stamp names one value; unset means default.
    let default = ItemDoc::default();
    for k in FIELDS {
        let mut seen: BTreeMap<&str, String> = BTreeMap::new();
        for v in &hist {
            let s = stamp(&v.doc, k);
            let val = field(&v.doc, k);
            if s.is_empty() && k != "file" {
                assert_eq!(val, field(&default, k), "seed {seed}: unset {k} with a value");
            }
            let prev = seen.entry(s).or_insert_with(|| val.clone());
            assert_eq!(*prev, val, "seed {seed}: stamp {s:?} names two values of {k}");
        }
    }
    // Random sibling sets of the history.
    for _ in 0..40 {
        let set: Vec<usize> = (0..hist.len()).filter(|_| rng.below(3) == 0).collect();
        if set.is_empty() {
            continue;
        }
        let pairs: Vec<(Dot, ItemDoc)> = set.iter().map(|&v| (hist[v].dot.clone(), hist[v].doc.clone())).collect();
        let got = merge_item(&pairs).unwrap();
        let want = model_merge(&pairs);
        for k in FIELDS {
            assert_eq!(field(&got, k), field(&want, k), "seed {seed}: field {k} differs from the model");
        }
        assert_eq!(got.h, want.h, "seed {seed}: stamps");
        assert_eq!(got.tags, want.tags, "seed {seed}: tags");
        assert_eq!(got.folders, want.folders, "seed {seed}: folders");
        // merge_congr: order does not matter.
        let mut rev = pairs.clone();
        rev.reverse();
        assert_eq!(merge_item(&rev).unwrap(), got, "seed {seed}: order matters");
        // lost_only_to_later: a shown field differs from a sibling's only if
        // that sibling's write to the field is older than the shown one.
        for (_, d) in &pairs {
            for k in FIELDS {
                if field(&got, k) != field(d, k) {
                    assert!(stamp(d, k) < stamp(&got, k), "seed {seed}: {k} hidden without a later write");
                }
            }
        }
        // merge_collapse: join a part of the set into one sibling (as an edit
        // would, under the editor's next dot) — nothing shown changes.
        if pairs.len() >= 2 {
            let cut = 1 + rng.below(pairs.len() - 1);
            let joined = merge_item(&pairs[..cut]).unwrap();
            let mut rest = pairs[cut..].to_vec();
            rest.push((Dot::new("zz", 1), joined));
            let again = merge_item(&rest).unwrap();
            for k in FIELDS {
                assert_eq!(field(&again, k), field(&got, k), "seed {seed}: collapsing changed {k}");
            }
            assert_eq!(again.tag_list(), got.tag_list(), "seed {seed}: collapsing changed tags");
            assert_eq!(again.folder_list(), got.folder_list(), "seed {seed}: collapsing changed folders");
        }
    }
}

#[test]
fn item_merge_matches_the_model() {
    let seeds = env("MERGE_SEEDS", 300);
    let steps = env("MERGE_STEPS", 60);
    for seed in 0..seeds {
        run(seed, steps);
    }
}

/// The tree rules, written out independently of the implementation.
fn expected_tree(parents: &[(String, Option<String>, String)]) -> (BTreeMap<String, Option<String>>, Vec<String>) {
    let ids: BTreeSet<&str> = parents.iter().map(|(id, _, _)| id.as_str()).collect();
    let p: BTreeMap<&str, Option<&str>> = parents.iter().map(|(id, par, _)| (id.as_str(), par.as_deref().filter(|x| ids.contains(x)))).collect();
    let st: BTreeMap<&str, &str> = parents.iter().map(|(id, _, s)| (id.as_str(), s.as_str())).collect();
    // Cycles of the one-parent graph: a node is on one if following parents returns to it.
    fn cycle_of<'a>(p: &BTreeMap<&'a str, Option<&'a str>>, f: &'a str) -> Option<BTreeSet<&'a str>> {
        let mut cyc = BTreeSet::from([f]);
        let mut cur = p[f];
        for _ in 0..=p.len() {
            match cur {
                Some(c) if c == f => return Some(cyc),
                Some(c) => {
                    cyc.insert(c);
                    cur = p[c];
                }
                None => return None,
            }
        }
        None
    }
    let mut lifted = BTreeSet::new();
    for f in &ids {
        if let Some(cyc) = cycle_of(&p, f) {
            let cut = cyc.iter().max_by(|a, b| st[*a].cmp(st[*b]).then(a.cmp(b))).unwrap();
            lifted.insert(cut.to_string());
        }
    }
    let eff = p.iter().map(|(id, par)| (id.to_string(), if lifted.contains(*id) { None } else { par.map(String::from) })).collect();
    (eff, lifted.into_iter().collect())
}

fn check_tree(parents: &[(String, Option<String>, String)]) {
    let merged: BTreeMap<String, (FolderDoc, usize)> = parents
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
    let (eff, lifted) = expected_tree(parents);
    assert_eq!(t.folders.len(), parents.len(), "{parents:?}: a folder went missing");
    for (id, v) in &t.folders {
        assert_eq!(v.parent, eff[id], "{parents:?}: parent of {id}");
    }
    assert_eq!(t.lifted, lifted, "{parents:?}: lifted");
    // No cycle: from every folder the top is reached.
    for id in t.folders.keys() {
        let mut cur = Some(id.clone());
        for _ in 0..=parents.len() {
            cur = cur.and_then(|c| t.folders[&c].parent.clone());
        }
        assert!(cur.is_none(), "{parents:?}: cycle through {id}");
    }
}

#[test]
fn folder_tree_matches_the_rules() {
    // Every parent map of 1–4 folders (parent: none, one of them, or a
    // deleted folder), with parent stamps all tied, or distinct in two orders.
    for n in 1..=4usize {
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
    // Random larger ones.
    let mut rng = Rng(7);
    for _ in 0..20_000 {
        let n = 5 + rng.below(3);
        let parents: Vec<(String, Option<String>, String)> = (0..n)
            .map(|i| {
                let par = match rng.below(n + 2) {
                    0 => None,
                    1 => Some("gone".to_string()),
                    k => Some(((b'a' + (k - 2) as u8) as char).to_string()),
                };
                (((b'a' + i as u8) as char).to_string(), par, rng.below(3).to_string())
            })
            .collect();
        check_tree(&parents);
    }
}
