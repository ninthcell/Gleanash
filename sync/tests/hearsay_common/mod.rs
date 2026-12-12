//! Bookkeeping for the hearsay runs of `sim.rs` and `model_blobs.rs`:
//! when a device's shown
//! "only here" set (`Machine::local_only()`) loses an item that is still
//! only-here by direct word (`Machine::local_only_direct()`), an archive's
//! acknowledgement or vector reached it second-hand. Counts those, and how
//! many crossings the acknowledgement made.
//!
//! Crossings: an archive tells a device directly (`acks`). A device that
//! learned it that way passes it on (`held_by`): one crossing. A device that
//! only heard it passes it on again: two (or more). The depth is read off the
//! sender's state when the `held_by` arrives (an acknowledgement a device
//! holds directly stays, except on a role change or a dead record).

#![allow(dead_code)]

use gleanash_core::{Dot, VClock};
use gleanash_sync::Machine;
use std::collections::{BTreeMap, BTreeSet};

type Acks = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Default, Debug, Clone)]
pub struct HearsayStats {
    /// Items that left the shown local-only set while still in the direct one.
    pub cleared: u64,
    /// ... of which everything that cleared them (the archive's acknowledgement
    /// of the original, its vector for the record) crossed once.
    pub cleared_one_hop: u64,
    /// ... of which some part needed two or more crossings.
    pub cleared_two_hops: u64,
    /// ... of which an original's acknowledgement was heard (the rest cleared by the
    /// archives' vector alone, for the record).
    pub cleared_with_ack: u64,
    /// Acknowledgements newly kept from a `held_by`, by crossings.
    pub entries_one_hop: u64,
    pub entries_two_hops: u64,
    /// Originals held with an acknowledgement known only second-hand for the
    /// key the record names, each time `may_evict` was asked about them.
    pub hearsay_only_asked: u64,
    /// `may_evict` asked and true, each of which a direct acknowledgement backs.
    pub evict_true_direct: u64,
}

impl HearsayStats {
    pub fn add(&mut self, o: &HearsayStats) {
        self.cleared += o.cleared;
        self.cleared_one_hop += o.cleared_one_hop;
        self.cleared_two_hops += o.cleared_two_hops;
        self.cleared_with_ack += o.cleared_with_ack;
        self.entries_one_hop += o.entries_one_hop;
        self.entries_two_hops += o.entries_two_hops;
        self.hearsay_only_asked += o.hearsay_only_asked;
        self.evict_true_direct += o.evict_true_direct;
    }
}

pub struct Tracker {
    shown: Vec<Option<BTreeSet<String>>>,
    /// (device, item, who) → fewest crossings the acknowledgement made.
    depth: BTreeMap<(usize, String, String), u8>,
    /// The archives' vector as heard with one crossing only (what the
    /// device's `safe_v` does not have yet), per device.
    v1: Vec<VClock>,
    pub stats: HearsayStats,
}

impl Tracker {
    pub fn new(n: usize) -> Tracker {
        Tracker { shown: vec![None; n], depth: BTreeMap::new(), v1: vec![VClock::new(); n], stats: HearsayStats::default() }
    }

    /// The device's machine was replaced (a restart, a rebuilt archive): its
    /// shown set is not comparable with the one before.
    pub fn reset(&mut self, i: usize) {
        self.shown[i] = None;
    }

    /// The device lost its state altogether (a rebuilt archive).
    pub fn forget(&mut self, i: usize) {
        self.shown[i] = None;
        self.depth.retain(|k, _| k.0 != i);
        self.v1[i] = VClock::new();
    }

    /// After every input of device `i`: shown ⊆ direct, and count what
    /// hearsay cleared.
    /// `dots` gives the dots of an item's record.
    pub fn observe(&mut self, i: usize, m: &Machine, dots: &dyn Fn(&str) -> Vec<Dot>) {
        let (shown, direct) = (m.local_only(), m.local_only_direct());
        assert!(shown.is_subset(direct), "dev {i}: shown only-here {:?} not within the direct set {:?}", shown.difference(direct).collect::<Vec<_>>(), direct);
        if let Some(prev) = &self.shown[i] {
            let gone: Vec<&String> = prev.iter().filter(|id| !shown.contains(*id) && direct.contains(*id)).collect();
            for id in gone {
                self.stats.cleared += 1;
                // Crossings each part of the clearing needed; the most decides.
                let st = m.state();
                let ds = dots(id);
                let mut need = 0u8;
                if !ds.iter().all(|d| st.safe_v.covers(d)) {
                    need = if ds.iter().all(|d| st.safe_v.covers(d) || self.v1[i].covers(d)) { 1 } else { 2 };
                }
                if !st.acks.get(id).is_some_and(|w| !w.is_empty()) {
                    let d: Vec<u8> = self.depth.range((i, id.clone(), String::new())..).take_while(|(k, _)| k.0 == i && &k.1 == id).map(|(_, d)| *d).collect();
                    if let Some(&d) = d.iter().min() {
                        need = need.max(d);
                        self.stats.cleared_with_ack += 1;
                    }
                }
                if need <= 1 {
                    self.stats.cleared_one_hop += 1;
                } else {
                    self.stats.cleared_two_hops += 1;
                }
            }
        }
        if self.shown[i].as_ref() != Some(shown) {
            self.shown[i] = Some(shown.clone());
        }
    }

    /// What `heard.acks` of `m` holds, to compare after a `held_by`.
    pub fn snapshot(m: &Machine) -> Acks {
        m.state().heard.acks.clone()
    }

    /// A `held_by` from `from` was handled by device `to` (`before` is its
    /// [`Tracker::snapshot`] from before).
    pub fn held_by(&mut self, to: usize, before: &Acks, to_m: &Machine, from_m: &Machine) {
        if to_m.state().heard.v.dominates(&from_m.state().safe_v) {
            self.v1[to].join(&from_m.state().safe_v);
        }
        for (id, whos) in &to_m.state().heard.acks {
            for (who, fk) in whos {
                if before.get(id).and_then(|m| m.get(who)) == Some(fk) {
                    continue;
                }
                let direct = from_m.state().acks.get(id).and_then(|m| m.get(who)) == Some(fk);
                let d = if direct { 1u8 } else { 2 };
                if direct {
                    self.stats.entries_one_hop += 1;
                } else {
                    self.stats.entries_two_hops += 1;
                }
                let e = self.depth.entry((to, id.clone(), who.clone())).or_insert(d);
                *e = (*e).min(d);
            }
        }
    }

    /// The eviction rule: `may_evict`
    /// is true only on an archive's direct acknowledgement for the key
    /// `fk`, never on hearsay. Panics with `who` otherwise.
    pub fn check_evict(&mut self, who: &str, m: &Machine, id: &str, fk: &str) {
        let st = m.state();
        let direct = st.acks.get(id).is_some_and(|w| w.values().any(|k| k == fk));
        if m.may_evict(id, fk) {
            assert!(direct, "{who}: may_evict({id}, {fk}) is true without a direct acknowledgement (acks {:?}, heard {:?})", st.acks.get(id), st.heard.acks.get(id));
            self.stats.evict_true_direct += 1;
        } else if !direct && st.heard.acks.get(id).is_some_and(|w| w.values().any(|k| k == fk)) {
            self.stats.hearsay_only_asked += 1;
        }
    }
}
