//! Y2 (progress) of the real `Machine` against `verify/SyncModel/Engine2Progress.lean`.
//!
//! The harness (hosts with a "disk" taken at each flush, the network of the
//! model, the per-step checks of `Step.refines`, `Hon`, the gate and
//! `no_gap`) is a copy of `model_engine.rs`'s (that file is left as it is).
//! What is new is the quiet phase, which follows the proved statement
//! `quiet_progress`:
//!
//! - **setting** (`PairLbl ∪ Away`): after a random phase (commits, tiny tomb
//!   caps so horizons move and `NeedFull` happens, drops, reconnects, flushes
//!   answered late, rotations) writes stop; the connection 0–1 comes up and
//!   stays up; every other link goes down and stays down (other devices are
//!   idle); no rotation, no stall (`stall_ms` is huge).
//! - **fair scheduling** (H6): at each step one of: deliver the head of a
//!   random non-empty direction of 0–1, answer a flush, fire a device's
//!   timers after the time moved past its next deadline. Every enabled kind
//!   keeps a positive chance, so every continuously useful step is taken.
//! - **the measure, observable part**: `mu` is lexicographic; its first three
//!   components are computable from the replicas and the wire: `c1` = the
//!   deficit of both vectors below `U` (their join at the start of the quiet
//!   phase; `Σ_j U_j − V_j`), `c2` = hellos in flight both ways, `c3` = the
//!   horizon deficit `Σ_j V_j − H_j` of both. Checked at every step: `U`
//!   stays an upper bound, and `(c1, c2, c3)` never increases
//!   lexicographically (every step of the proof decreases `mu` or leaves the
//!   connection's view, so these prefixes can only go down or stay).
//! - **`not_stuck`**: whenever nothing is in flight, no flush is due and no
//!   timer would do anything (the machines' `next_deadline` is past and a
//!   round of ticks sends nothing), the two vectors and checksums are equal.
//! - **`quiet_progress`**: the phase reaches that point. The proved bound is
//!   the well-founded measure, not a number; the run reports the longest
//!   quiet phase and fails only above a large safety cap.
//!
//! `PROGRESS_SEEDS` (default 200) and `PROGRESS_STEPS` (default 300).

#![allow(dead_code)]

use gleanash_core::{Applied, Delta, Dot, Listing, Record, Replica, VClock, Version};
use gleanash_sync::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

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

/// The model's `Event` (the history `ev`).
struct Ev {
    rid: String,
    put: bool,
    ctx: VClock,
}

/// What every host saw: deltas and listings made (the sender states the
/// model's messages carry), the content of every dot ever written.
#[derive(Default)]
struct Reg {
    deltas: Vec<Delta>,
    listings: Vec<Listing>,
    versions: BTreeMap<Dot, Version>,
    hist: BTreeMap<Dot, Ev>,
    /// (device index, `vs`) of each apply in the current `handle` call.
    applied: Vec<(usize, VClock)>,
    violations: Vec<String>,
    gaps_seen: u64,
}

struct TestHost {
    me: usize,
    rep: Replica,
    disk: Replica,
    base: String,
    rotations: u32,
    reg: Rc<RefCell<Reg>>,
}

impl TestHost {
    fn flush(&mut self) {
        let (c, v) = (self.rep.counter(), self.rep.vector().clone());
        self.rep.mark_durable_v(c, &v);
        self.disk = self.rep.clone();
    }
    fn bad(&self, s: String) {
        self.reg.borrow_mut().violations.push(s);
    }
}

fn ce(e: gleanash_core::Error) -> HostError {
    HostError::Core(e)
}

impl Host for TestHost {
    fn hello(&self) -> HelloInfo {
        let r = &self.rep;
        HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() }
    }
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError> {
        let d = self.rep.delta_for(peer).map_err(ce)?;
        // NeedFull passed: the sender's horizon is under `for`.
        if !d.for_v.dominates(self.rep.horizon()) {
            self.bad(format!("dev {}: delta made for a vector below the horizon", self.me));
        }
        self.reg.borrow_mut().deltas.push(d.clone());
        Ok(d)
    }
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
        self.apply_delta_owned(d.clone())
    }
    fn apply_delta_owned(&mut self, d: Delta) -> Result<Applied, HostError> {
        // Step.refines: the delta is exactly one some sender made.
        if !self.reg.borrow().deltas.iter().any(|x| x == &d) {
            self.bad(format!("dev {}: applies a delta no sender made (partial, mixed or altered)", self.me));
        }
        let gap = !self.rep.vector().dominates(&d.for_v);
        let vs = d.vs.clone();
        let r = self.rep.apply_delta_owned(d).map_err(ce);
        match &r {
            Ok(_) => {
                if gap {
                    self.bad(format!("dev {}: a delta applied across a gap", self.me));
                }
                self.reg.borrow_mut().applied.push((self.me, vs));
            }
            Err(HostError::Core(gleanash_core::Error::Gap)) => self.reg.borrow_mut().gaps_seen += 1,
            Err(e) => self.bad(format!("dev {}: apply_delta: {e}", self.me)),
        }
        r
    }
    fn listing(&self) -> Result<Listing, HostError> {
        let l = self.rep.listing().map_err(ce)?;
        self.reg.borrow_mut().listings.push(l.clone());
        Ok(l)
    }
    fn full_wants(&self, l: &Listing) -> Vec<Dot> {
        self.rep.full_wants(l)
    }
    fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, HostError> {
        self.rep.fetch(dots).map_err(ce)
    }
    fn apply_full(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        {
            let reg = self.reg.borrow();
            if !reg.listings.iter().any(|x| x == l) {
                drop(reg);
                self.bad(format!("dev {}: applies a listing no sender made", self.me));
            } else {
                for r in fetched {
                    for x in &r.vers {
                        if reg.versions.get(&x.dot) != Some(x) {
                            let s = format!("dev {}: fetched version {} is not the one written", self.me, x.dot);
                            drop(reg);
                            self.bad(s);
                            return self.rep.apply_full(l, fetched).map_err(ce);
                        }
                    }
                }
            }
        }
        let r = self.rep.apply_full(l, fetched).map_err(ce);
        match &r {
            Ok(_) => self.reg.borrow_mut().applied.push((self.me, l.vs.clone())),
            Err(HostError::Core(gleanash_core::Error::Missing(_))) => {}
            Err(e) => self.bad(format!("dev {}: apply_full: {e}", self.me)),
        }
        r
    }
    fn vector(&self) -> VClock {
        self.rep.vector().clone()
    }
    fn lost_wants(&self, l: &Listing) -> Vec<Dot> {
        self.rep.lost_wants(l)
    }
    fn restore_lost(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        self.rep.restore_lost(l, fetched).map_err(ce)
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        self.flush();
        self.rotations += 1;
        let new = format!("{}r{}", self.base, self.rotations);
        self.rep.rotate(new.clone()).map_err(ce)?;
        self.disk = self.rep.clone();
        Ok(new)
    }
    fn items(&self, _f: &mut dyn FnMut(&Record)) {}
    fn has_blob(&self, _id: &str, _kind: BlobKind) -> bool {
        false
    }
    fn blob_len(&self, _id: &str, _kind: BlobKind) -> Option<u64> {
        None
    }
    fn blob_partial(&self, _id: &str, _kind: BlobKind) -> u64 {
        0
    }
    fn missing_blobs(&self, _kind: BlobKind) -> Vec<String> {
        vec![]
    }
}

/// Every part of `Store.lean`'s `Inv` on one replica (as in model_refinement.rs).
fn check_inv(r: &Replica, hist: &BTreeMap<Dot, Ev>, at: &str) {
    let sup = |d: &Dot, k: &Dot| hist[k].rid == hist[d].rid && hist[k].ctx.covers(d);
    let v = r.vector();
    let h = r.horizon();
    for (dev, &n) in v.iter() {
        for i in 1..=n {
            let d = Dot::new(dev.clone(), i);
            let ev = hist.get(&d).unwrap_or_else(|| panic!("{at}: covers unwritten {d}"));
            assert!(v.dominates(&ev.ctx), "{at}: not causally closed at {d}");
        }
    }
    let mut by_rid: BTreeMap<&str, Vec<&Dot>> = BTreeMap::new();
    for d in hist.keys().filter(|d| v.covers(d)) {
        by_rid.entry(hist[d].rid.as_str()).or_default().push(d);
    }
    let mut vers = BTreeSet::new();
    let mut held = BTreeSet::new();
    for rec in r.records() {
        for x in &rec.vers {
            vers.insert(x.dot.clone());
            held.insert(x.dot.clone());
        }
        for t in &rec.tombs {
            assert!(v.covers(t) && !hist[t].put && hist[t].rid == rec.id, "{at}: bad tomb {t}");
            held.insert(t.clone());
        }
    }
    let mut live = BTreeSet::new();
    for dots in by_rid.values() {
        for d in dots {
            if hist[*d].put && !dots.iter().any(|k| sup(d, k)) {
                live.insert((*d).clone());
            }
        }
    }
    assert_eq!(vers, live, "{at}: held versions differ from live V");
    assert!(v.dominates(h), "{at}: horizon above the vector");
    let traced = |k: &Dot| held.contains(k) || h.covers(k);
    for dots in by_rid.values() {
        for d in dots {
            assert!(traced(d) || dots.iter().any(|k| sup(d, k) && traced(k)), "{at}: no trace of {d}");
        }
    }
}

struct Dev {
    host: TestHost,
    m: Machine,
    gen: u32,
    /// Flushes asked for and not yet answered.
    flush_due: bool,
    /// Join of the vectors applied since its last ack.
    unacked: VClock,
}

struct Link {
    up: bool,
    names: [String; 2],
    /// a→b, b→a.
    q: [VecDeque<Msg>; 2],
}

#[derive(Default, Debug, Clone)]
struct Stats {
    commits: u64,
    deliveries: u64,
    drops: u64,
    rotations: u64,
    deltas_in: u64,
    fulls_in: u64,
    listings_out: u64,
    quiet_max: u64,
    quiet_bound_max: u64,
}

struct World {
    seed: u64,
    rng: Rng,
    now: u64,
    devs: Vec<Dev>,
    links: BTreeMap<(usize, usize), Link>,
    reg: Rc<RefCell<Reg>>,
    st: Stats,
    /// Messages delivered (the model's `deliver` steps) in the quiet phase.
    quiet_steps: u64,
}

impl World {
    fn new(seed: u64, n: usize) -> World {
        let mut rng = Rng(seed ^ 0x51ed);
        let reg = Rc::new(RefCell::new(Reg::default()));
        let mut devs = vec![];
        for i in 0..n {
            let base = format!("d{i}");
            let mut rep = Replica::new("lib", base.clone());
            rep.set_tomb_cap(1 + rng.below(3));
            rep.set_gated(true);
            rep.track_durable_vector();
            let host = TestHost { me: i, disk: rep.clone(), rep, base, rotations: 0, reg: reg.clone() };
            // The model feeds `dup` and hello claims as often as it likes; the rotation limit
            // (tested in `rotation_limit.rs`) would rest the relay or the peer for an hour
            // and stop the progress this model checks, so it is off here.
            let cfg = Config { role: if i == 0 { Role::Archive } else { Role::Cache }, delta_bytes: 200 + rng.below(400), stall_ms: 1 << 40, seed: seed ^ i as u64, rotate_limit: u32::MAX, ..Config::default() };
            let m = Machine::new(cfg, &host, None);
            devs.push(Dev { host, m, gen: 0, flush_due: false, unacked: VClock::new() });
        }
        let mut links = BTreeMap::new();
        for a in 0..n {
            for b in a + 1..n {
                links.insert((a, b), Link { up: false, names: [String::new(), String::new()], q: [VecDeque::new(), VecDeque::new()] });
            }
        }
        World { seed, rng, now: 1000, devs, links, reg, st: Stats::default(), quiet_steps: 0 }
    }

    fn fail(&self, what: String) -> ! {
        panic!("seed {} t={}: {what}", self.seed, self.now)
    }

    fn feed(&mut self, i: usize, input: Input) {
        let mut q = VecDeque::from([input]);
        while let Some(inp) = q.pop_front() {
            self.reg.borrow_mut().applied.clear();
            let now = self.now;
            let d = &mut self.devs[i];
            let acts = d.m.handle(&mut d.host, now, inp);
            let applied: Vec<VClock> = self.reg.borrow().applied.iter().filter(|(k, _)| *k == i).map(|(_, v)| v.clone()).collect();
            for vs in &applied {
                self.devs[i].unacked.join(vs);
            }
            for a in acts {
                self.act(i, a, &mut q);
            }
            self.check(&format!("after a call on dev {i}"));
        }
    }

    fn link_of(&self, i: usize, peer: &str) -> Option<((usize, usize), usize)> {
        for (&(a, b), l) in &self.links {
            if l.up && a == i && l.names[0] == peer {
                return Some(((a, b), 0));
            }
            if l.up && b == i && l.names[1] == peer {
                return Some(((a, b), 1));
            }
        }
        None
    }

    fn act(&mut self, i: usize, a: Action, q: &mut VecDeque<Input>) {
        match a {
            Action::Send { peer, msg } => {
                let rep = &self.devs[i].host.rep;
                let disk = &self.devs[i].host.disk;
                match &msg {
                    Msg::Hello { v, digest, .. } | Msg::Ack { v, digest, .. } => {
                        // Hon: a vector the sender has; a checksum only with the whole vector.
                        if !rep.vector().dominates(v) {
                            self.fail(format!("dev {i} advertises more than it has"));
                        }
                        if !digest.is_empty() && (v != rep.vector() || digest != &rep.digest()) {
                            self.fail(format!("dev {i} advertises a checksum not of its vector"));
                        }
                        // Y5 / A1: no more than its disk holds, any device's dots.
                        if !disk.vector().dominates(v) {
                            self.fail(format!("dev {i} advertises dots its disk does not hold (ack/hello before the flush)"));
                        }
                        if let Msg::Ack { v, hold: 0, .. } = &msg {
                            // Y5 (machine part): it covers everything applied since the last ack.
                            if !v.dominates(&self.devs[i].unacked) {
                                self.fail(format!("dev {i} acks without what it applied"));
                            }
                            self.devs[i].unacked = VClock::new();
                        }
                    }
                    _ => {}
                }
                let Some((k, side)) = self.link_of(i, &peer) else { return };
                self.links.get_mut(&k).unwrap().q[side].push_back(msg);
            }
            Action::Flush => self.devs[i].flush_due = true,
            Action::Reconnect { .. } => {
                self.st.rotations += 1;
                self.drop_links(i, true);
                self.devs[i].gen += 1;
            }
            Action::Note { note: Note::Diverged { device } } => self.fail(format!("dev {i} reports {device} diverged")),
            _ => {}
        }
        let _ = q;
    }

    fn drop_links(&mut self, i: usize, silent_self: bool) {
        let keys: Vec<(usize, usize)> = self.links.keys().cloned().filter(|(a, b)| *a == i || *b == i).collect();
        for k in keys {
            self.link_down(k, if silent_self { Some(i) } else { None });
        }
    }

    fn link_down(&mut self, k: (usize, usize), skip: Option<usize>) {
        let l = self.links.get_mut(&k).unwrap();
        if !l.up {
            return;
        }
        l.up = false;
        l.q = [VecDeque::new(), VecDeque::new()];
        let names = l.names.clone();
        self.st.drops += 1;
        for (side, dev) in [(0, k.0), (1, k.1)] {
            if Some(dev) != skip {
                self.feed(dev, Input::PeerDown { peer: names[side].clone() });
            }
        }
    }

    fn link_up(&mut self, k: (usize, usize)) {
        let (a, b) = k;
        if self.links[&k].up {
            return;
        }
        let (na, nb) = (format!("p{b}g{}", self.devs[b].gen), format!("p{a}g{}", self.devs[a].gen));
        {
            let l = self.links.get_mut(&k).unwrap();
            l.up = true;
            l.names = [na.clone(), nb.clone()];
        }
        let (da, db) = (self.devs[b].host.rep.device().to_string(), self.devs[a].host.rep.device().to_string());
        self.feed(a, Input::PeerUp { peer: na, device: da, kind: "desktop".into(), path: Path::Direct });
        self.feed(b, Input::PeerUp { peer: nb, device: db, kind: "desktop".into(), path: Path::Direct });
    }

    /// One message from a random non-empty queue (arbitrary delays, FIFO per direction).
    fn deliver_one(&mut self) -> bool {
        let full: Vec<((usize, usize), usize)> = self.links.iter().flat_map(|(k, l)| (0..2).filter(move |&s| l.up && !l.q[s].is_empty()).map(move |s| (*k, s))).collect();
        if full.is_empty() {
            return false;
        }
        let (k, side) = full[self.rng.below(full.len())];
        let l = self.links.get_mut(&k).unwrap();
        let msg = l.q[side].pop_front().unwrap();
        let to = if side == 0 { k.1 } else { k.0 };
        let from_name = l.names[1 - side].clone();
        self.st.deliveries += 1;
        self.feed(to, Input::Message { peer: from_name, msg });
        true
    }

    fn flush_one(&mut self) -> bool {
        let due: Vec<usize> = (0..self.devs.len()).filter(|&i| self.devs[i].flush_due).collect();
        if due.is_empty() {
            return false;
        }
        let i = due[self.rng.below(due.len())];
        self.devs[i].flush_due = false;
        self.devs[i].host.flush();
        self.feed(i, Input::Durable);
        true
    }

    fn commit(&mut self, i: usize) {
        let rid = format!("r{}", self.rng.below(4));
        let put = self.rng.chance(70);
        let ctx = self.devs[i].host.rep.vector().clone();
        let payload = format!("{}/{}", self.seed, self.st.commits);
        let dot = if put { self.devs[i].host.rep.put(&rid, "n", &payload, None).map(Some) } else { self.devs[i].host.rep.delete(&rid) };
        let Ok(Some(dot)) = dot else { return };
        self.st.commits += 1;
        {
            let mut reg = self.reg.borrow_mut();
            if put {
                let v = self.devs[i].host.rep.version(&dot).unwrap().1.clone();
                reg.versions.insert(dot.clone(), v);
            }
            assert!(reg.hist.insert(dot, Ev { rid, put, ctx }).is_none(), "dot issued twice");
        }
        self.feed(i, Input::Changed);
    }

    fn check(&self, at: &str) {
        let reg = self.reg.borrow();
        if let Some(v) = reg.violations.first() {
            self.fail(format!("{at}: {v}"));
        }
        if reg.gaps_seen > 0 {
            self.fail(format!("{at}: a delta hit a gap (no_gap)"));
        }
        for (k, d) in self.devs.iter().enumerate() {
            check_inv(&d.host.rep, &reg.hist, &format!("seed {} {at}: replica {k}", self.seed));
            if d.m.stats().repairs > 0 {
                self.fail(format!("{at}: dev {k} asked for a repair (compare_quiet)"));
            }
            // The gate: nobody holds my own dots beyond my durable mark.
            for (j, e) in self.devs.iter().enumerate() {
                if j != k && e.host.rep.vector().get(d.host.rep.device()) > d.host.rep.durable() {
                    self.fail(format!("{at}: dev {j} holds non-durable dots of dev {k}"));
                }
            }
        }
    }

    fn random_step(&mut self) {
        self.now += self.rng.below(40) as u64;
        let n = self.devs.len();
        let roll = self.rng.below(100);
        if roll < 40 {
            if !self.deliver_one() {
                let i = self.rng.below(n);
                self.feed(i, Input::Tick);
            }
        } else if roll < 58 {
            let i = self.rng.below(n);
            self.commit(i);
        } else if roll < 70 {
            if !self.flush_one() {
                let i = self.rng.below(n);
                // A background flush the host makes on its own.
                self.devs[i].host.flush();
                self.feed(i, Input::Durable);
            }
        } else if roll < 82 {
            let i = self.rng.below(n);
            self.feed(i, Input::Tick);
        } else if roll < 92 {
            let keys: Vec<(usize, usize)> = self.links.keys().cloned().collect();
            let k = keys[self.rng.below(keys.len())];
            self.link_up(k);
        } else if roll < 98 {
            let keys: Vec<(usize, usize)> = self.links.keys().cloned().filter(|k| self.links[k].up).collect();
            if !keys.is_empty() {
                let k = keys[self.rng.below(keys.len())];
                self.link_down(k, None);
            }
        } else {
            let i = self.rng.below(n);
            self.feed(i, Input::Duplicate);
        }
    }

    /// The observable prefix `(c1, c2, c3)` of `Engine2Progress.mu` for the
    /// connection 0–1 against the bound `u`.
    fn prefix(&self, u: &VClock) -> (u64, u64, u64) {
        let def = |v: &VClock| -> u64 { u.iter().map(|(d, &n)| n.saturating_sub(v.get(d))).sum() };
        let hdef = |r: &Replica| -> u64 { r.vector().iter().map(|(d, &n)| n.saturating_sub(r.horizon().get(d))).sum() };
        let (a, b) = (&self.devs[0].host.rep, &self.devs[1].host.rep);
        let l = &self.links[&(0, 1)];
        let hellos = l.q.iter().flat_map(|q| q.iter()).filter(|m| matches!(m, Msg::Hello { .. })).count() as u64;
        (def(a.vector()) + def(b.vector()), hellos, hdef(a) + hdef(b))
    }

    /// Nothing in flight on 0–1, no flush due, and a round of timers (past
    /// every deadline) sends nothing and asks for nothing.
    fn quiescent(&mut self) -> bool {
        if self.links[&(0, 1)].q.iter().any(|q| !q.is_empty()) || self.devs.iter().take(2).any(|d| d.flush_due) {
            return false;
        }
        let dl = self.devs.iter().take(2).filter_map(|d| d.m.next_deadline()).max().unwrap_or(0);
        self.now = self.now.max(dl) + 1;
        for i in 0..2 {
            self.feed(i, Input::Tick);
        }
        !(self.links[&(0, 1)].q.iter().any(|q| !q.is_empty()) || self.devs.iter().take(2).any(|d| d.flush_due))
    }

    /// The quiet phase of `quiet_progress`. Returns the steps taken.
    fn quiet(&mut self, cap: u64) -> u64 {
        let keys: Vec<(usize, usize)> = self.links.keys().cloned().collect();
        for k in keys {
            if k != (0, 1) {
                self.link_down(k, None);
            }
        }
        self.link_up((0, 1));
        let mut u = self.devs[0].host.rep.vector().clone();
        u.join(self.devs[1].host.rep.vector());
        let mut last = self.prefix(&u);
        let mut steps = 0u64;
        loop {
            // not_stuck: a quiescent connection has equal vectors and checksums.
            if self.quiescent() {
                let (a, b) = (&self.devs[0].host.rep, &self.devs[1].host.rep);
                if a.vector() != b.vector() || a.digest() != b.digest() {
                    self.fail(format!("quiescent with different vectors (not_stuck): {:?} vs {:?}", a.vector(), b.vector()));
                }
                return steps;
            }
            steps += 1;
            if steps > cap {
                self.fail(format!("quiet phase: no quiescence after {cap} steps"));
            }
            let roll = self.rng.below(100);
            let l = &self.links[&(0, 1)];
            let has = [!l.q[0].is_empty(), !l.q[1].is_empty()];
            if roll < 60 && (has[0] || has[1]) {
                let side = if has[0] && has[1] { self.rng.below(2) } else if has[0] { 0 } else { 1 };
                let l = self.links.get_mut(&(0, 1)).unwrap();
                let msg = l.q[side].pop_front().unwrap();
                let (to, from) = if side == 0 { (1, l.names[1].clone()) } else { (0, l.names[0].clone()) };
                self.feed(to, Input::Message { peer: from, msg });
            } else if roll < 80 {
                let i = self.rng.below(2);
                if self.devs[i].flush_due || self.rng.chance(30) {
                    self.devs[i].flush_due = false;
                    self.devs[i].host.flush();
                    self.feed(i, Input::Durable);
                }
            } else {
                let i = self.rng.below(2);
                let dl = self.devs[i].m.next_deadline().unwrap_or(self.now);
                self.now = self.now.max(dl) + self.rng.below(50) as u64;
                self.feed(i, Input::Tick);
            }
            // U stays an upper bound; the prefix of the measure never rises.
            for i in 0..2 {
                if !u.dominates(self.devs[i].host.rep.vector()) {
                    self.fail(format!("dev {i} learned something outside the connection (U)"));
                }
            }
            let now = self.prefix(&u);
            if now > last {
                self.fail(format!("the measure's prefix (c1, c2, c3) rose: {last:?} -> {now:?}"));
            }
            last = now;
        }
    }
}

#[derive(Default, Debug)]
struct PStats {
    runs: u64,
    quiet_steps_max: u64,
    quiet_steps_sum: u64,
    commits: u64,
    fulls_in: u64,
    listings_out: u64,
    unequal_at_start: u64,
}

fn run_progress(seed: u64, steps: u64, ps: &mut PStats) {
    let mut rng = Rng(seed ^ 0x9a9e);
    let n = 2 + rng.below(2);
    let mut w = World::new(seed, n);
    for _ in 0..steps {
        w.random_step();
    }
    if w.devs[0].host.rep.vector() != w.devs[1].host.rep.vector() {
        ps.unequal_at_start += 1;
    }
    let q = w.quiet(200_000);
    ps.runs += 1;
    ps.quiet_steps_max = ps.quiet_steps_max.max(q);
    ps.quiet_steps_sum += q;
    ps.commits += w.st.commits;
    ps.fulls_in += w.devs.iter().map(|d| d.m.stats().fulls_in).sum::<u64>();
    ps.listings_out += w.devs.iter().map(|d| d.m.stats().listings_out).sum::<u64>();
}

#[test]
fn quiet_connection_reaches_equal_vectors() {
    let seeds = env("PROGRESS_SEEDS", 200);
    let steps = env("PROGRESS_STEPS", 300);
    let mut ps = PStats::default();
    for seed in 0..seeds {
        run_progress(seed, steps, &mut ps);
    }
    eprintln!("{seeds} seeds × {steps} steps: {ps:?}");
    assert!(ps.commits > 0 && ps.fulls_in > 0 && ps.unequal_at_start > 0);
}

/// The stale-`Missing` branch of the proof (`deliver_dec`, data with a stale
/// listing or answer → `full_req`), reached on purpose: two listings of
/// device 0 cross (a `full_req` from device 1 — what it sends after a
/// `full_gone` — and another after a commit), so the answer to the first
/// want meets the second listing, which names a dot the want lacks:
/// `apply_full` says `Missing` and device 1 must ask again. Then the quiet
/// phase must still reach equal vectors (`quiet_progress`, `not_stuck`).
fn stale_missing(seed: u64) -> bool {
    let mut w = World::new(seed, 2);
    for _ in 0..3 {
        w.commit(0);
    }
    w.devs[0].host.flush();
    w.feed(0, Input::Durable);
    w.link_up((0, 1));
    // Hellos (and anything they trigger) first.
    while w.links[&(0, 1)].q.iter().any(|q| q.iter().any(|m| matches!(m, Msg::Hello { .. }))) {
        w.deliver_one();
    }
    // Everything in flight first: device 1 catches up by delta.
    while w.deliver_one() || w.flush_one() {}
    let to0 = w.links[&(0, 1)].names[0].clone();
    let req = |w: &mut World| w.feed(0, Input::Message { peer: to0.clone(), msg: Msg::FullReq {} });
    // Listing 1, a new dot, listing 2.
    // (The host flushes on its own; no `Durable` input, so no forward goes out in between.)
    w.commit(0);
    w.devs[0].host.flush();
    req(&mut w);
    w.commit(0);
    w.devs[0].host.flush();
    req(&mut w);
    // Device 1 takes both listings (wants for each go back), device 0 answers both.
    let fulls = |m: &Msg| matches!(m, Msg::Full { .. } | Msg::FullEnd { .. });
    while w.links[&(0, 1)].q[0].iter().any(fulls) {
        let m = w.links.get_mut(&(0, 1)).unwrap().q[0].pop_front().unwrap();
        let from = w.links[&(0, 1)].names[1].clone();
        w.feed(1, Input::Message { peer: from, msg: m });
    }
    while let Some(m) = w.links.get_mut(&(0, 1)).unwrap().q[1].pop_front() {
        w.feed(0, Input::Message { peer: to0.clone(), msg: m });
    }
    // The first answer meets the second listing: Missing, so a full_req goes back.
    let mut asked = false;
    for _ in 0..64 {
        let Some(m) = w.links.get_mut(&(0, 1)).unwrap().q[0].pop_front() else { break };
        let data = matches!(m, Msg::FullData { .. });
        let from = w.links[&(0, 1)].names[1].clone();
        w.feed(1, Input::Message { peer: from, msg: m });
        if data && w.links[&(0, 1)].q[1].iter().any(|m| matches!(m, Msg::FullReq { .. })) {
            asked = true;
            break;
        }
    }
    w.quiet(200_000);
    asked
}

#[test]
fn stale_missing_is_reached_and_recovered() {
    let hits = (0..40).filter(|&s| stale_missing(s)).count();
    eprintln!("stale Missing reached in {hits} of 40 scripted runs");
    assert!(hits > 0, "the stale answer never led to Missing → full_req");
}
