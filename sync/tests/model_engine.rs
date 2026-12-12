//! The real `Machine` against the Lean engine model (verify/SyncModel/Engine.lean,
//! EngineInv.lean, EngineProgress.lean).
//!
//! `core/tests/model_refinement.rs` ties `Replica` to `Store.lean`; this test
//! lifts that to the engine: 3–4 real machines over in-memory hosts (gated
//! replicas, a "disk" copy taken at each flush) talk through the network of
//! the model: per direction one FIFO queue, whole connections dropped at any
//! point (everything in flight lost, both ends get `PeerDown`), arbitrary
//! delays (a random queue is served next). Random events: commits (put /
//! delete of a few records, tiny tomb caps so horizons move and `NeedFull`
//! happens), deliveries, timer ticks, flushes answered late, connection drops
//! and reconnects, duplicate-id rotations. Deltas and listings are cut into
//! small pieces (`delta_bytes`), so the assembler is exercised.
//!
//! Checked at every step (the model's transitions and invariants):
//! - (a) `Step.refines`: every replica change goes through the host: a local
//!   commit, or `apply_delta` of a delta that is exactly `S.delta_for(for)` of
//!   some state `S` the sender was in (whole, unmixed; `S.H ≤ for` held when
//!   it was made: `NeedFull`), applied only when `for ≤` the receiver's vector
//!   (`Gap`); or `apply_full` of exactly some sender's `listing()` with fetched
//!   versions that are the real versions of their dots. Every replica keeps
//!   `Inv` of `Store.lean` (as `model_refinement.rs` checks it).
//! - (b) `Hon` (EngineInv.lean): a hello / ack never shows more than its
//!   sender has, and a non-empty checksum comes only with the sender's whole
//!   vector and is that state's checksum; a hello or ack never shows more
//!   than the sender's disk holds (its state at the last flush: Y5 as stated,
//!   VERIFY_FINDINGS A1: only fsynced dots, any device's), and an ack covers
//!   every delta and reconcile applied since the last one (Y5, machine part:
//!   it waits for the flush); nobody
//!   holds a device's own dots beyond its durable mark (the gate); no `Gap`,
//!   no repair, no `Diverged` (`no_gap`, `compare_quiet`, `no_diverged`).
//! - (c) progress (Y2): after the random phase writes stop and either every
//!   link comes up or only a line 0 – 1 – … (the ends never meet: Y3, which
//!   needs forwarding). The run must reach a state with nothing in flight and
//!   nothing due within `quiet_bound` steps (an explicit cap, not a proved
//!   bound: `EngineProgress.lean` proves `no_gap` and `quiet_equal`, not a
//!   step bound), and then all vectors and checksums are equal (`quiet_equal`).
//!
//! `ENGINE_SEEDS` (default 150) and `ENGINE_STEPS` (default 400) tune the run.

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
            let cfg = Config { role: if i == 0 { Role::Archive } else { Role::Cache }, delta_bytes: 200 + rng.below(400), stall_ms: 1 << 40, seed: seed ^ i as u64, ..Config::default() };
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

    /// Writes stop; every link comes up and stays up, or (`line`) only the
    /// links of a line 0 – 1 – … – n-1, so devices at the ends never meet
    /// (Y3: they converge through the chain, by forwarding). Run deliveries,
    /// timers and flushes until nothing is in flight or due. Returns the
    /// delivery and flush steps taken.
    fn quiet(&mut self, bound: u64, line: bool) -> u64 {
        let keys: Vec<(usize, usize)> = self.links.keys().cloned().collect();
        for k in keys {
            if line && k.1 != k.0 + 1 {
                self.link_down(k, None);
            } else {
                self.link_up(k);
            }
        }
        let mut steps = 0u64;
        let mut idle = 0;
        while idle < 3 {
            let mut busy = false;
            while self.deliver_one() || self.flush_one() {
                busy = true;
                steps += 1;
                if steps > bound {
                    self.fail(format!("quiet phase: more than {bound} steps (progress bound)"));
                }
            }
            // Timers: forwards after their jitter.
            self.now += 400;
            for i in 0..self.devs.len() {
                self.feed(i, Input::Tick);
            }
            let pending = self.links.values().any(|l| l.q.iter().any(|q| !q.is_empty())) || self.devs.iter().any(|d| d.flush_due);
            idle = if busy || pending { 0 } else { idle + 1 };
        }
        steps
    }

    fn converged(&self) {
        let v0 = self.devs[0].host.rep.vector();
        for (k, d) in self.devs.iter().enumerate() {
            if d.host.rep.vector() != v0 || d.host.rep.digest() != self.devs[0].host.rep.digest() {
                self.fail(format!("not converged after the quiet phase: dev {k} {:?} vs {:?}", d.host.rep.vector(), v0));
            }
        }
    }
}

/// A cap on the quiet phase (deliveries and flushes), from the argument in
/// `verify/notes/engine.md` (Y2); exceeding it fails the run.
fn quiet_bound(w: &World) -> u64 {
    let n = w.devs.len() as u64;
    // Join of every vector: what the quiet phase can still move.
    let mut top = VClock::new();
    for d in &w.devs {
        top.join(d.host.rep.vector());
    }
    let t: u64 = top.iter().map(|(_, &x)| x).sum();
    let in_flight: u64 = w.links.values().map(|l| (l.q[0].len() + l.q[1].len()) as u64).sum();
    // Per ordered pair: a hello each way to start, then per unit of the join
    // at most one delta, its ack and one forward, plus a full reconcile
    // (listing, want, data, ack) per horizon move, and one flush per device.
    in_flight + n + n * (n - 1) * (8 * (t + 1) + 8)
}

fn run(seed: u64, steps: u64, st: &mut Stats) {
    let mut rng = Rng(seed);
    let n = 3 + rng.below(2);
    let mut w = World::new(seed, n);
    for _ in 0..steps {
        w.random_step();
    }
    w.st.deltas_in = w.devs.iter().map(|d| d.m.stats().deltas_in).sum();
    w.st.fulls_in = w.devs.iter().map(|d| d.m.stats().fulls_in).sum();
    w.st.listings_out = w.devs.iter().map(|d| d.m.stats().listings_out).sum();
    let bound = quiet_bound(&w);
    let line = rng.chance(50);
    let q = w.quiet(bound, line);
    w.quiet_steps = q;
    w.converged();
    st.commits += w.st.commits;
    st.deliveries += w.st.deliveries;
    st.drops += w.st.drops;
    st.rotations += w.st.rotations;
    st.deltas_in += w.devs.iter().map(|d| d.m.stats().deltas_in).sum::<u64>();
    st.fulls_in += w.devs.iter().map(|d| d.m.stats().fulls_in).sum::<u64>();
    st.listings_out += w.devs.iter().map(|d| d.m.stats().listings_out).sum::<u64>();
    st.quiet_max = st.quiet_max.max(q);
    st.quiet_bound_max = st.quiet_bound_max.max(bound);
}

#[test]
fn machine_refines_the_lean_engine_model() {
    let seeds = env("ENGINE_SEEDS", 150);
    let steps = env("ENGINE_STEPS", 400);
    let mut st = Stats::default();
    for seed in 0..seeds {
        run(seed, steps, &mut st);
    }
    eprintln!("{seeds} seeds × {steps} steps: {st:?}");
    assert!(st.commits > 0 && st.deltas_in > 0 && st.fulls_in > 0 && st.drops > 0 && st.rotations > 0);
}

/// Y5 as stated ("no ack before the delta is durable"), now true
/// (VERIFY_FINDINGS A1): the receiver applies the delta, asks for a flush
/// and sends no ack until the flush is done; then the ack (to every peer,
/// F1) claims only what its "disk" (its state at the last flush) holds.
/// (Before: the ack went out in the call that applied the delta, before any
/// flush, as the desktop store's journal `write` without fsync.)
#[test]
fn ack_waits_until_the_delta_is_durable() {
    let mut w = World::new(7, 2);
    w.commit(0);
    w.devs[0].host.flush();
    w.link_up((0, 1));
    // Deliver until device 1 applied the delta (it then wants a flush).
    let has = |w: &World| w.devs[1].host.rep.vector().covers(&Dot::new("d0", 1));
    for _ in 0..50 {
        if has(&w) {
            break;
        }
        if !w.deliver_one() {
            w.now += 400;
            w.feed(0, Input::Tick);
            w.feed(1, Input::Tick);
        }
    }
    assert!(has(&w), "device 1 applied the delta");
    let ack = |w: &World| w.links[&(0, 1)].q[1].iter().find_map(|m| match m {
        Msg::Ack { v, .. } if v.covers(&Dot::new("d0", 1)) => Some(v.clone()),
        _ => None,
    });
    assert!(w.devs[1].flush_due, "it asked for a flush");
    assert_eq!(ack(&w), None, "no ack of the delta before it is durable");
    assert!(!w.devs[1].host.disk.vector().covers(&Dot::new("d0", 1)));
    assert!(w.flush_one());
    let v = ack(&w).expect("the ack, once flushed");
    assert!(w.devs[1].host.disk.vector().dominates(&v), "the ack claims only what the disk holds");
}
