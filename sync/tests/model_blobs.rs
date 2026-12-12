//! The real `Machine` against the Lean model of the blob layer
//! (verify/SyncModel/Blobs.lean, BlobsTunnel.lean; notes in
//! verify/notes/blobs.md).
//!
//! Devices (1–2 archives, the rest caches) run real machines over an
//! in-memory host (a real `Replica`, files in a map, the host's check = "the
//! bytes are those of the item's file key") and a transport that keeps
//! order per direction, refuses chunks when a small window is full, drops
//! whole links and flips paths. Random events are the model's: items added
//! with an original, edits, deletes, user requests, files damaged on their
//! way to disk, locked folders opened and closed (`Unknown` checks,
//! `Recheck`), crashes (a machine restarted from its saved `SyncState`;
//! files survive), cache evictions through `may_evict`, damage at rest on
//! caches while an archive has an intact copy, role changes (archive ↔
//! cache), and the same address-only item filled on two devices with two
//! file keys (the later fill wins the merge). Not: damage at rest on
//! archives, lost devices: the cases outside the model's F1 (`BlobsCex.lean`).
//! The deterministic tests at the end replay the model's counterexamples
//! (`cex_role_switch`, `cex_other_key`, `BlobsTunnel.cex_f4`) and show the
//! fixes hold (VERIFY_FINDINGS A6, A11, A12, D10).
//!
//! The model state is read off machine + host after every input and checked,
//! in the key-bound form proved in `BlobsKey.lean`:
//!
//! - F1 `Inv.pend` / `KInv`: every verified `blob_have` for an original in
//!   flight from an archive is from a device that holds an intact copy under
//!   the key it names, or that key already lost the merge;
//! - `KInv` for `SyncState.acks`: for every (id, who, key) a device holds,
//!   the device `who` holds an intact copy under that key, or the key lost
//!   (so `may_evict` is safe: `keyed_evict_safe`, also checked at each
//!   eviction with the evicting cache's own key);
//! - `keyed_no_loss`: every original ever added has an intact copy under its
//!   winning key (the largest filled) somewhere;
//! - F2 `f2_records` / `f2_originals`: when a cache's `local_only()` is
//!   empty, every version of its live item records is covered by an
//!   archive's vector and every original added there is intact (under the
//!   key it added, or that key lost) on another device that is an archive or
//!   vouched for it; and (A13) when its `local_writes` is 0, every dot it
//!   wrote under any of its ids (deletes, any record) is covered by an
//!   archive's vector (`local_only_ms = 0`: recomputed in the same call);
//! - F4 `f4_emit`: every chunk of an original handed to the transport on a
//!   tunnel satisfies `serve_ok` with the local-only set and role of that
//!   call. Chunks of a stream the same call ended with `BlobNone "tunnel"`
//!   are the finding of `BlobsTunnel.cex_f4`: counted, not failed.
//!
//! Hearsay: 4–6 devices, at least two
//! caches; in two seeds of three they take turns being on (a "rota"), so
//! acknowledgements and the archives' vector reach a cache second-hand
//! (`who_has` / `held_by`, also across two caches). `Inv.acked` covers what was
//! heard too, the vectors a device holds are on devices that were archives,
//! F2 holds for the shown set (hearsay included), `may_evict` is true only
//! on a direct acknowledgement, and after the quiet phase no cache has an
//! original an archive holds left only-here by direct word (`progress`).
//!
//! `MODEL_BLOB_SEEDS` (default 20), `MODEL_BLOB_STEPS` (default 2000).

mod hearsay_common;

use gleanash_core::{Applied, Delta, Dot, Listing, Op, Record, Replica, VClock};
use gleanash_sync::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
}

fn h64(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// Tunnel limit for originals (bytes); originals are 1 B – 60 KiB, so about
/// a third of them are over it.
const LIMIT: u64 = 40 * 1024;
const CHUNK: usize = 8 * 1024;
const WINDOW: usize = 24 * 1024;

type BKey = (String, bool);
static FEEDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The bytes of a blob sealed under file key `key` (the model's "copy under k").
fn blob_bytes(id: &str, original: bool, key: u64) -> std::rc::Rc<Vec<u8>> {
    thread_local! {
        static MEMO: std::cell::RefCell<BTreeMap<(String, bool, u64), std::rc::Rc<Vec<u8>>>> = Default::default();
    }
    MEMO.with(|m| {
        m.borrow_mut()
            .entry((id.to_string(), original, key))
            .or_insert_with(|| {
                let h = h64(id) ^ if original { 0xabc } else { 0x123 } ^ key.wrapping_mul(0x9e37);
                let len = if original { 1 + (h64(id) % (60 * 1024)) as usize } else { 100 + (h % 2000) as usize };
                std::rc::Rc::new((0..len).map(|i| ((h >> (i % 7)) as u8).wrapping_add((i / 3) as u8)).collect())
            })
            .clone()
    })
}

/// The file key a record names: the largest `k=<n>` of its versions (the
/// merge: the fill with the latest stamp wins, `Merge.shown_is_latest`).
fn key_of(r: &Record) -> Option<u64> {
    r.vers.iter().filter_map(|x| x.v.split('|').find_map(|p| p.strip_prefix("k=")).and_then(|k| k.parse().ok())).max()
}

/// The file key a version names (`k=<n>`).
fn ver_key(v: &str) -> Option<u64> {
    v.split('|').find_map(|p| p.strip_prefix("k=")).and_then(|k| k.parse().ok())
}

/// The identity of file key `k` as acknowledgements carry it.
fn fk_id(k: u64) -> String {
    format!("k{k}")
}

fn locked(id: &str) -> bool {
    h64(id) % 4 == 0
}

struct TestHost {
    rep: Replica,
    disk: Replica,
    blobs: BTreeMap<BKey, Vec<u8>>,
    partial: BTreeMap<BKey, Vec<u8>>,
    base: String,
    rotations: u32,
    opened: bool,
    /// Flushes are carried out at once (else they wait for `flush_now`).
    auto_flush: bool,
}

impl TestHost {
    fn new(dev: &str) -> TestHost {
        let mut rep = Replica::new("lib", dev);
        rep.set_gated(true);
        TestHost { disk: rep.clone(), rep, blobs: BTreeMap::new(), partial: BTreeMap::new(), base: dev.into(), rotations: 0, opened: true, auto_flush: true }
    }
    fn flush(&mut self) {
        let c = self.rep.counter();
        self.rep.mark_durable(c);
        self.disk = self.rep.clone();
    }
    fn key(&self, id: &str) -> Option<u64> {
        self.rep.record(id).filter(|r| r.is_live()).and_then(key_of)
    }
    /// The host's check: open the bytes with the item's file key; with
    /// `Good`, that key's identity.
    fn verdict(&self, id: &str, original: bool, bytes: &[u8]) -> (Verdict, String) {
        let Some(k) = self.key(id) else { return (Verdict::Unknown, String::new()) };
        if locked(id) && !self.opened {
            return (Verdict::Unknown, String::new());
        }
        if bytes == &blob_bytes(id, original, k)[..] {
            (Verdict::Good, fk_id(k))
        } else {
            (Verdict::Bad, String::new())
        }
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
        self.rep.delta_for(peer).map_err(ce)
    }
    /// Journaled before the ack (the store does, Y5): applied = durable.
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
        let a = self.rep.apply_delta(d).map_err(ce)?;
        self.disk = self.rep.clone();
        Ok(a)
    }
    fn listing(&self) -> Result<Listing, HostError> {
        self.rep.listing().map_err(ce)
    }
    fn full_wants(&self, l: &Listing) -> Vec<Dot> {
        self.rep.full_wants(l)
    }
    fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, HostError> {
        self.rep.fetch(dots).map_err(ce)
    }
    fn apply_full(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        let a = self.rep.apply_full(l, fetched).map_err(ce)?;
        self.disk = self.rep.clone();
        Ok(a)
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
    fn items(&self, f: &mut dyn FnMut(&Record)) {
        for r in self.rep.records() {
            if r.kind == "i" && r.is_live() {
                f(r);
            }
        }
    }
    fn has_blob(&self, id: &str, kind: BlobKind) -> bool {
        self.blobs.contains_key(&(id.to_string(), kind == BlobKind::Original))
    }
    fn held_originals(&self) -> Vec<String> {
        self.blobs.keys().filter(|k| k.1).map(|k| k.0.clone()).collect()
    }
    fn blob_len(&self, id: &str, kind: BlobKind) -> Option<u64> {
        self.blobs.get(&(id.to_string(), kind == BlobKind::Original)).map(|b| b.len() as u64)
    }
    fn blob_partial(&self, id: &str, kind: BlobKind) -> u64 {
        self.partial.get(&(id.to_string(), kind == BlobKind::Original)).map_or(0, |b| b.len() as u64)
    }
    fn file_key(&self, id: &str) -> Option<String> {
        // As the web host: empty when the record cannot be read here.
        Some(if locked(id) && !self.opened { String::new() } else { self.key(id).map(fk_id).unwrap_or_default() })
    }
    fn missing_blobs(&self, kind: BlobKind) -> Vec<String> {
        let o = kind == BlobKind::Original;
        self.rep.records().filter(|r| r.kind == "i" && r.is_live() && key_of(r).is_some()).filter(|r| !self.blobs.contains_key(&(r.id.clone(), o))).map(|r| r.id.clone()).collect()
    }
}

enum Item {
    /// A message, and whether its sender was an archive when it sent it.
    Msg(Msg, bool),
    Chunk { stream: u32, offset: u64, data: Vec<u8> },
}

struct Link {
    up: bool,
    path: Path,
    down_until: u64,
    /// a→b, b→a.
    q: [VecDeque<(u64, Item)>; 2],
    bytes: [usize; 2],
    names: [String; 2],
    /// Sender side: stream → (id, original, total).
    streams: [BTreeMap<u32, (String, bool, u64)>; 2],
    /// The requester's last `user` flag per blob, by direction of the want.
    user: [BTreeMap<BKey, bool>; 2],
}

struct Dev {
    host: TestHost,
    m: Machine,
    cfg: Config,
    role: Role,
    state: Option<String>,
    gen: u32,
    life: u32,
    /// Originals added here (the model's `added`), with the key they were added under.
    created: BTreeMap<String, u64>,
    /// The dot of each fill made here (a crash may lose it).
    fills: BTreeMap<(String, u64), Dot>,
    /// Local-only set at the start of the current call.
    lo_before: BTreeSet<String>,
    /// `BlobNone "tunnel"` sent in the current call, (peer, id).
    stopped: BTreeSet<(String, String)>,
    pending_flush: bool,
}

#[derive(Default, Debug, Clone)]
struct Stats {
    items: u64,
    blobs_done: u64,
    verified_haves: u64,
    unverified_haves: u64,
    evictions: u64,
    corrupt_arrivals: u64,
    corrupt_at_rest: u64,
    crashes: u64,
    tunnel_original_chunks: u64,
    refused: u64,
    f2_checks: u64,
    acked_checks: u64,
    known_f4: u64,
    role_switches: u64,
    second_keys: u64,
    writes_checks: u64,
    /// Rota slots (a new set of devices on).
    slots: u64,
    /// Hearsay entries (acknowledgements and vectors) checked true.
    hearsay_checks: u64,
    /// Caches whose end state had nothing only-here by direct word.
    direct_empty: u64,
}

struct World {
    seed: u64,
    rng: Rng,
    now: u64,
    devs: Vec<Dev>,
    links: BTreeMap<(usize, usize), Link>,
    next_item: u64,
    nonce: u64,
    stats: Stats,
    /// Host checks in flight: (due, device, life, id, original).
    checks: Vec<(u64, usize, u32, String, bool)>,
    /// Blob reads in flight: (due, device, life, answer).
    reads: Vec<(u64, usize, u32, Input)>,
    /// `intact_k` answers since the last write of that copy.
    held: std::cell::RefCell<std::collections::HashMap<(usize, String, u64), bool>>,
    /// Devices that were an archive at some point (their records stay).
    was_archive: BTreeSet<usize>,
    /// Every original ever added, with every key it was filled with.
    added: BTreeMap<String, BTreeSet<u64>>,
    /// One file key per item in the random runs.
    key: u64,
    /// The dot of every fill (see `erased`).
    fill_dot: BTreeMap<String, BTreeMap<u64, Dot>>,
    /// Check the model's invariants after every input (off in the counterexamples).
    checking: bool,
    /// Devices that are on now; a link comes up only between two that are.
    /// In a "rota" run they take turns, so acknowledgements travel by
    /// hearsay.
    online: Vec<bool>,
    rota: bool,
    slot_end: u64,
    track: hearsay_common::Tracker,
}

fn peer_name(i: usize, gen: u32) -> String {
    format!("p{i}g{gen}")
}

fn base_cfg(role: Role, seed: u64) -> Config {
    Config {
        role,
        tunnel_original_limit: LIMIT,
        chunk: CHUNK,
        retry_ms: 1500,
        retry_max_ms: 12_000,
        stall_ms: 8_000,
        local_only_ms: 0,
        seed,
        ..Config::default()
    }
}

impl World {
    fn new(seed: u64, roles: &[Role]) -> World {
        let rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 0x51);
        let mut devs = vec![];
        for (i, &role) in roles.iter().enumerate() {
            let host = TestHost::new(&format!("d{i}"));
            let cfg = base_cfg(role, seed ^ i as u64);
            let m = Machine::new(cfg.clone(), &host, None);
            devs.push(Dev { host, m, cfg, role, state: None, gen: 0, life: 0, created: BTreeMap::new(), fills: BTreeMap::new(), lo_before: BTreeSet::new(), stopped: BTreeSet::new(), pending_flush: false });
        }
        let mut links = BTreeMap::new();
        for a in 0..roles.len() {
            for b in a + 1..roles.len() {
                links.insert((a, b), Link { up: false, path: Path::Direct, down_until: 0, q: [VecDeque::new(), VecDeque::new()], bytes: [0, 0], names: [String::new(), String::new()], streams: [BTreeMap::new(), BTreeMap::new()], user: [BTreeMap::new(), BTreeMap::new()] });
            }
        }
        World { seed, rng, now: 1000, devs, links, next_item: 0, nonce: 0, stats: Stats::default(), checks: vec![], reads: vec![], held: Default::default(), was_archive: (0..roles.len()).filter(|&i| roles[i] == Role::Archive).collect(), added: BTreeMap::new(), key: 1, fill_dot: BTreeMap::new(), checking: std::env::var("MODEL_BLOB_NOCHECK").is_err(), online: vec![true; roles.len()], rota: false, slot_end: 0, track: hearsay_common::Tracker::new(roles.len()) }
    }

    fn fail(&self, what: String) -> ! {
        panic!("seed {} t={}: {what}\nstats {:?}", self.seed, self.now, self.stats);
    }

    /// The winning key of an item: the largest key filled and not erased (see `erased`). The model
    /// (BlobsKey.lean) has fills and no deletes: its `filled` only grows and the winner is its
    /// largest. A user delete is outside the model; the harness keeps the model's rule for every fill
    /// a delete has not erased. When every fill is erased nothing is owed (`all_erased`; the files of
    /// a dead record are kept by the 30-day rule, not by this invariant), and the largest key
    /// filled stays the answer, as before.
    fn max_key(&self, id: &str) -> u64 {
        let keys = self.added.get(id);
        keys.and_then(|s| s.iter().rev().find(|k| !self.erased(id, **k)).copied()).or_else(|| keys.and_then(|s| s.iter().max().copied())).unwrap_or(self.key)
    }
    /// The fill with key `k` was erased by a delete: some device's *durable* state has seen the fill
    /// (its vector covers the fill's dot) and no longer names `k`. Only a delete does that: an edit
    /// carries the key of the version it replaces (`random_step`), and a version it does not
    /// replace stays beside it. Durable state, so that a crash that undoes a delete not yet
    /// durable cannot bring the fill back after it was written off.
    fn erased(&self, id: &str, k: u64) -> bool {
        let Some(dot) = self.fill_dot.get(id).and_then(|m| m.get(&k)) else { return false };
        self.devs.iter().any(|d| d.host.disk.vector().covers(dot) && !d.host.disk.record(id).is_some_and(|r| r.vers.iter().any(|x| ver_key(&x.v) == Some(k))))
    }
    fn all_erased(&self, id: &str) -> bool {
        self.added.get(id).is_some_and(|s| !s.is_empty() && s.iter().all(|k| self.erased(id, *k)))
    }
    /// Device `j` holds an intact copy of the original under key `k`
    /// (memoized: every write of an original here calls `touch`).
    fn intact_k(&self, j: usize, id: &str, k: u64) -> bool {
        let key = (j, id.to_string(), k);
        if let Some(&r) = self.held.borrow().get(&key) {
            return r;
        }
        let r = self.devs[j].host.blobs.get(&(id.to_string(), true)).is_some_and(|b| b[..] == blob_bytes(id, true, k)[..]);
        self.held.borrow_mut().insert(key, r);
        r
    }
    /// The original of `id` on device `j` is about to change.
    fn touch(&self, j: usize, id: &str) {
        self.held.borrow_mut().retain(|(a, b, _), _| !(*a == j && b == id));
    }
    /// ... under the winning key.
    fn intact(&self, j: usize, id: &str) -> bool {
        self.intact_k(j, id, self.max_key(id))
    }
    /// `k` is not the winning key any more: it lost the merge to a larger key, or its fill was erased.
    fn lost(&self, id: &str, k: u64) -> bool {
        k < self.max_key(id) || self.erased(id, k)
    }

    /// An archive other than `b` holds an intact copy under the winning key, and that fill cannot
    /// vanish: a fill made on that archive itself counts once its record is durable. `crash` drops a
    /// fill whose commit was not durable ("nobody saw it: the gate; it was never added"), so before
    /// that it is not yet a fill the model has, and damage at rest on the only other copy would be
    /// damage with no intact copy left (seed 40 at 300 seeds).
    fn safe_elsewhere(&self, b: usize, id: &str) -> bool {
        (0..self.devs.len()).any(|a| a != b && self.devs[a].role == Role::Archive && self.intact(a, id) && self.fill_durable(a, id))
    }
    fn fill_durable(&self, a: usize, id: &str) -> bool {
        let d = &self.devs[a];
        match d.created.get(id).filter(|k| **k == self.max_key(id)).and_then(|k| d.fills.get(&(id.to_string(), *k))) {
            Some(dot) => d.host.disk.vector().covers(dot),
            None => true,
        }
    }

    /// The device an acknowledgement's `who` names (`d:<device id>`; ids
    /// rotate as `d<i>r<n>`).
    fn who_dev(&self, who: &str) -> Option<usize> {
        let dev = who.strip_prefix("d:")?;
        (0..self.devs.len()).find(|&j| dev == self.devs[j].host.base || dev.strip_prefix(&self.devs[j].host.base).is_some_and(|r| r.starts_with('r')))
    }

    fn key_of_fk(fk: &str) -> Option<u64> {
        fk.strip_prefix('k').and_then(|k| k.parse().ok())
    }

    /// The model's invariants, read off the machines and hosts.
    fn check(&mut self, at: &str, dev: usize) {
        if !self.checking {
            return;
        }
        let n = self.devs.len();
        // Inv.pend
        for (&(a, b), l) in &self.links {
            for (side, from) in [(0usize, a), (1usize, b)] {
                let _ = b;
                for (_, it) in &l.q[side] {
                    if let Item::Msg(Msg::BlobHave { id, kind: BlobKind::Original, verified: true, fk }, true) = it {
                        let Some(k) = Self::key_of_fk(fk) else { self.fail(format!("{at}: verified have for {id} without a key")) };
                        if !self.intact_k(from, id, k) && !self.lost(id, k) {
                            self.fail(format!("{at}: verified have for {id} (key {k}) in flight from archive {from}, whose copy under that key is not intact"));
                        }
                    }
                }
            }
        }
        // Inv.acked, for what a device was told by an archive and for what
        // other devices passed on (`heard.acks`: hearsay is as true as the
        // archive's own word, the passing devices being honest).
        for b in 0..n {
            let st = self.devs[b].m.state();
            // (Hearsay changes only in the device that took an input.)
            let heard = if b == dev { Some(&st.heard.acks) } else { None };
            let hearsay = heard.map_or(0, |h| h.values().map(|m| m.len()).sum::<usize>());
            let acks: Vec<(String, String, String)> = st.acks.iter().chain(heard.into_iter().flatten()).flat_map(|(id, m)| m.iter().map(move |(w, k)| (id.clone(), w.clone(), k.clone()))).collect();
            self.stats.hearsay_checks += hearsay as u64;
            for (id, who, fk) in acks {
                self.stats.acked_checks += 1;
                let (Some(j), Some(k)) = (self.who_dev(&who), Self::key_of_fk(&fk)) else { self.fail(format!("{at}: dev {b}: acknowledgement of {id} by {who} for {fk}")) };
                if j == b || !(self.intact_k(j, &id, k) || self.lost(&id, k)) {
                    self.fail(format!("{at}: dev {b} has {id} acknowledged by dev {j} for key {k}; that device holds no intact copy under it and the key has not lost"));
                }
            }
        }
        // What other devices passed on about the archives' vector is on
        // devices that were archives (F2 for records: a version shown as on an
        // archive is on one; a device's own `safe_v` too).
        {
            let b = dev;
            let st = self.devs[b].m.state();
            let mut have = VClock::new();
            for a in (0..n).filter(|a| self.was_archive.contains(a)) {
                have.join(self.devs[a].host.rep.vector());
            }
            for (src, v) in [("safe_v", &st.safe_v), ("heard.v", &st.heard.v)] {
                if !have.dominates(v) {
                    self.fail(format!("{at}: dev {b}: {src} {v:?} is beyond what the archives have: {have:?}"));
                }
            }
            self.stats.hearsay_checks += 1;
        }
        // keyed_no_loss
        for id in self.added.keys() {
            if !self.all_erased(id) && !(0..n).any(|j| self.intact(j, id)) {
                let dbg: Vec<String> = (0..n).map(|j| format!("dev{j} role={:?} key={:?} blob={:?} created={:?}", self.devs[j].role, self.devs[j].host.key(id), self.devs[j].host.blobs.get(&(id.clone(), true)).map(|b| (1..40).find(|k| b[..] == blob_bytes(id, true, *k)[..])), self.devs[j].created.get(id))).collect();
                self.fail(format!("{at}: no intact copy of {id} under its winning key anywhere; added {:?} {dbg:#?}", self.added.get(id)));
            }
        }
        // F2 on caches whose local-only set is empty
        for d in 0..n {
            if self.devs[d].role != Role::Cache || !self.devs[d].m.local_only().is_empty() {
                continue;
            }
            self.stats.f2_checks += 1;
            for r in self.devs[d].host.rep.records().filter(|r| r.kind == "i" && r.is_live()) {
                for x in &r.vers {
                    // (Records are never dropped: a former archive still has them.)
                    if !(0..n).any(|a| self.was_archive.contains(&a) && self.devs[a].host.rep.vector().covers(&x.dot)) {
                        self.fail(format!("{at}: dev {d} shows nothing local-only, but version {} of {} is on no archive", x.dot, r.id));
                    }
                }
                if let Some(&k) = self.devs[d].created.get(&r.id) {
                    let kept = self.lost(&r.id, k) || (0..n).any(|j| j != d && (self.devs[j].role == Role::Archive || self.devs[j].m.state().vouched.contains(&r.id)) && self.intact_k(j, &r.id, k));
                    if !kept {
                        let dbg: Vec<String> = (0..n).map(|j| format!("dev{j} role={:?} vouched={} intact_k={} key={:?} acks={:?}", self.devs[j].role, self.devs[j].m.state().vouched.contains(&r.id), self.intact_k(j, &r.id, k), self.devs[j].host.key(&r.id), self.devs[j].m.state().acks.get(&r.id))).collect();
                        self.fail(format!("{at}: dev {d} shows nothing local-only, but its original {} (key {k}) is intact on no archive; max {} {dbg:#?}", r.id, self.max_key(&r.id)));
                    }
                }
            }
        }
        // A13: no local writes shown means every own dot (any record, deletes
        // too, under every id this device had) is on an archive.
        for d in 0..n {
            if self.devs[d].role != Role::Cache || self.devs[d].m.local_writes() != 0 {
                continue;
            }
            self.stats.writes_checks += 1;
            for dev in self.devs[d].m.state().mine.clone() {
                let have = if dev == self.devs[d].host.rep.device() { self.devs[d].host.rep.counter() } else { self.devs[d].host.rep.vector().get(&dev) };
                let on = (0..n).filter(|&a| self.was_archive.contains(&a)).map(|a| self.devs[a].host.rep.vector().get(&dev)).max().unwrap_or(0);
                if on < have {
                    self.fail(format!("{at}: dev {d} shows no local writes, but its dots {dev}:{}..{have} are on no archive", on + 1));
                }
            }
        }
    }

    fn feed(&mut self, i: usize, input: Input) {
        FEEDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut q = VecDeque::from([input]);
        while let Some(inp) = q.pop_front() {
            let now = self.now;
            let d = &mut self.devs[i];
            d.lo_before = d.m.local_only_direct().clone();
            d.stopped.clear();
            let what = label(&inp);
            let acts = d.m.handle(&mut d.host, now, inp);
            let mut refused: BTreeSet<String> = BTreeSet::new();
            let before = q.len();
            for a in acts {
                self.act(i, a, &mut q, &mut refused);
            }
            {
                let h = &self.devs[i].host.rep;
                self.track.observe(i, &self.devs[i].m, &|id| h.record(id).map(|r| r.vers.iter().map(|x| x.dot.clone()).collect()).unwrap_or_default());
            }
            let added: Vec<Input> = q.drain(before..).collect();
            let (refusals, rest): (Vec<Input>, Vec<Input>) = added.into_iter().partition(|x| matches!(x, Input::BlobRefused { .. }));
            for x in refusals.into_iter().rev() {
                q.push_front(x);
            }
            q.extend(rest);
            self.check(&format!("dev {i} after {what}"), i);
        }
    }

    fn link_of(&self, i: usize, peer: &str) -> Option<((usize, usize), usize)> {
        self.links.iter().find(|(&(a, b), l)| l.up && ((a == i && l.names[0] == peer) || (b == i && l.names[1] == peer))).map(|(&k, _)| (k, if k.0 == i { 0 } else { 1 }))
    }

    fn act(&mut self, i: usize, a: Action, q: &mut VecDeque<Input>, refused: &mut BTreeSet<String>) {
        match a {
            Action::Send { peer, msg } => {
                let Some((lk, side)) = self.link_of(i, &peer) else { return };
                let archive = self.devs[i].m.config().role == Role::Archive;
                let l = self.links.get_mut(&lk).unwrap();
                match &msg {
                    Msg::BlobStart { id, kind, stream, total, .. } => {
                        l.streams[side].insert(*stream, (id.clone(), *kind == BlobKind::Original, *total));
                    }
                    Msg::BlobWant { id, kind, user, .. } => {
                        l.user[side].insert((id.clone(), *kind == BlobKind::Original), *user);
                    }
                    Msg::BlobNone { id, reason, .. } if reason == "tunnel" => {
                        self.devs[i].stopped.insert((peer.clone(), id.clone()));
                    }
                    Msg::BlobHave { verified, .. } => {
                        if *verified {
                            self.stats.verified_haves += 1;
                        } else {
                            self.stats.unverified_haves += 1;
                        }
                    }
                    _ => {}
                }
                let l = self.links.get_mut(&lk).unwrap();
                // A round trip through serde, as on the wire.
                let msg: Msg = serde_json::from_str(&serde_json::to_string(&msg).unwrap()).unwrap();
                l.q[side].push_back((self.now + 1 + self.rng.below(20), Item::Msg(msg, archive)));
            }
            Action::SendBlob { peer, stream, offset, data } => {
                if refused.contains(&peer) {
                    self.stats.refused += 1;
                    q.push_back(Input::BlobRefused { peer, stream, offset, data });
                    return;
                }
                let Some((lk, side)) = self.link_of(i, &peer) else { return };
                let role = self.devs[i].m.config().role;
                let l = self.links.get_mut(&lk).unwrap();
                if l.bytes[side] > 0 && l.bytes[side] + data.len() > WINDOW {
                    refused.insert(peer.clone());
                    self.stats.refused += 1;
                    q.push_back(Input::BlobRefused { peer, stream, offset, data });
                    return;
                }
                // F4: serve_ok with this call's local-only set and role.
                if l.path == Path::Tunnel {
                    if let Some((id, true, total)) = l.streams[side].get(&stream).cloned() {
                        self.stats.tunnel_original_chunks += 1;
                        let user = l.user[1 - side].get(&(id.clone(), true)).copied().unwrap_or(false);
                        let lo = &self.devs[i].lo_before;
                        let ok = user || (total <= LIMIT && lo.contains(&id) && role == Role::Cache);
                        if !ok {
                            if self.devs[i].stopped.contains(&(peer.clone(), id.clone())) {
                                self.stats.known_f4 += 1;
                            } else {
                                self.fail(format!("F4: dev {i} hands over a chunk of original {id} ({total} B, user {user}, local-only {}) on a tunnel", lo.contains(&id)));
                            }
                        }
                    }
                }
                let l = self.links.get_mut(&lk).unwrap();
                l.bytes[side] += data.len();
                l.q[side].push_back((self.now + 1 + self.rng.below(10), Item::Chunk { stream, offset, data }));
            }
            Action::ReadBlob { peer, stream, id, kind, offset, len } => {
                let k = (id, kind == BlobKind::Original);
                let data = match self.devs[i].host.blobs.get(&k) {
                    Some(b) if (offset as usize) < b.len() => Ok(b[offset as usize..(offset as usize + len).min(b.len())].to_vec()),
                    _ => Err("missing".to_string()),
                };
                // Asynchronous, as on both hosts (a thread, OPFS).
                let due = self.reads.iter().filter(|r| r.1 == i).map(|r| r.0).max().unwrap_or(0).max(self.now + self.rng.below(15));
                let life = self.devs[i].life;
                self.reads.push((due, i, life, Input::BlobRead { peer, stream, offset, data }));
            }
            Action::WriteBlob { id, kind, offset, data, .. } => {
                let k = (id.clone(), kind == BlobKind::Original);
                let p = self.devs[i].host.partial.entry(k).or_default();
                if p.len() as u64 != offset {
                    q.push_back(Input::BlobWriteFailed { id, kind, error: "offset".into() });
                } else {
                    p.extend_from_slice(&data);
                }
            }
            Action::FinishBlob { id, kind, total } => {
                let k = (id.clone(), kind == BlobKind::Original);
                let mut p = self.devs[i].host.partial.remove(&k).unwrap_or_default();
                if p.len() as u64 != total {
                    q.push_back(Input::BlobStored { id, kind, result: Err("short".into()), verdict: Verdict::Unknown, fk: String::new() });
                    return;
                }
                if self.rng.chance(0.05) && !p.is_empty() {
                    let at = self.rng.below(p.len() as u64) as usize;
                    p[at] ^= 0x5a;
                    self.stats.corrupt_arrivals += 1;
                }
                let (verdict, fk) = self.devs[i].host.verdict(&id, k.1, &p);
                if verdict != Verdict::Bad {
                    self.touch(i, &id);
                    self.devs[i].host.blobs.insert(k, p);
                }
                self.stats.blobs_done += 1;
                q.push_back(Input::BlobStored { id, kind, result: Ok(()), verdict, fk });
            }
            Action::AbortBlob { id, kind } => {
                self.devs[i].host.partial.remove(&(id, kind == BlobKind::Original));
            }
            Action::VerifyBlob { id, kind } => {
                let due = self.now + self.rng.below(40);
                let life = self.devs[i].life;
                self.checks.push((due, i, life, id, kind == BlobKind::Original));
            }
            Action::DropBlob { id, kind } => {
                self.touch(i, &id);
                self.devs[i].host.blobs.remove(&(id, kind == BlobKind::Original));
            }
            Action::Flush => {
                if self.devs[i].host.auto_flush {
                    self.devs[i].host.flush();
                    q.push_back(Input::Durable);
                } else {
                    self.devs[i].pending_flush = true;
                }
            }
            Action::Reconnect { .. } => {
                self.drop_links(i);
                self.devs[i].gen += 1;
            }
            Action::SaveState { json } => self.devs[i].state = Some(json),
            _ => {}
        }
    }

    fn drop_links(&mut self, i: usize) {
        let keys: Vec<(usize, usize)> = self.links.keys().cloned().filter(|(a, b)| *a == i || *b == i).collect();
        for k in keys {
            self.link_down(k, Some(i));
            self.links.get_mut(&k).unwrap().down_until = self.now + 50 + self.rng.below(300);
        }
    }

    fn link_down(&mut self, k: (usize, usize), skip: Option<usize>) {
        let l = self.links.get_mut(&k).unwrap();
        if !l.up {
            return;
        }
        l.up = false;
        l.q = [VecDeque::new(), VecDeque::new()];
        l.bytes = [0, 0];
        l.streams = [BTreeMap::new(), BTreeMap::new()];
        let names = l.names.clone();
        for (side, dev) in [(0, k.0), (1, k.1)] {
            if Some(dev) != skip {
                self.feed(dev, Input::PeerDown { peer: names[side].clone() });
            }
        }
    }

    fn link_up(&mut self, k: (usize, usize), path: Path) {
        let (a, b) = k;
        let (na, nb) = (peer_name(b, self.devs[b].gen), peer_name(a, self.devs[a].gen));
        {
            let l = self.links.get_mut(&k).unwrap();
            l.up = true;
            l.path = path;
            l.names = [na.clone(), nb.clone()];
        }
        let (da, db) = (self.devs[b].host.rep.device().to_string(), self.devs[a].host.rep.device().to_string());
        self.feed(a, Input::PeerUp { peer: na, device: da, kind: "desktop".into(), path });
        self.feed(b, Input::PeerUp { peer: nb, device: db, kind: "desktop".into(), path });
    }

    fn set_path(&mut self, k: (usize, usize), path: Path) {
        let l = self.links.get_mut(&k).unwrap();
        if !l.up || l.path == path {
            return;
        }
        l.path = path;
        let names = l.names.clone();
        self.feed(k.0, Input::Path { peer: names[0].clone(), path });
        self.feed(k.1, Input::Path { peer: names[1].clone(), path });
    }

    fn deliver(&mut self) {
        let keys: Vec<(usize, usize)> = self.links.keys().cloned().collect();
        for k in keys {
            for side in [0usize, 1] {
                for _ in 0..16 {
                    let l = &self.links[&k];
                    if !l.up || !l.q[side].front().is_some_and(|x| x.0 <= self.now) {
                        break;
                    }
                    let to = if side == 0 { k.1 } else { k.0 };
                    let from = l.names[1 - side].clone();
                    let l = self.links.get_mut(&k).unwrap();
                    let (_, it) = l.q[side].pop_front().unwrap();
                    match it {
                        Item::Msg(msg, _) => {
                            if matches!(msg, Msg::HeldBy { .. }) {
                                let src = if side == 0 { k.0 } else { k.1 };
                                let before = hearsay_common::Tracker::snapshot(&self.devs[to].m);
                                self.feed(to, Input::Message { peer: from, msg });
                                self.track.held_by(to, &before, &self.devs[to].m, &self.devs[src].m);
                            } else {
                                self.feed(to, Input::Message { peer: from, msg })
                            }
                        }
                        Item::Chunk { stream, offset, data } => {
                            l.bytes[side] -= data.len();
                            self.feed(to, Input::Blob { peer: from, stream, offset, data });
                        }
                    }
                }
            }
        }
    }

    /// An item with an original (and preview) under the file key `key`.
    fn add_item(&mut self, i: usize, id: &str, key: u64) {
        self.touch(i, id);
        let h = &mut self.devs[i].host;
        h.blobs.insert((id.to_string(), true), blob_bytes(id, true, key).to_vec());
        h.blobs.insert((id.to_string(), false), blob_bytes(id, false, key).to_vec());
        self.nonce += 1;
        let v = format!("{:x}|k={key}|{i}", self.nonce);
        self.devs[i].host.rep.commit(&[Op::Put { id: id.into(), kind: "i".into(), v, k: None }]).unwrap();
        let dot = Dot::new(self.devs[i].host.rep.device(), self.devs[i].host.rep.counter());
        self.fill_dot.entry(id.to_string()).or_default().insert(key, dot.clone());
        self.devs[i].fills.insert((id.to_string(), key), dot);
        self.devs[i].created.insert(id.to_string(), key);
        self.added.entry(id.to_string()).or_default().insert(key);
        self.stats.items += 1;
        self.feed(i, Input::Changed);
    }

    fn live_items(&self, i: usize) -> Vec<String> {
        self.devs[i].host.rep.records().filter(|r| r.kind == "i" && r.is_live()).map(|r| r.id.clone()).collect()
    }

    fn crash(&mut self, i: usize) {
        self.drop_links(i);
        let d = &mut self.devs[i];
        d.host.rep = d.host.disk.clone();
        // A fill whose commit was not durable is gone (nobody saw it: the
        // gate); it was never added.
        let gone: Vec<(String, u64)> = d.created.iter().filter(|(id, k)| d.fills.get(&((*id).clone(), **k)).is_some_and(|dot| !d.host.rep.vector().covers(dot))).map(|(id, k)| (id.clone(), *k)).collect();
        for (id, k) in gone {
            d.created.remove(&id);
            d.fills.remove(&(id.clone(), k));
            if let Some(m) = self.fill_dot.get_mut(&id) {
                m.remove(&k);
            }
            if let Some(s) = self.added.get_mut(&id) {
                s.remove(&k);
                if s.is_empty() {
                    self.added.remove(&id);
                }
            }
        }
        let d = &mut self.devs[i];
        d.life += 1;
        d.gen += 1;
        d.m = Machine::new(d.cfg.clone(), &d.host, d.state.as_deref());
        self.track.reset(i);
        self.stats.crashes += 1;
        self.feed(i, Input::Tick);
    }

    fn random_step(&mut self) {
        let n = self.devs.len();
        let i = self.rng.below(n as u64) as usize;
        match self.rng.below(1000) {
            0..=49 => {
                self.next_item += 1;
                let id = format!("item{}", self.next_item);
                let key = self.key;
                self.add_item(i, &id, key);
            }
            50..=89 => {
                let items = self.live_items(i);
                if let Some(id) = items.get(self.rng.below(items.len().max(1) as u64) as usize).cloned() {
                    self.nonce += 1;
                    let key = self.devs[i].host.key(&id).unwrap_or(self.key);
                    let v = format!("{:x}|k={key}|{i}edit", self.nonce);
                    self.devs[i].host.rep.commit(&[Op::Put { id, kind: "i".into(), v, k: None }]).unwrap();
                    self.feed(i, Input::Changed);
                }
            }
            90..=104 => {
                let items = self.live_items(i);
                if let Some(id) = items.get(self.rng.below(items.len().max(1) as u64) as usize).cloned() {
                    self.devs[i].host.rep.commit(&[Op::Delete { id }]).unwrap();
                    self.feed(i, Input::Changed);
                }
            }
            105..=134 => {
                if self.devs[i].role == Role::Cache {
                    let items = self.live_items(i);
                    if let Some(id) = items.get(self.rng.below(items.len().max(1) as u64) as usize).cloned() {
                        self.feed(i, Input::WantOriginal { id });
                    }
                }
            }
            135..=159 => {
                // Evictions on caches, through `may_evict` (f1_evict_safe).
                if self.devs[i].role == Role::Cache {
                    let ids: Vec<String> = self.devs[i].host.blobs.keys().filter(|k| k.1).map(|k| k.0.clone()).collect();
                    for id in ids {
                        // With the key of its own record (keyed_evict_safe).
                        let Some(k) = self.devs[i].host.key(&id) else { continue };
                        // Eviction counts an archive's own word only, never hearsay.
                        self.track.check_evict(&format!("dev {i}"), &self.devs[i].m, &id, &fk_id(k));
                        if self.devs[i].m.may_evict(&id, &fk_id(k)) && self.rng.chance(0.5) {
                            if !(self.lost(&id, k) || (0..self.devs.len()).any(|j| j != i && self.intact_k(j, &id, k))) {
                                self.fail(format!("dev {i} may evict {id} (key {k}); no other device holds an intact copy under it and it has not lost"));
                            }
                            self.touch(i, &id);
                            self.devs[i].host.blobs.remove(&(id, true));
                            self.stats.evictions += 1;
                        }
                    }
                    self.feed(i, Input::Changed);
                }
            }
            160..=169 => {
                // Damage at rest on a cache, where an archive has it intact.
                if self.devs[i].role == Role::Cache {
                    let ids: Vec<String> = self.devs[i].host.blobs.keys().filter(|k| k.1).map(|k| k.0.clone()).collect();
                    if let Some(id) = ids.get(self.rng.below(ids.len().max(1) as u64) as usize).cloned() {
                        // (Not a copy it vouched for as an archive: that is
                        // damage at rest on an archive, outside the model.)
                        if self.safe_elsewhere(i, &id) && !self.devs[i].m.state().vouched.contains(&id) {
                            self.touch(i, &id);
                            let b = self.devs[i].host.blobs.get_mut(&(id, true)).unwrap();
                            let at = self.nonce as usize % b.len();
                            b[at] ^= 0xa5;
                            self.nonce += 1;
                            self.stats.corrupt_at_rest += 1;
                        }
                    }
                }
            }
            170..=179 => {
                let o = !self.devs[i].host.opened;
                self.devs[i].host.opened = o;
                if o {
                    self.feed(i, Input::Recheck);
                }
            }
            180..=183 => self.crash(i),
            224..=227 => {
                // A role change (A6, A12): archive ↔ cache.
                let role = if self.devs[i].role == Role::Archive { Role::Cache } else { Role::Archive };
                self.devs[i].role = role;
                self.devs[i].cfg.role = role;
                if role == Role::Archive {
                    self.was_archive.insert(i);
                }
                self.stats.role_switches += 1;
                self.feed(i, Input::SetRole { role });
            }
            228..=233 => {
                // One address-only item filled on two devices with two keys
                // (A11, cex_other_key): the later key wins the merge.
                let j = (i + 1 + self.rng.below(n as u64 - 1) as usize) % n;
                self.next_item += 1;
                let id = format!("item{}", self.next_item);
                self.key += 1;
                let k1 = self.key;
                self.key += 1;
                let k2 = self.key;
                self.add_item(i, &id, k1);
                self.add_item(j, &id, k2);
                self.stats.second_keys += 1;
            }
            184..=193 => {
                let ks: Vec<(usize, usize)> = self.links.keys().cloned().collect();
                let k = ks[self.rng.below(ks.len() as u64) as usize];
                self.link_down(k, None);
                self.links.get_mut(&k).unwrap().down_until = self.now + 100 + self.rng.below(2000);
            }
            194..=223 => {
                let ks: Vec<(usize, usize)> = self.links.keys().cloned().collect();
                let k = ks[self.rng.below(ks.len() as u64) as usize];
                let p = if self.rng.chance(0.5) { Path::Tunnel } else { Path::Direct };
                self.set_path(k, p);
            }
            _ => {}
        }
    }

    /// A new turn of the rota: two or three devices on (sometimes all), the
    /// others closed: their links go down, their stores stay.
    fn rota_slot(&mut self) {
        let n = self.devs.len();
        let k = if self.rng.chance(0.12) { n } else { 2 + self.rng.below(2) as usize };
        let mut on = vec![false; n];
        let mut left = k;
        while left > 0 {
            let j = self.rng.below(n as u64) as usize;
            if !on[j] {
                on[j] = true;
                left -= 1;
            }
        }
        self.slot_end = self.now + 400 + self.rng.below(1600);
        self.stats.slots += 1;
        for j in 0..n {
            if self.online[j] && !on[j] {
                self.online[j] = false;
                let ks: Vec<(usize, usize)> = self.links.keys().cloned().filter(|(a, b)| *a == j || *b == j).collect();
                for kk in ks {
                    self.link_down(kk, None);
                    self.links.get_mut(&kk).unwrap().down_until = self.now;
                }
            } else if !self.online[j] && on[j] {
                self.online[j] = true;
                let ks: Vec<(usize, usize)> = self.links.keys().cloned().filter(|(a, b)| *a == j || *b == j).collect();
                for kk in ks {
                    self.links.get_mut(&kk).unwrap().down_until = self.now;
                }
            }
        }
    }

    fn timers(&mut self) {
        if self.rota && self.now >= self.slot_end {
            self.rota_slot();
        }
        let ks: Vec<(usize, usize)> = self.links.keys().cloned().collect();
        for k in ks {
            let l = &self.links[&k];
            if !l.up && self.now >= l.down_until && self.online[k.0] && self.online[k.1] {
                let p = if self.rng.chance(0.5) { Path::Tunnel } else { Path::Direct };
                self.link_up(k, p);
            }
        }
        // File reads finished by the hosts' read threads (in order per device).
        let (due, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.reads).into_iter().partition(|r| r.0 <= self.now);
        self.reads = keep;
        for (_, i, life, input) in due {
            if self.devs[i].life == life {
                self.feed(i, input);
            }
        }
        let (due, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.checks).into_iter().partition(|c| c.0 <= self.now);
        self.checks = keep;
        for (_, i, life, id, o) in due {
            if self.devs[i].life != life {
                continue;
            }
            let h = &self.devs[i].host;
            let (verdict, fk) = match h.blobs.get(&(id.clone(), o)) {
                Some(b) => h.verdict(&id, o, b),
                None => (Verdict::Unknown, String::new()),
            };
            let kind = if o { BlobKind::Original } else { BlobKind::Thumb };
            self.feed(i, Input::BlobChecked { id, kind, verdict, fk });
        }
        for i in 0..self.devs.len() {
            self.feed(i, Input::Tick);
        }
    }

    /// After the quiet phase (every device on, every link up): whatever a cache
    /// only heard of is acknowledged by an archive itself by now, so the direct
    /// set (offers, tunnel serving, what eviction counts) is empty too. Items
    /// whose original cannot be acknowledged anywhere are left out: an
    /// original without an intact copy on any archive (a copy damaged at rest
    /// on its holder, the key that lost the merge).
    fn progress(&mut self) {
        if !self.checking {
            return;
        }
        for d in 0..self.devs.len() {
            if self.devs[d].role != Role::Cache {
                continue;
            }
            let direct: Vec<String> = self.devs[d].m.local_only_direct().iter().cloned().collect();
            let held_by_archive: Vec<String> = direct.iter().filter(|id| (0..self.devs.len()).any(|a| a != d && self.devs[a].role == Role::Archive && self.intact(a, id))).cloned().collect();
            if !held_by_archive.is_empty() {
                let id = &held_by_archive[0];
                let st = self.devs[d].m.state();
                self.fail(format!("quiet: dev {d} still has {} items only here by direct word that an archive holds, e.g. {id}: acks {:?}, heard {:?}, record {:?}", held_by_archive.len(), st.acks.get(id), st.heard.acks.get(id), self.devs[d].host.rep.record(id).map(|r| r.vers.iter().map(|v| v.dot.to_string()).collect::<Vec<_>>())));
            }
            if direct.is_empty() {
                self.stats.direct_empty += 1;
            }
        }
    }

    fn step(&mut self) {
        self.deliver();
        self.timers();
        self.now += 5;
    }
}

fn roles_for(seed: u64) -> Vec<Role> {
    // At least two caches, so what one passes on to another happens:
    // 4–6 devices, one or two archives.
    let n = 4 + (seed % 3) as usize;
    let archives = 1 + (seed / 3 % 2) as usize;
    (0..n).map(|i| if i < archives { Role::Archive } else { Role::Cache }).collect()
}

#[test]
fn machine_refines_blob_model() {
    let seeds = env("MODEL_BLOB_SEEDS", 20);
    let steps = env("MODEL_BLOB_STEPS", 2000);
    let mut total = Stats::default();
    let mut hs = hearsay_common::HearsayStats::default();
    let t = std::time::Instant::now();
    for seed in 1..=seeds {
        let mut w = World::new(seed, &roles_for(seed));
        w.rota = seed % 3 != 0;
        for _ in 0..steps {
            w.random_step();
            w.step();
        }
        // Quiet: everyone on, every link up and direct, folders open.
        w.rota = false;
        w.online = vec![true; w.devs.len()];
        for d in w.devs.iter_mut() {
            d.host.opened = true;
        }
        for i in 0..w.devs.len() {
            w.feed(i, Input::Recheck);
        }
        let ks: Vec<(usize, usize)> = w.links.keys().cloned().collect();
        for k in &ks {
            w.links.get_mut(k).unwrap().down_until = 0;
            w.set_path(*k, Path::Direct);
        }
        for _ in 0..2500 {
            w.step();
        }
        w.progress();
        let s = &w.stats;
        for (a, b) in [
            (&mut total.items, s.items),
            (&mut total.blobs_done, s.blobs_done),
            (&mut total.verified_haves, s.verified_haves),
            (&mut total.unverified_haves, s.unverified_haves),
            (&mut total.evictions, s.evictions),
            (&mut total.corrupt_arrivals, s.corrupt_arrivals),
            (&mut total.corrupt_at_rest, s.corrupt_at_rest),
            (&mut total.crashes, s.crashes),
            (&mut total.tunnel_original_chunks, s.tunnel_original_chunks),
            (&mut total.refused, s.refused),
            (&mut total.f2_checks, s.f2_checks),
            (&mut total.acked_checks, s.acked_checks),
            (&mut total.known_f4, s.known_f4),
            (&mut total.role_switches, s.role_switches),
            (&mut total.second_keys, s.second_keys),
            (&mut total.writes_checks, s.writes_checks),
            (&mut total.slots, s.slots),
            (&mut total.hearsay_checks, s.hearsay_checks),
            (&mut total.direct_empty, s.direct_empty),
        ] {
            *a += b;
        }
        hs.add(&w.track.stats);
    }
    eprintln!(
        "hearsay over {seeds} seeds ({:.1} per seed): badges cleared by hearsay {} (one crossing {}, two or more {}, of those with an original's acknowledgement heard {}); acknowledgements kept second-hand: one crossing {}, two or more {}; evictions asked on hearsay alone {} (refused), {} true on a direct word",
        hs.cleared as f64 / seeds as f64, hs.cleared, hs.cleared_one_hop, hs.cleared_two_hops, hs.cleared_with_ack, hs.entries_one_hop, hs.entries_two_hops, hs.hearsay_only_asked, hs.evict_true_direct
    );
    eprintln!("{seeds} seeds × {steps} steps in {:.1} s: {total:?}", t.elapsed().as_secs_f64());
    eprintln!("feeds {}", FEEDS.load(std::sync::atomic::Ordering::Relaxed));
    assert!(total.evictions > 0 && total.verified_haves > 0 && total.unverified_haves > 0 && total.corrupt_arrivals > 0 && total.tunnel_original_chunks > 0 && total.refused > 0 && total.f2_checks > 0 && total.role_switches > 0 && total.second_keys > 0 && total.writes_checks > 0, "{total:?}");
    // Hearsay happened (badges cleared on an archive's word passed on by a
    // cache, also across two caches), its claims were checked true
    // (`check`), and eviction never took one (`check_evict`).
    assert!(hs.cleared > 0 && hs.cleared_one_hop > 0 && hs.cleared_two_hops > 0 && hs.entries_two_hops > 0 && hs.hearsay_only_asked > 0 && total.slots > 0 && total.hearsay_checks > 0, "{hs:?} {total:?}");
}

// ------------------------------------------------------------------ the model's counterexamples, on the real machine

/// Run without random events until nothing is in flight (or `ms` passed).
fn settle(w: &mut World, ms: u64) {
    let until = w.now + ms;
    while w.now < until {
        w.step();
    }
}

fn connect_all(w: &mut World, path: Path) {
    let ks: Vec<(usize, usize)> = w.links.keys().cloned().collect();
    for k in ks {
        w.link_up(k, path);
    }
}

/// `BlobsCex.cex_role_switch`, now with acknowledgements that record who
/// gave them (A6, A12): two archives acknowledge each other's copies of a
/// phone's original; the phone evicts; both archives become caches. Each
/// hears the other's new role and withdraws its acknowledgement, and neither
/// drops a copy it vouched for as an archive: neither may evict, a copy is
/// left. (Before: both could evict and the original was gone.)
#[test]
fn role_switch_withdraws_acknowledgements() {
    let mut w = World::new(7, &[Role::Cache, Role::Archive, Role::Archive]);
    w.checking = false;
    connect_all(&mut w, Path::Direct);
    w.add_item(0, "photo1", 1);
    settle(&mut w, 3000);
    assert!(w.intact(1, "photo1") && w.intact(2, "photo1"), "both archives fetched it");
    assert!(w.devs[0].m.may_evict("photo1", &fk_id(1)));
    w.touch(0, "photo1");
    w.devs[0].host.blobs.remove(&("photo1".to_string(), true));
    w.feed(0, Input::Changed);
    for i in [1, 2] {
        w.devs[i].role = Role::Cache;
        w.devs[i].cfg.role = Role::Cache;
        w.feed(i, Input::SetRole { role: Role::Cache });
    }
    settle(&mut w, 3000);
    for i in [1, 2] {
        assert!(!w.devs[i].m.may_evict("photo1", &fk_id(1)), "dev {i} may still evict after the role change");
        assert!(w.devs[i].m.state().acks.get("photo1").is_none_or(|m| m.is_empty()), "dev {i} kept a withdrawn acknowledgement");
    }
    assert!((0..3).any(|j| w.intact(j, "photo1")), "the original is gone");
}

/// `BlobsCex.cex_other_key`, now with key-bound acknowledgements (A11,
/// `keyed_evict_safe`): a cache and an archive fill one address-only item
/// with different file keys. The cache's commit is not durable yet, so on
/// hello its delta waits for the flush while its offer goes out at once; the
/// archive checks its own copy under its own key (Good) and acknowledges it
/// for that key. The cache's record names another key: it may not evict.
/// The records merge, the cache's key wins: the cache's copy under it is
/// still there. (Before: the cache could evict and no copy under the winning
/// key was left.)
#[test]
fn acknowledgement_is_for_its_file_key() {
    let mut w = World::new(9, &[Role::Cache, Role::Archive]);
    w.checking = false;
    w.devs[0].host.auto_flush = false;
    // Both fill "addr1" before they meet: key 2 on the cache (the later
    // stamp: it wins), key 1 on the archive.
    w.add_item(1, "addr1", 1);
    w.devs[1].host.flush();
    w.add_item(0, "addr1", 2);
    w.added.clear(); // two different originals: no single one to track
    connect_all(&mut w, Path::Direct);
    settle(&mut w, 1000);
    // The archive's record still names its own key: the cache's delta is
    // waiting for the flush. Its acknowledgement is for key 1.
    assert_eq!(w.devs[1].host.key("addr1"), Some(1));
    assert_eq!(w.devs[0].m.state().acks.get("addr1").map(|m| m.values().cloned().collect::<Vec<_>>()), Some(vec![fk_id(1)]), "acknowledged for the archive's own key");
    assert!(!w.devs[0].m.may_evict("addr1", &fk_id(2)), "the cache's record names key 2: it may not evict");
    assert!(w.devs[0].m.local_only().contains("addr1"), "still only here, for its own key");
    // It keeps its copy and flushes; the records merge.
    w.devs[0].host.flush();
    w.devs[0].host.auto_flush = true;
    w.feed(0, Input::Durable);
    w.feed(0, Input::Changed);
    settle(&mut w, 2000);
    assert_eq!(w.devs[1].host.key("addr1"), Some(2), "the cache's fill won the merge");
    // The archive's copy does not open with the winning key (heal_blob drops it).
    let k = (String::from("addr1"), true);
    assert!(w.devs.iter().any(|d| d.host.blobs.get(&k).is_some_and(|b| *b == *blob_bytes("addr1", true, 2))), "no copy under the winning key is left");
    // The archive's copy does not open with the winning key: the host drops
    // it (heal_blob); it fetches the winning key's copy and acknowledges that.
    w.touch(1, "addr1");
    w.devs[1].host.blobs.remove(&k);
    w.feed(1, Input::Changed);
    settle(&mut w, 4000);
    assert!(w.intact_k(1, "addr1", 2), "the archive holds the winning key's copy");
    assert!(w.devs[0].m.may_evict("addr1", &fk_id(2)), "acknowledged for key 2 now");
}

/// Archive A, phones B and C.
/// B adds a photo, C opens its original (from B), B goes off, A comes on
/// and takes record and original from C (only C hears A's verified
/// `blob_have` and its vector), A goes off, B comes on and meets only C.
/// C passes on what A told it (`who_has` / `held_by`): B no longer shows the
/// photo as only here, its records and writes as only here either, but its
/// `acks` and `may_evict` are as before (direct knowledge only): it keeps
/// the file and still offers it to A. It may drop it once it meets A.
#[test]
fn hearsay_clears_only_here_but_not_eviction() {
    let (a, b, c) = (0usize, 1usize, 2usize);
    let mut w = World::new(381, &[Role::Archive, Role::Cache, Role::Cache]);
    let id = "photo1";
    // The world reconnects links by itself: keep them down until switched on.
    let key = |x: usize, y: usize| (x.min(y), x.max(y));
    for l in w.links.values_mut() {
        l.down_until = u64::MAX;
    }
    fn on(w: &mut World, k: (usize, usize)) {
        w.links.get_mut(&k).unwrap().down_until = 0;
        w.link_up(k, Path::Direct);
    }
    fn off(w: &mut World, k: (usize, usize)) {
        w.link_down(k, None);
        w.links.get_mut(&k).unwrap().down_until = u64::MAX;
    }
    // 2-3: B adds the photo; C syncs and opens the original (from B).
    on(&mut w, key(b, c));
    w.add_item(b, id, 1);
    settle(&mut w, 2000);
    w.feed(c, Input::WantOriginal { id: id.into() });
    settle(&mut w, 3000);
    assert!(w.intact(c, id), "C holds the original");
    assert!(w.devs[b].m.local_only().contains(id), "only B and C: still only here");
    assert!(!w.devs[b].m.may_evict(id, &fk_id(1)));
    // 4-6: B off; A on, takes the record and the original from C.
    off(&mut w, key(b, c));
    on(&mut w, key(a, c));
    settle(&mut w, 5000);
    assert!(w.intact(a, id), "A took the original from C");
    let who_a = w.devs[c].m.state().acks.get(id).and_then(|m| m.keys().next().cloned()).expect("C heard A's acknowledgement");
    // 7: A off. 8: B on, meets only C.
    off(&mut w, key(a, c));
    on(&mut w, key(b, c));
    settle(&mut w, 3000);
    let bm = &w.devs[b].m;
    assert!(bm.local_only().is_empty(), "B shows nothing only here: {:?}", bm.local_only());
    let st = bm.status(&w.devs[b].host);
    assert!(st.local_only.is_empty() && st.local_records.is_empty() && st.local_writes == 0, "{st:?}");
    // What B knows itself is unchanged: no acknowledgement, no eviction.
    assert!(bm.state().acks.is_empty() && bm.state().safe_v.is_empty(), "hearsay is not mixed into acks and safe_v");
    assert_eq!(bm.state().heard.acks.get(id).and_then(|m| m.keys().next()), Some(&who_a));
    assert!(!bm.may_evict(id, &fk_id(1)), "B may not drop its copy on hearsay");
    assert!(w.intact(b, id));
    // A restart keeps what was heard.
    w.crash(b);
    w.links.get_mut(&key(a, b)).unwrap().down_until = u64::MAX; // a crash reopens b's links
    on(&mut w, key(b, c));
    settle(&mut w, 1000);
    off(&mut w, key(b, c));
    assert!(w.devs[b].m.local_only().is_empty(), "the heard state is saved");
    // B meets A: it still offers the file, A acknowledges it: now B may drop it.
    assert!(!w.devs[b].m.may_evict(id, &fk_id(1)));
    on(&mut w, key(a, b));
    settle(&mut w, 3000);
    assert!(w.devs[b].m.may_evict(id, &fk_id(1)), "A's own acknowledgement lets it");
    assert!(w.devs[b].m.local_only().is_empty());
}

fn label(i: &Input) -> &'static str {
    match i {
        Input::PeerUp { .. } => "peer_up",
        Input::PeerDown { .. } => "peer_down",
        Input::Path { .. } => "path",
        Input::Message { msg, .. } => match msg {
            Msg::BlobHave { .. } => "blob_have",
            Msg::BlobOffer { .. } => "blob_offer",
            Msg::BlobWant { .. } => "blob_want",
            Msg::BlobStart { .. } => "blob_start",
            Msg::BlobNone { .. } => "blob_none",
            Msg::Hello { .. } => "hello",
            _ => "message",
        },
        Input::Blob { .. } => "blob chunk",
        Input::BlobRead { .. } => "blob_read",
        Input::BlobRefused { .. } => "blob_refused",
        Input::BlobStored { .. } => "blob_stored",
        Input::BlobChecked { .. } => "blob_checked",
        Input::Tick => "tick",
        _ => "other input",
    }
}

/// `BlobsTunnel.cex_f4` on the real machine, now with the fix (D10): a
/// phone streams a new photo to an archive through the tunnel (allowed:
/// under the limit, only here). One chunk is refused (window full) and
/// waits; a read is still running. A verified `blob_have` from another
/// archive arrives: the photo leaves the local-only set. The running read
/// ends the stream (`BlobNone "tunnel"`) and its waiting chunk goes with it:
/// nothing of that original reaches the tunnel any more.
#[test]
fn refused_chunks_stay_after_stop() {
    let mut host = TestHost::new("devp");
    let id: &str = &(0..).map(|n| format!("photo{n}")).find(|i| (2 * CHUNK + 1..=LIMIT as usize).contains(&blob_bytes(i, true, 1).len())).unwrap();
    let bytes = blob_bytes(id, true, 1).to_vec();
    assert!(bytes.len() as u64 > 2 * CHUNK as u64 && bytes.len() as u64 <= LIMIT, "{} bytes", bytes.len());
    host.blobs.insert((id.into(), true), bytes.clone());
    host.rep.commit(&[Op::Put { id: id.into(), kind: "i".into(), v: "1|k=1|p".into(), k: None }]).unwrap();
    host.flush();
    let mut m = Machine::new(base_cfg(Role::Cache, 1), &host, None);
    let mut now = 1000;
    let run = |m: &mut Machine, host: &mut TestHost, now: u64, input: Input| m.handle(host, now, input);
    run(&mut m, &mut host, now, Input::Changed);
    assert!(m.local_only().contains(id));
    run(&mut m, &mut host, now, Input::PeerUp { peer: "a".into(), device: "deva".into(), kind: "desktop".into(), path: Path::Tunnel });
    run(&mut m, &mut host, now, Input::PeerUp { peer: "b".into(), device: "devb".into(), kind: "desktop".into(), path: Path::Direct });
    let seen = host.rep.vector().clone();
    let hello = |dev: &str| Msg::Hello { lib: "lib".into(), device: dev.into(), v: seen.clone(), h: VClock::new(), digest: String::new(), role: Role::Archive, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false };
    run(&mut m, &mut host, now, Input::Message { peer: "a".into(), msg: hello("deva") });
    run(&mut m, &mut host, now, Input::Message { peer: "b".into(), msg: hello("devb") });
    // Archive a asks for it (back-fill, not the user).
    let acts = run(&mut m, &mut host, now, Input::Message { peer: "a".into(), msg: Msg::BlobWant { id: id.into(), kind: BlobKind::Original, offset: 0, user: false } });
    let reads: Vec<(u32, u64, usize)> = acts.iter().filter_map(|a| match a {
        Action::ReadBlob { peer, stream, offset, len, .. } if peer == "a" => Some((*stream, *offset, *len)),
        _ => None,
    }).collect();
    assert_eq!(reads.len(), 1, "{acts:?}");
    let answer = |r: (u32, u64, usize)| Input::BlobRead { peer: "a".into(), stream: r.0, offset: r.1, data: Ok(bytes[r.1 as usize..r.1 as usize + r.2].to_vec()) };
    // The first read: its chunk goes out (the next read starts), and is refused.
    let acts = run(&mut m, &mut host, now, answer(reads[0]));
    let read2 = acts.iter().find_map(|a| match a {
        Action::ReadBlob { stream, offset, len, .. } => Some((*stream, *offset, *len)),
        _ => None,
    }).expect("the next read");
    let (stream, offset, data) = acts.iter().find_map(|a| match a {
        Action::SendBlob { stream, offset, data, .. } => Some((*stream, *offset, data.clone())),
        _ => None,
    }).expect("first chunk handed over");
    run(&mut m, &mut host, now, Input::BlobRefused { peer: "a".into(), stream, offset, data });
    // Archive b acknowledges the photo as verified: no longer local-only.
    now += 5;
    run(&mut m, &mut host, now, Input::Message { peer: "b".into(), msg: Msg::BlobHave { id: id.into(), kind: BlobKind::Original, verified: true, fk: fk_id(1) } });
    assert!(!m.local_only().contains(id), "acknowledged");
    // The second read ends: the stream may not go on (BlobNone "tunnel") ...
    now += 20;
    let acts = run(&mut m, &mut host, now, answer(read2));
    assert!(acts.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobNone { reason, .. }, .. } if reason == "tunnel")), "{acts:?}");
    // ... and its refused chunk goes with it (D10).
    let mut sent = acts.iter().any(|a| matches!(a, Action::SendBlob { peer, .. } if peer == "a"));
    if !sent {
        now += 20;
        let acts = run(&mut m, &mut host, now, Input::Tick);
        sent = acts.iter().any(|a| matches!(a, Action::SendBlob { peer, .. } if peer == "a"));
    }
    assert!(!sent, "a chunk of an original that serve_ok forbids crossed the tunnel (BlobsTunnel.cex_f4)");
}

/// The relay's hard cap is media-blind and `user` is not an override: a
/// sealed original over RELAY_BLOB_CAP never crosses the tunnel, even when
/// the user opened it. The same request succeeds on a direct path.
#[test]
fn oversized_originals_never_cross_the_tunnel() {
    let mut host = TestHost::new("deva");
    let id = "bigvideo";
    host.blobs.insert((id.into(), true), vec![7u8; RELAY_BLOB_CAP as usize + 1]);
    host.rep.commit(&[Op::Put { id: id.into(), kind: "i".into(), v: "1|k=1|p".into(), k: None }]).unwrap();
    host.flush();
    let mut m = Machine::new(base_cfg(Role::Archive, 1), &host, None);
    let now = 1000;
    let run = |m: &mut Machine, host: &mut TestHost, now: u64, input: Input| m.handle(host, now, input);
    run(&mut m, &mut host, now, Input::Changed);
    run(&mut m, &mut host, now, Input::PeerUp { peer: "b".into(), device: "devb".into(), kind: "desktop".into(), path: Path::Tunnel });
    let seen = host.rep.vector().clone();
    let hello = |dev: &str| Msg::Hello { lib: "lib".into(), device: dev.into(), v: seen.clone(), h: VClock::new(), digest: String::new(), role: Role::Archive, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false };
    run(&mut m, &mut host, now, Input::Message { peer: "b".into(), msg: hello("devb") });
    let acts = run(&mut m, &mut host, now, Input::Message { peer: "b".into(), msg: Msg::BlobWant { id: id.into(), kind: BlobKind::Original, offset: 0, user: true } });
    assert!(acts.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobNone { reason, .. }, .. } if reason == "tunnel")), "{acts:?}");
    assert!(!acts.iter().any(|a| matches!(a, Action::ReadBlob { .. } | Action::SendBlob { .. })), "{acts:?}");
    // A direct path may carry the same original.
    run(&mut m, &mut host, now, Input::PeerUp { peer: "c".into(), device: "devc".into(), kind: "desktop".into(), path: Path::Direct });
    run(&mut m, &mut host, now, Input::Message { peer: "c".into(), msg: hello("devc") });
    let acts = run(&mut m, &mut host, now, Input::Message { peer: "c".into(), msg: Msg::BlobWant { id: id.into(), kind: BlobKind::Original, offset: 0, user: true } });
    assert!(acts.iter().any(|a| matches!(a, Action::ReadBlob { .. })), "{acts:?}");
}

/// The requester also refuses an over-cap `blob_start` on a tunnel, even if a
/// modified holder sends one. No chunk is written; the UI gets the
/// direct-only wait note.
#[test]
fn requester_refuses_an_oversized_blob_start_on_a_tunnel() {
    let mut host = TestHost::new("devp");
    let id = "bigvideo";
    let mut m = Machine::new(base_cfg(Role::Cache, 1), &host, None);
    let now = 1000;
    let run = |m: &mut Machine, host: &mut TestHost, now: u64, input: Input| m.handle(host, now, input);
    run(&mut m, &mut host, now, Input::PeerUp { peer: "a".into(), device: "deva".into(), kind: "desktop".into(), path: Path::Tunnel });
    let seen = host.rep.vector().clone();
    let hello = Msg::Hello { lib: "lib".into(), device: "deva".into(), v: seen, h: VClock::new(), digest: String::new(), role: Role::Archive, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false };
    run(&mut m, &mut host, now, Input::Message { peer: "a".into(), msg: hello });
    let acts = run(&mut m, &mut host, now, Input::WantOriginal { id: id.into() });
    assert!(acts.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobWant { user: true, .. }, .. })), "{acts:?}");
    let acts = run(&mut m, &mut host, now, Input::Message { peer: "a".into(), msg: Msg::BlobStart { id: id.into(), kind: BlobKind::Original, stream: 1, offset: 0, total: RELAY_BLOB_CAP + 1 } });
    assert!(!acts.iter().any(|a| matches!(a, Action::WriteBlob { .. })), "{acts:?}");
    assert!(acts.iter().any(|a| matches!(a, Action::Note { note: Note::BlobWaitingDirect { .. } })), "{acts:?}");
}

/// `Status::local_only_blocked`: a
/// cache that holds a big and a small original nobody has acknowledged. It
/// counts the big one only while an archive is ready and every path to an
/// archive is the tunnel; the transfer rule itself (`serve_ok`) is unchanged.
#[test]
fn local_only_blocked_counts_what_the_tunnel_cannot_carry() {
    let big: String = (0..).map(|n| format!("photo{n}")).find(|i| blob_bytes(i, true, 1).len() as u64 > LIMIT).unwrap();
    let small: String = (0..).map(|n| format!("pic{n}")).find(|i| (1..=LIMIT as usize).contains(&blob_bytes(i, true, 1).len())).unwrap();
    let big_len = blob_bytes(&big, true, 1).len() as u64;
    let mut host = TestHost::new("devp");
    for id in [&big, &small] {
        host.blobs.insert((id.clone(), true), blob_bytes(id, true, 1).to_vec());
        host.rep.commit(&[Op::Put { id: id.clone(), kind: "i".into(), v: "1|k=1|p".into(), k: None }]).unwrap();
    }
    host.flush();
    let mut m = Machine::new(base_cfg(Role::Cache, 1), &host, None);
    let now = 1000;
    let run = |m: &mut Machine, host: &mut TestHost, now: u64, input: Input| m.handle(host, now, input);
    run(&mut m, &mut host, now, Input::Changed);
    assert_eq!(m.local_only().len(), 2);
    // No archive connected at all: that is "turn the PC on", not blocked.
    assert_eq!(m.status(&host).local_only_blocked, LocalOnlyBlocked::default());
    let seen = host.rep.vector().clone();
    let hello = |dev: &str, role: Role| Msg::Hello { lib: "lib".into(), device: dev.into(), v: seen.clone(), h: VClock::new(), digest: String::new(), role, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false };
    // A peer that is no archive does not count either.
    run(&mut m, &mut host, now, Input::PeerUp { peer: "c".into(), device: "devc".into(), kind: "web".into(), path: Path::Tunnel });
    run(&mut m, &mut host, now, Input::Message { peer: "c".into(), msg: hello("devc", Role::Cache) });
    assert_eq!(m.status(&host).local_only_blocked.n, 0, "a cache is not a place to move them to");
    // An archive on the tunnel, not yet greeted: not ready, still 0.
    run(&mut m, &mut host, now, Input::PeerUp { peer: "a".into(), device: "deva".into(), kind: "desktop".into(), path: Path::Tunnel });
    assert_eq!(m.status(&host).local_only_blocked.n, 0, "not ready before its hello");
    run(&mut m, &mut host, now, Input::Message { peer: "a".into(), msg: hello("deva", Role::Archive) });
    assert_eq!(m.status(&host).local_only_blocked, LocalOnlyBlocked { n: 1, bytes: big_len }, "the big one waits for a direct path, the small one can go");
    // The rule did not change: the small one is served over the tunnel, the big one refused.
    let want = |id: &str| Input::Message { peer: "a".into(), msg: Msg::BlobWant { id: id.into(), kind: BlobKind::Original, offset: 0, user: false } };
    let acts = run(&mut m, &mut host, now, want(&small));
    assert!(acts.iter().any(|a| matches!(a, Action::ReadBlob { .. })), "{acts:?}");
    let acts = run(&mut m, &mut host, now, want(&big));
    assert!(acts.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobNone { reason, .. }, .. } if reason == "tunnel")), "{acts:?}");
    // A direct archive path opens: nothing is blocked, and the status changed.
    let acts = run(&mut m, &mut host, now, Input::PeerUp { peer: "d".into(), device: "devd".into(), kind: "desktop".into(), path: Path::Direct });
    assert!(acts.iter().any(|a| matches!(a, Action::Note { note: Note::Status })), "{acts:?}");
    run(&mut m, &mut host, now, Input::Message { peer: "d".into(), msg: hello("devd", Role::Archive) });
    assert_eq!(m.status(&host).local_only_blocked, LocalOnlyBlocked::default(), "one direct archive is enough");
    // The direct path goes down: the same archive on the tunnel again.
    run(&mut m, &mut host, now, Input::Path { peer: "d".into(), path: Path::Tunnel });
    assert_eq!(m.status(&host).local_only_blocked.n, 1);
    run(&mut m, &mut host, now, Input::PeerDown { peer: "d".into() });
    // The archive acknowledges the big one (it arrived another way): 0.
    run(&mut m, &mut host, now + 5, Input::Message { peer: "a".into(), msg: Msg::BlobHave { id: big.clone(), kind: BlobKind::Original, verified: true, fk: fk_id(1) } });
    assert_eq!(m.status(&host).local_only_blocked, LocalOnlyBlocked::default(), "acknowledged: no longer only here");
    // The status JSON carries the field (the wasm and the web read it).
    let j = serde_json::to_value(m.status(&host)).unwrap();
    assert_eq!(j["local_only_blocked"], serde_json::json!({"n": 0, "bytes": 0}));
}

/// What an archive asks for next after a slot frees (the `blob_want`s of one call).
/// Two ticks (a timer's work, then what it made ready).
fn tick2(m: &mut Machine, host: &mut TestHost, now: u64) -> Vec<Action> {
    let mut a = m.handle(host, now, Input::Tick);
    a.extend(m.handle(host, now + 1, Input::Tick));
    a
}

fn wants_in(acts: &[Action]) -> Vec<(String, BlobKind)> {
    acts.iter().filter_map(|a| match a {
        Action::Send { msg: Msg::BlobWant { id, kind, .. }, .. } => Some((id.clone(), *kind)),
        _ => None,
    }).collect()
}

/// A blob that has just appeared is not queued behind the archive's back-fill backlog. The archive
/// holds 300 records whose files nobody here has (the only peer is a cache that refuses them); a
/// photo is then added on the cache. Its preview, and its original once the cache offers it, are the
/// next things asked for when a slot frees, not the 301st (sync/tests/live.rs scenario 8 measured
/// 11-40 s over the tunnel before this, against about 1 s now).
#[test]
fn fresh_blobs_go_ahead_of_the_backfill_backlog() {
    let mut host = TestHost::new("deva");
    for i in 0..300 {
        host.rep.commit(&[Op::Put { id: format!("old{i:04}"), kind: "i".into(), v: "1|k=1|p".into(), k: None }]).unwrap();
    }
    host.flush();
    let mut m = Machine::new(base_cfg(Role::Archive, 1), &host, None);
    let mut now = 1000;
    let run = |m: &mut Machine, host: &mut TestHost, now: u64, input: Input| m.handle(host, now, input);
    run(&mut m, &mut host, now, Input::Changed);
    run(&mut m, &mut host, now, Input::PeerUp { peer: "c".into(), device: "devc".into(), kind: "web".into(), path: Path::Tunnel });
    let seen = host.rep.vector().clone();
    let hello = Msg::Hello { lib: "lib".into(), device: "devc".into(), v: seen, h: VClock::new(), digest: String::new(), role: Role::Cache, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false };
    // The back-fill starts with the hello: the two slots hold previews of old records, unanswered.
    let mut in_flight = wants_in(&run(&mut m, &mut host, now, Input::Message { peer: "c".into(), msg: hello }));
    assert_eq!(in_flight.len(), 2, "two back-fill slots: {in_flight:?}");
    assert!(in_flight.iter().all(|(id, k)| id.starts_with("old") && *k == BlobKind::Thumb), "{in_flight:?}");
    // The photo appears (the cache's delta brings the record; the rescan finds its files missing).
    host.rep.commit(&[Op::Put { id: "newpic".into(), kind: "i".into(), v: "1|k=1|p".into(), k: None }]).unwrap();
    host.flush();
    now += 1100;
    run(&mut m, &mut host, now, Input::Changed);
    now += 1100;
    let acts = tick2(&mut m, &mut host, now);
    assert!(wants_in(&acts).is_empty(), "both slots are busy: {acts:?}");
    // Both slots free (the cache does not have those old previews): the photo's preview is asked
    // next. Its original is not asked over the tunnel until the cache offers it (policy): the want
    // is passed over and parked, then queued again at the back, behind the backlog.
    let mut asked = vec![];
    for (id, kind) in in_flight.drain(..) {
        asked.extend(wants_in(&run(&mut m, &mut host, now, Input::Message { peer: "c".into(), msg: Msg::BlobNone { id, kind, reason: "missing".into() } })));
    }
    assert!(asked.contains(&("newpic".to_string(), BlobKind::Thumb)), "the new photo's preview waits behind the backlog: {asked:?}");
    assert!(!asked.contains(&("newpic".to_string(), BlobKind::Original)), "an original nobody offered is not asked for over the tunnel: {asked:?}");
    in_flight = asked;
    now += 1500;
    tick2(&mut m, &mut host, now);
    // The offer moves it ahead of the backlog: the next free slot is for it.
    run(&mut m, &mut host, now, Input::Message { peer: "c".into(), msg: Msg::BlobOffer { ids: vec!["newpic".into()] } });
    let pos = in_flight.iter().position(|(id, _)| id.starts_with("old")).expect("a back-fill slot of an old record");
    let (id, kind) = in_flight.remove(pos);
    let acts = run(&mut m, &mut host, now, Input::Message { peer: "c".into(), msg: Msg::BlobNone { id, kind, reason: "missing".into() } });
    let asked = wants_in(&acts);
    assert!(asked.contains(&("newpic".to_string(), BlobKind::Original)), "the offered original waits behind the backlog: {asked:?}");
}

/// A large original arriving on a direct path that falls back to the
/// tunnel is not thrown away. Its part stays (no `AbortBlob`), as after a
/// dropped connection, and once the direct path is back the download is
/// asked for again from where it stopped, not from 0.
#[test]
fn a_download_cut_by_the_tunnel_resumes_on_the_direct_path() {
    let mut host = TestHost::new("devp");
    let id = "bigvideo";
    let total = RELAY_BLOB_CAP + 3 * CHUNK as u64;
    let mut m = Machine::new(base_cfg(Role::Cache, 1), &host, None);
    let mut now = 1000;
    let run = |m: &mut Machine, host: &mut TestHost, now: u64, input: Input| {
        let acts = m.handle(host, now, input);
        // The host writes what it is told to (a part grows).
        for a in &acts {
            if let Action::WriteBlob { id, kind, offset, data, .. } = a {
                let p = host.partial.entry((id.clone(), *kind == BlobKind::Original)).or_default();
                assert_eq!(p.len() as u64, *offset);
                p.extend_from_slice(data);
            }
        }
        acts
    };
    run(&mut m, &mut host, now, Input::PeerUp { peer: "a".into(), device: "deva".into(), kind: "desktop".into(), path: Path::Direct });
    let seen = host.rep.vector().clone();
    let hello = Msg::Hello { lib: "lib".into(), device: "deva".into(), v: seen, h: VClock::new(), digest: String::new(), role: Role::Archive, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false };
    run(&mut m, &mut host, now, Input::Message { peer: "a".into(), msg: hello });
    let acts = run(&mut m, &mut host, now, Input::WantOriginal { id: id.into() });
    assert!(acts.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobWant { offset: 0, .. }, .. })), "{acts:?}");
    run(&mut m, &mut host, now, Input::Message { peer: "a".into(), msg: Msg::BlobStart { id: id.into(), kind: BlobKind::Original, stream: 1, offset: 0, total } });
    for i in 0..2u64 {
        run(&mut m, &mut host, now, Input::Blob { peer: "a".into(), stream: 1, offset: i * CHUNK as u64, data: vec![9u8; CHUNK] });
    }
    let got = host.blob_partial(id, BlobKind::Original);
    assert_eq!(got, 2 * CHUNK as u64);
    // The path falls back to the tunnel: the part is kept.
    let acts = run(&mut m, &mut host, now, Input::Path { peer: "a".into(), path: Path::Tunnel });
    assert!(!acts.iter().any(|a| matches!(a, Action::AbortBlob { .. })), "the part was dropped: {acts:?}");
    // A chunk the holder had already sent on its way is not written, nor does it drop the part.
    let acts = run(&mut m, &mut host, now, Input::Blob { peer: "a".into(), stream: 1, offset: got, data: vec![9u8; CHUNK] });
    assert!(!acts.iter().any(|a| matches!(a, Action::AbortBlob { .. } | Action::WriteBlob { .. })), "{acts:?}");
    assert_eq!(host.blob_partial(id, BlobKind::Original), got);
    // The direct path is back: asked again from where it stopped.
    let mut asked = None;
    let mut input = Input::Path { peer: "a".into(), path: Path::Direct };
    for _ in 0..20 {
        for a in run(&mut m, &mut host, now, input) {
            if let Action::Send { msg: Msg::BlobWant { id: w, offset, .. }, .. } = a {
                if w == id {
                    asked = Some(offset);
                }
            }
        }
        if asked.is_some() {
            break;
        }
        now += 500;
        input = Input::Tick;
    }
    assert_eq!(asked, Some(got), "resumed from the part, not from 0");
}

/// "원본 보내기 잠시 멈춤" (`Config::hold_originals`). A cache that
/// holds a local-only original offers it to no archive and serves it on no
/// path, not even a direct one or for a user request; its preview still goes.
/// The same engine without the hold offers it and serves it.
#[test]
fn held_originals_are_neither_offered_nor_served() {
    for hold in [true, false] {
        let mut host = TestHost::new("devp");
        let id = "newpic01";
        host.blobs.insert((id.into(), true), blob_bytes(id, true, 1).to_vec());
        host.blobs.insert((id.into(), false), blob_bytes(id, false, 1).to_vec());
        host.rep.commit(&[Op::Put { id: id.into(), kind: "i".into(), v: "1|k=1|p".into(), k: None }]).unwrap();
        host.flush();
        let mut m = Machine::new(Config { hold_originals: hold, ..base_cfg(Role::Cache, 1) }, &host, None);
        let now = 1000;
        let run = |m: &mut Machine, host: &mut TestHost, now: u64, input: Input| m.handle(host, now, input);
        run(&mut m, &mut host, now, Input::Changed);
        let seen = host.rep.vector().clone();
        let hello = Msg::Hello { lib: "lib".into(), device: "deva".into(), v: seen, h: VClock::new(), digest: String::new(), role: Role::Archive, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false };
        let mut acts = run(&mut m, &mut host, now, Input::PeerUp { peer: "a".into(), device: "deva".into(), kind: "desktop".into(), path: Path::Direct });
        acts.extend(run(&mut m, &mut host, now, Input::Message { peer: "a".into(), msg: hello }));
        acts.extend(run(&mut m, &mut host, now + 10, Input::Tick));
        let offered = acts.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobOffer { .. }, .. }));
        assert_eq!(offered, !hold, "offered: {acts:?}");
        let want = |kind: BlobKind, user: bool| Input::Message { peer: "a".into(), msg: Msg::BlobWant { id: id.into(), kind, offset: 0, user } };
        let acts = run(&mut m, &mut host, now + 20, want(BlobKind::Original, true));
        let refused = acts.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobNone { reason, .. }, .. } if reason == "tunnel"));
        assert_eq!(refused, hold, "{acts:?}");
        assert_eq!(acts.iter().any(|a| matches!(a, Action::ReadBlob { .. })), !hold, "{acts:?}");
        let acts = run(&mut m, &mut host, now + 30, want(BlobKind::Thumb, false));
        assert!(acts.iter().any(|a| matches!(a, Action::ReadBlob { kind: BlobKind::Thumb, .. })), "the preview goes either way: {acts:?}");
    }
}
