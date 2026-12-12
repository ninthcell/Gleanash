//! Deterministic simulation of the sync machine alone (no store, no net).
//!
//! N devices (3–5, at least one `archive`), each a real `gleanash_core`
//! replica behind an in-memory host with the durability gate (a "disk" copy
//! taken at each flush), talk over a simulated transport that keeps the
//! guarantees of docs/PROTOCOL.md §5/§6.3 and nothing more: per direction,
//! messages in order, blob chunks in order, a message may overtake chunks
//! queued before it but no chunk overtakes an earlier message; a window of
//! chunk bytes (refusals); whole connections lost (everything in flight
//! gone); paths flipping tunnel ↔ direct on each side at different times.
//!
//! Random events: edits / deletes / new items with blobs, crashes that lose
//! non-durable dots, restored backups (rollback → rotation on hello),
//! duplicate device ids (transport `Duplicate`), long absences with small tomb
//! caps (full reconciles), user requests for originals and previews, cache
//! devices evicting originals once acknowledged, fetch_url requests; blobs
//! damaged on arrival (the write after the authenticated transfer) and at
//! rest; items in "locked folders" a device has not opened (its checks say
//! `Unknown`) until it opens them. Hosts check blobs asynchronously.
//!
//! Checked during the run: equal vectors ⇒ equal digests, no `Diverged`, the
//! tunnel policy for every original chunk sent, bounded machine queues and
//! transport windows, blob content on arrival; every `blob_have` marked
//! verified is sent for a copy that is intact; no device evicts an original
//! unless another device holds an intact copy. Checked after a quiet phase
//! (all links up, direct, every folder open): equal vectors and digests
//! everywhere; every archive holds every live item's original and preview
//! (intact, unless damaged where nothing could notice: at rest, or arrived
//! unverifiable before a restart); local-only sets empty (on archives only
//! when there are two or more); an intact copy of every original exists.
//!
//! `simulation_with_damage` also damages replicas (a delta applied without
//! one of its records: equal vectors, different checksums) and checks that
//! every mismatch is repaired by full reconciles, more than once per session
//! where it recurs, without a false `Diverged`.
//!
//! Hearsay: 4–6 devices, so at least two
//! caches; in two seeds of three the devices take turns being on (a "rota"),
//! so an archive's acknowledgement reaches a cache that was not there when it
//! came (`who_has` / `held_by`, also across two caches). Checked: everything a
//! device holds about archives, direct or second-hand, is true of the archives
//! (`check_truth`); `may_evict` is true only on a direct acknowledgement and
//! never on hearsay (`hearsay_common::Tracker::check_evict`); what is shown as
//! only-here stays within the direct set; after the quiet phase the direct
//! set is empty too. The totals print how often hearsay cleared a badge.
//!
//! `SIM_SEEDS` (default 60), `SIM_SEED0`, `SIM_STEPS` (default 3000 random
//! steps of 5 ms) tune the run; `SIM_TRACE=1` prints events.

mod hearsay_common;

use gleanash_core::{Applied, Delta, Dot, Listing, Op, Record, Replica, VClock};
use gleanash_sync::Verdict;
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

const LIMIT: u64 = 160 * 1024;

/// The bytes a blob must have (so corruption or mixing is caught).
fn blob_bytes(id: &str, original: bool) -> Vec<u8> {
    let h = h64(id) ^ if original { 0xabc } else { 0x123 };
    let len = if original { 1 + (h % (300 * 1024)) as usize } else { 100 + (h % 3000) as usize };
    (0..len).map(|i| ((h >> (i % 7)) as u8).wrapping_add((i / 3) as u8)).collect()
}

type BKey = (String, bool);

/// Items in a "locked folder": a device that has not opened it cannot check
/// their blobs.
fn locked(id: &str) -> bool {
    h64(id) % 5 == 0
}

struct SimHost {
    rep: Replica,
    disk: Replica,
    blobs: BTreeMap<BKey, Vec<u8>>,
    partial: BTreeMap<BKey, Vec<u8>>,
    base: String,
    rotations: u32,
    /// The locked folders are open here.
    opened: bool,
    /// The disk is full until this time (0: not full): receiving is refused
    /// as the desktop store refuses it.
    full_until: u64,
    /// Only files do not fit until this time (the replica has room: the web
    /// app's `file_space_ok`); 0: they do.
    files_full_until: u64,
    /// "Recently deleted": the last live
    /// versions of records that died here.
    kept: BTreeMap<String, Vec<gleanash_core::Version>>,
}

impl SimHost {
    fn flush(&mut self) {
        let c = self.rep.counter();
        self.rep.mark_durable(c);
        self.disk = self.rep.clone();
    }
    /// What the desktop / web host does: open the bytes with the item's key.
    fn verdict(&self, id: &str, original: bool, bytes: &[u8]) -> Verdict {
        if !self.rep.record(id).is_some_and(|r| r.is_live()) || (locked(id) && !self.opened) {
            return Verdict::Unknown;
        }
        if bytes == blob_bytes(id, original) {
            Verdict::Good
        } else {
            Verdict::Bad
        }
    }
}

/// The identity of an item's file key (one key per item in this simulation).
fn fk_of(id: &str) -> String {
    format!("fk-{id}")
}

fn ce(e: gleanash_core::Error) -> HostError {
    HostError::Core(e)
}

impl Host for SimHost {
    fn hello(&self) -> HelloInfo {
        let r = &self.rep;
        HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() }
    }
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError> {
        self.rep.delta_for(peer).map_err(ce)
    }
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
        if self.full_until > 0 {
            return Err(HostError::Other("no space".into()));
        }
        self.rep.apply_delta(d).map_err(ce)
    }
    fn space_ok(&self) -> bool {
        self.full_until == 0
    }
    fn file_space_ok(&self) -> bool {
        self.full_until == 0 && self.files_full_until == 0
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
        if self.full_until > 0 {
            return Err(HostError::Other("no space".into()));
        }
        self.rep.apply_full(l, fetched).map_err(ce)
    }
    fn vector(&self) -> VClock {
        self.rep.vector().clone()
    }
    fn lost_wants(&self, l: &Listing) -> Vec<Dot> {
        self.rep.lost_wants(l)
    }
    fn restore_lost(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        if self.full_until > 0 {
            return Err(HostError::Other("no space".into()));
        }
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
    fn missing_blobs(&self, kind: BlobKind) -> Vec<String> {
        let o = kind == BlobKind::Original;
        self.rep
            .records()
            .filter(|r| r.kind == "i" && r.is_live() && !r.vers.iter().all(|x| x.v.contains("noblob")))
            .filter(|r| !self.blobs.contains_key(&(r.id.clone(), o)))
            .map(|r| r.id.clone())
            .collect()
    }
    fn readable(&self, id: &str) -> bool {
        self.opened || !locked(id)
    }
}

#[derive(Clone, Debug)]
enum Item {
    Msg(String),
    Chunk { stream: u32, offset: u64, data: Vec<u8> },
}

#[derive(Default)]
struct Dir {
    msgs: VecDeque<(u64, u64, String)>,
    chunks: VecDeque<(u64, u64, u32, u64, Vec<u8>)>,
    chunk_bytes: usize,
}

struct Link {
    up: bool,
    /// Each side's view of the path: [side a, side b].
    path: [Path; 2],
    down_until: u64,
    /// a→b and b→a.
    dir: [Dir; 2],
    /// Pending path changes: (time, side, path).
    flips: Vec<(u64, usize, Path)>,
    /// Peer names each side knows the other by (set at PeerUp).
    names: [String; 2],
    /// stream → (id, original, total), per direction (from BlobStart).
    streams: [BTreeMap<u32, (String, bool, u64)>; 2],
    /// Last BlobWant user flag per (id, original), per direction of the want.
    user: [BTreeMap<BKey, bool>; 2],
}

struct Dev {
    host: SimHost,
    m: Machine,
    cfg: Config,
    role: Role,
    kind: &'static str,
    state: Option<String>,
    gen: u32,
    alive: bool,
    absent_until: u64,
    flush_at: Option<u64>,
    backups: Vec<Replica>,
    fetch_req: u64,
    /// No local writes while the device id is still this one (rolled back).
    frozen: Option<String>,
    /// Machine incarnation (checks in flight for an older one are lost).
    life: u32,
    /// Who is sending each blob being received (from its `blob_start`).
    src: BTreeMap<BKey, usize>,
    lo_before: BTreeSet<String>,
}

#[derive(Default, Debug)]
struct Stats {
    msgs: u64,
    chunks: u64,
    chunk_bytes: u64,
    refused: u64,
    edits: u64,
    crashes: u64,
    rollbacks: u64,
    duplicates: u64,
    rotations: u64,
    link_drops: u64,
    flips: u64,
    fulls: u64,
    evictions: u64,
    user_wants: u64,
    blobs_done: u64,
    fetches: u64,
    fetch_done: u64,
    errors: u64,
    tunnel_original_bytes: u64,
    tunnel_refusals: u64,
    hello_rotations: u64,
    corrupt_arrivals: u64,
    corrupt_at_rest: u64,
    checks: u64,
    verified_haves: u64,
    unverified_haves: u64,
    damages: u64,
    /// Most full-reconcile repairs one machine (one session) asked for.
    max_session_repairs: u64,
    disk_fulls: u64,
    file_disk_fulls: u64,
    space_refusals: u64,
    /// `Note::BlobNoSpace` told to a user waiting for an original.
    no_space_notes: u64,
    restores: u64,
    archives_lost: u64,
    /// Originals caches evicted on the lost archive's word after it died
    /// (the copy the evicting cache dropped was the last one).
    lost_after_archive: u64,
    /// Of those, evicted when the cache had not seen that archive for the
    /// window (`Config::archive_seen_ms`) or longer: what OBLIGATIONS N2 forbids.
    lost_stale: u64,
    /// Hearsay: see `hearsay_common`.
    hs: hearsay_common::HearsayStats,
    /// Rota slots (a new set of devices on), F2 checks made.
    slots: u64,
    f2_checks: u64,
    heard_ids_checked: u64,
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
    violations: Vec<String>,
    trace: bool,
    max_sizes: Sizes,
    errors: Vec<String>,
    /// Blob checks in flight: (due, device, life, id, original).
    checks: Vec<(u64, usize, u32, String, bool)>,
    /// Copies damaged where no check could notice (at rest; or kept as
    /// `Unknown` on arrival): allowed to stay damaged.
    rotten: BTreeSet<(usize, BKey)>,
    /// Blobs of which a damaged copy ever existed: a download may arrive
    /// with their wrong bytes (or a prefix of them, resumed from another
    /// holder), and must then fail its check.
    rotten_ever: BTreeSet<BKey>,
    /// (device, original id) that sent a verified `blob_have`: never damaged
    /// later (that would be a disk failure after the fact, which no protocol
    /// can undo).
    vouched: BTreeSet<(usize, String)>,
    /// Replica damage events (simulation_with_damage).
    damage: bool,
    /// The archive was lost and rebuilt (once per run), and the originals
    /// that went with it (on no other device).
    rebuilt: bool,
    lost_originals: BTreeSet<String>,
    lost_blobs: BTreeSet<BKey>,
    lost_ids: BTreeSet<String>,
    acked_by_lost: BTreeSet<(usize, String)>,
    /// `Config::archive_seen_ms` of every device.
    seen_ms: u64,
    /// `SIM_OLD_EVICT=1`: caches evict on any archive acknowledgement for
    /// the key, as before the rule of §4.3 (the mutation that must be caught).
    old_evict: bool,
    /// Every `blob_want` for an original: (asking device, item).
    asked: Vec<(usize, String)>,
    /// Devices that are on now (the app open). A link only comes up between
    /// two that are; in a "rota" run they take turns (see `rota_slot`), so a
    /// cache often meets an archive when another cache is not around and
    /// another cache meets the first without the archive: acknowledgements
    /// then travel by hearsay.
    online: Vec<bool>,
    rota: bool,
    slot_end: u64,
    /// Dots an archive had applied (and so advertised: this host's applied
    /// dots count as durable) and later lost to a crash, a restored backup or
    /// its disk: hearsay and the direct vector may name them.
    lost_v: VClock,
    /// What hearsay did (shown vs direct local-only sets, crossings).
    track: hearsay_common::Tracker,
}

/// `Machine::may_evict` before OBLIGATIONS N2: an archive's
/// acknowledgement for the key, whether or not that archive was seen lately.
fn old_may_evict(m: &Machine, id: &str, fk: &str) -> bool {
    let st = m.state();
    !fk.is_empty() && !st.vouched.contains(id) && st.acks.get(id).is_some_and(|w| w.values().any(|k| k == fk))
}

fn peer_name(i: usize, gen: u32) -> String {
    format!("p{i}g{gen}")
}

impl World {
    fn new(seed: u64, n: usize, seen_ms: u64) -> World {
        let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 0x77);
        let caps = [3usize, 8, 40, 100_000];
        let mut devs = vec![];
        let archives = 1 + rng.below(2) as usize;
        for i in 0..n {
            let base = format!("d{i}");
            let mut rep = Replica::new("lib", base.clone());
            rep.set_tomb_cap(caps[rng.below(4) as usize]);
            rep.set_gated(true);
            rep.track_deaths(true);
            let role = if i < archives { Role::Archive } else { Role::Cache };
            let kind = if role == Role::Archive || rng.chance(0.3) { "desktop" } else { "web" };
            let cfg = Config {
                role,
                tunnel_original_limit: LIMIT,
                can_fetch: kind == "desktop",
                retry_ms: 1500,
                retry_max_ms: 12_000,
                stall_ms: 8_000,
                seed: seed ^ i as u64,
                backfill_previews: rng.chance(0.3),
                archive_seen_ms: seen_ms,
                ..Config::default()
            };
            let opened = rng.chance(0.5);
            let host = SimHost { disk: rep.clone(), rep, blobs: BTreeMap::new(), partial: BTreeMap::new(), base, rotations: 0, opened, full_until: 0, files_full_until: 0, kept: BTreeMap::new() };
            let m = Machine::new(cfg.clone(), &host, None);
            devs.push(Dev { host, m, cfg, role, kind, state: None, gen: 0, alive: true, absent_until: 0, flush_at: None, backups: vec![], fetch_req: 0, frozen: None, life: 0, src: BTreeMap::new(), lo_before: BTreeSet::new() });
        }
        let mut links = BTreeMap::new();
        for a in 0..n {
            for b in a + 1..n {
                links.insert((a, b), Link { up: false, path: [Path::Tunnel; 2], down_until: 0, dir: [Dir::default(), Dir::default()], flips: vec![], names: [String::new(), String::new()], streams: [BTreeMap::new(), BTreeMap::new()], user: [BTreeMap::new(), BTreeMap::new()] });
            }
        }
        World { seed, rng, now: 1_000, devs, links, next_item: 0, nonce: 0, stats: Stats::default(), violations: vec![], trace: std::env::var("SIM_TRACE").is_ok(), max_sizes: Sizes::default(), errors: vec![], checks: vec![], rotten: BTreeSet::new(), rotten_ever: BTreeSet::new(), vouched: BTreeSet::new(), damage: false, rebuilt: false, lost_originals: BTreeSet::new(), lost_blobs: BTreeSet::new(), lost_ids: BTreeSet::new(), acked_by_lost: BTreeSet::new(), seen_ms, old_evict: std::env::var("SIM_OLD_EVICT").is_ok_and(|v| v == "1"), asked: vec![], online: vec![true; n], rota: false, slot_end: 0, lost_v: VClock::new(), track: hearsay_common::Tracker::new(n) }
    }

    fn fail(&self, what: String) -> ! {
        panic!("seed {} t={}: {what}\nstats {:?}\nerrors {:?}", self.seed, self.now, self.stats, self.errors.iter().take(10).collect::<Vec<_>>());
    }

    /// Feed an input to device i and carry out the resulting actions (and
    /// their completion inputs) at once.
    fn feed(&mut self, i: usize, input: Input) {
        let mut q = VecDeque::from([input]);
        while let Some(inp) = q.pop_front() {
            if !self.devs[i].alive {
                return;
            }
            let now = self.now;
            let d = &mut self.devs[i];
            // The local-only set the machine decided with (it may change
            // later in the same call, after a chunk was let through).
            d.lo_before = d.m.local_only_direct().clone();
            let acts = d.m.handle(&mut d.host, now, inp);
            self.stats.max_session_repairs = self.stats.max_session_repairs.max(d.m.stats().repairs);
            let s = d.m.sizes();
            let ms = &mut self.max_sizes;
            ms.serve_per_peer = ms.serve_per_peer.max(s.serve_per_peer);
            ms.reads_per_peer = ms.reads_per_peer.max(s.reads_per_peer);
            ms.held_per_peer = ms.held_per_peer.max(s.held_per_peer);
            ms.wants_in_flight_per_peer = ms.wants_in_flight_per_peer.max(s.wants_in_flight_per_peer);
            ms.incoming_streams = ms.incoming_streams.max(s.incoming_streams);
            ms.fetch_queue_per_peer = ms.fetch_queue_per_peer.max(s.fetch_queue_per_peer);
            ms.owe_fetch_per_peer = ms.owe_fetch_per_peer.max(s.owe_fetch_per_peer);
            let mut refused_peers: BTreeSet<String> = BTreeSet::new();
            let before = q.len();
            for a in acts {
                self.act(i, a, &mut q, &mut refused_peers);
            }
            {
                let h = &self.devs[i].host.rep;
                self.track.observe(i, &self.devs[i].m, &|id| h.record(id).map(|r| r.vers.iter().map(|x| x.dot.clone()).collect()).unwrap_or_default());
            }
            // Refusals first, before any other input (no later chunk of that peer
            // may go out while the machine does not know).
            let added: Vec<Input> = q.drain(before..).collect();
            let (refusals, rest): (Vec<Input>, Vec<Input>) = added.into_iter().partition(|x| matches!(x, Input::BlobRefused { .. }));
            for x in refusals.into_iter().rev() {
                q.push_front(x);
            }
            q.extend(rest);
        }
    }

    fn link_of(&self, i: usize, peer: &str) -> Option<((usize, usize), usize)> {
        for (&(a, b), l) in &self.links {
            if !l.up {
                continue;
            }
            if a == i && l.names[0] == peer {
                return Some(((a, b), 0));
            }
            if b == i && l.names[1] == peer {
                return Some(((a, b), 1));
            }
        }
        None
    }

    fn act(&mut self, i: usize, a: Action, q: &mut VecDeque<Input>, refused: &mut BTreeSet<String>) {
        match a {
            Action::Send { peer, msg } => {
                let Some((lk, side)) = self.link_of(i, &peer) else { return };
                let delay = 1 + self.rng.below(if self.links[&lk].path[side] == Path::Direct { 8 } else { 40 });
                let l = self.links.get_mut(&lk).unwrap();
                match &msg {
                    Msg::BlobStart { id, kind, stream, total, .. } => {
                        l.streams[side].insert(*stream, (id.clone(), *kind == BlobKind::Original, *total));
                    }
                    Msg::BlobWant { id, kind, user, .. } => {
                        if *kind == BlobKind::Original {
                            self.asked.push((i, id.clone()));
                        }
                        l.user[side].insert((id.clone(), *kind == BlobKind::Original), *user);
                    }
                    Msg::BlobNone { reason, .. } if reason == "tunnel" => self.stats.tunnel_refusals += 1,
                    Msg::BlobHave { id, kind, verified, .. } => {
                        let o = *kind == BlobKind::Original;
                        if *verified {
                            self.stats.verified_haves += 1;
                            // A verified acknowledgment is a promise: this copy is intact.
                            if self.devs[i].host.blobs.get(&(id.clone(), o)).map(|b| &b[..]) != Some(&blob_bytes(id, o)[..]) {
                                self.fail(format!("dev {i} acknowledged {id} {kind:?} as verified but its copy is not intact"));
                            }
                            if o {
                                self.vouched.insert((i, id.clone()));
                            }
                        } else {
                            self.stats.unverified_haves += 1;
                        }
                    }
                    Msg::FullReq {} | Msg::FullEnd { .. } => self.stats.fulls += matches!(msg, Msg::FullEnd { .. }) as u64,
                    _ => {}
                }
                let json = serde_json::to_string(&msg).unwrap();
                if let Ok(w) = std::env::var("SIM_WATCH") {
                    if json.contains(&format!("\"{w}\"")) {
                        eprintln!("t={} dev {i} -> {peer}: {}", self.now, &json[..json.len().min(160)]);
                    }
                }
                let d = &mut l.dir[side];
                let ready = d.msgs.back().map_or(0, |m| m.0).max(self.now + delay);
                self.nonce += 1;
                d.msgs.push_back((ready, self.nonce, json));
                self.stats.msgs += 1;
            }
            Action::SendBlob { peer, stream, offset, data } => {
                if refused.contains(&peer) {
                    self.stats.refused += 1;
                    q.push_back(Input::BlobRefused { peer, stream, offset, data });
                    return;
                }
                let Some((lk, side)) = self.link_of(i, &peer) else { return };
                let role = self.devs[i].role;
                let mut lo = self.devs[i].m.local_only_direct().clone();
                lo.extend(self.devs[i].lo_before.iter().cloned());
                let l = self.links.get_mut(&lk).unwrap();
                let d = &mut l.dir[side];
                if d.chunk_bytes > 0 && d.chunk_bytes + data.len() > 256 * 1024 {
                    refused.insert(peer.clone());
                    self.stats.refused += 1;
                    q.push_back(Input::BlobRefused { peer, stream, offset, data });
                    return;
                }
                // Decision 4, checked independently of the machine.
                if l.path[side] == Path::Tunnel {
                    if let Some((id, true, total)) = l.streams[side].get(&stream).cloned() {
                        self.stats.tunnel_original_bytes += data.len() as u64;
                        let user = l.user[1 - side].get(&(id.clone(), true)).copied().unwrap_or(false);
                        if !user && !(role == Role::Cache && total <= LIMIT && lo.contains(&id)) {
                            self.violations.push(format!("dev {i} sent original {id} ({total} B, user {user}) through the tunnel"));
                        }
                    }
                }
                let ready = d.chunks.back().map_or(0, |m| m.0).max(self.now + 1 + self.rng.below(10));
                self.nonce += 1;
                let d = &mut self.links.get_mut(&lk).unwrap().dir[side];
                d.chunk_bytes += data.len();
                d.chunks.push_back((ready, self.nonce, stream, offset, data));
                self.stats.chunks += 1;
            }
            Action::ReadBlob { peer, stream, id, kind, offset, len } => {
                let k = (id, kind == BlobKind::Original);
                let data = match self.devs[i].host.blobs.get(&k) {
                    Some(b) if (offset as usize) < b.len() => Ok(b[offset as usize..(offset as usize + len).min(b.len())].to_vec()),
                    _ => Err("missing".to_string()),
                };
                q.push_back(Input::BlobRead { peer, stream, offset, data });
            }
            Action::WriteBlob { id, kind, offset, data, .. } => {
                let k = (id.clone(), kind == BlobKind::Original);
                let full = self.devs[i].host.full_until > 0 || self.devs[i].host.files_full_until > 0;
                let p = self.devs[i].host.partial.entry(k).or_default();
                if full {
                    self.stats.space_refusals += 1;
                    q.push_back(Input::BlobWriteFailed { id, kind, error: "no space".into() });
                } else if p.len() as u64 != offset {
                    q.push_back(Input::BlobWriteFailed { id, kind, error: format!("offset {offset} != {}", p.len()) });
                } else {
                    p.extend_from_slice(&data);
                }
            }
            Action::FinishBlob { id, kind, total } => {
                let k = (id.clone(), kind == BlobKind::Original);
                let mut p = self.devs[i].host.partial.remove(&k).unwrap_or_default();
                if p.len() as u64 != total {
                    q.push_back(Input::BlobStored { id, kind, result: Err("short".into()), verdict: Verdict::Unknown, fk: String::new() });
                } else {
                    // The transport authenticates every chunk: what arrived is
                    // what was sent (the sender's copy may be damaged at rest).
                    if p != blob_bytes(&id, k.1) && !self.rotten_ever.contains(&k) {
                        self.fail(format!("dev {i}: blob {id} {kind:?} arrived with wrong content"));
                    }
                    // Damaged on its way to disk now and then.
                    if self.rng.chance(0.04) && !p.is_empty() {
                        let at = self.rng.below(p.len() as u64) as usize;
                        p[at] ^= 0x5a;
                        self.stats.corrupt_arrivals += 1;
                    }
                    let host = &mut self.devs[i].host;
                    let verdict = host.verdict(&id, k.1, &p);
                    // A cache counts an original that came from an archive and
                    // opened here as safe there: that archive vouched for it.
                    if let Some(&s) = self.devs[i].src.get(&k) {
                        if verdict == Verdict::Good && k.1 && self.devs[s].role == Role::Archive {
                            self.vouched.insert((s, id.clone()));
                        }
                    }
                    let host = &mut self.devs[i].host;
                    if verdict != Verdict::Bad {
                        if p != blob_bytes(&id, k.1) {
                            self.rotten.insert((i, k.clone()));
                            self.rotten_ever.insert(k.clone()); // kept: nothing here could tell
                        } else {
                            self.rotten.remove(&(i, k.clone()));
                        }
                        host.blobs.insert(k, p);
                    }
                    self.stats.blobs_done += 1;
                    let fk = if verdict == Verdict::Good { fk_of(&id) } else { String::new() };
                    q.push_back(Input::BlobStored { id, kind, result: Ok(()), verdict, fk });
                }
            }
            Action::AbortBlob { id, kind } => {
                self.devs[i].host.partial.remove(&(id, kind == BlobKind::Original));
            }
            Action::VerifyBlob { id, kind } => {
                // Asynchronous: the host reads and decrypts the whole file.
                self.stats.checks += 1;
                let due = self.now + self.rng.below(60);
                let life = self.devs[i].life;
                self.checks.push((due, i, life, id, kind == BlobKind::Original));
            }
            Action::DropBlob { id, kind } => {
                let k = (id, kind == BlobKind::Original);
                self.devs[i].host.blobs.remove(&k);
                self.rotten.remove(&(i, k));
            }
            Action::Flush => {
                let t = self.now + self.rng.below(12);
                let d = &mut self.devs[i];
                d.flush_at = Some(d.flush_at.map_or(t, |x| x.min(t)));
            }
            Action::Reconnect { device } => {
                if self.trace {
                    eprintln!("t={} dev {i} reconnects as {device}", self.now);
                }
                self.stats.rotations += 1;
                if self.devs[i].frozen.take().is_some() {
                    self.stats.hello_rotations += 1;
                }
                self.drop_links(i, true);
                self.devs[i].gen += 1;
            }
            Action::Fetch { peer, req, url, id } => {
                // The "web": make the item here, then answer.
                self.create_item(i, Some(id), &url);
                q.push_back(Input::Changed);
                q.push_back(Input::FetchDone { peer, req, error: None });
            }
            Action::SaveState { json } => self.devs[i].state = Some(json),
            // Range previews (B'1) are tested in tests/range.rs; the simulation never asks for one.
            Action::RangeData { .. } | Action::RangeFailed { .. } => {}
            Action::Note { note } => match note {
                Note::Diverged { device } => self.fail(format!("dev {i}: diverged from {device}")),
                Note::Error { text } => {
                    self.stats.errors += 1;
                    if self.trace {
                        eprintln!("t={} dev {i} error: {text}", self.now);
                    }
                    self.errors.push(format!("dev {i}: {text}"));
                }
                Note::FetchDone { .. } => self.stats.fetch_done += 1,
                Note::BlobNoSpace { .. } => self.stats.no_space_notes += 1,
                _ => {}
            },
        }
    }

    /// Take device i off every link (both sides learn it), clearing what is in flight.
    fn drop_links(&mut self, i: usize, silent_self: bool) {
        let keys: Vec<(usize, usize)> = self.links.keys().cloned().filter(|(a, b)| *a == i || *b == i).collect();
        for k in keys {
            self.link_down(k, if silent_self { Some(i) } else { None });
            let l = self.links.get_mut(&k).unwrap();
            l.down_until = self.now + 50 + self.rng.below(400);
        }
    }

    fn link_down(&mut self, k: (usize, usize), skip: Option<usize>) {
        let l = self.links.get_mut(&k).unwrap();
        if !l.up {
            return;
        }
        l.up = false;
        l.dir = [Dir::default(), Dir::default()];
        l.flips.clear();
        l.streams = [BTreeMap::new(), BTreeMap::new()];
        let names = l.names.clone();
        for (side, dev) in [(0, k.0), (1, k.1)] {
            if Some(dev) != skip {
                self.feed(dev, Input::PeerDown { peer: names[side].clone() });
            }
        }
    }

    fn link_up(&mut self, k: (usize, usize), direct: bool) {
        let (a, b) = k;
        if !self.devs[a].alive || !self.devs[b].alive || !self.online[a] || !self.online[b] || self.now < self.devs[a].absent_until || self.now < self.devs[b].absent_until {
            return;
        }
        let path = if direct { Path::Direct } else { Path::Tunnel };
        let (na, nb) = (peer_name(b, self.devs[b].gen), peer_name(a, self.devs[a].gen));
        {
            let l = self.links.get_mut(&k).unwrap();
            l.up = true;
            l.path = [path; 2];
            l.names = [na.clone(), nb.clone()];
        }
        let (da, db) = (self.devs[b].host.rep.device().to_string(), self.devs[a].host.rep.device().to_string());
        let (ka, kb) = (self.devs[b].kind.to_string(), self.devs[a].kind.to_string());
        self.feed(a, Input::PeerUp { peer: na, device: da, kind: ka, path });
        self.feed(b, Input::PeerUp { peer: nb, device: db, kind: kb, path });
    }

    fn deliver(&mut self) {
        let keys: Vec<(usize, usize)> = self.links.keys().cloned().collect();
        for k in keys {
            for side in [0usize, 1] {
                for _ in 0..24 {
                    let l = &self.links[&k];
                    if !l.up {
                        break;
                    }
                    let d = &l.dir[side];
                    let m_ok = d.msgs.front().is_some_and(|m| m.0 <= self.now);
                    let c_ok = d.chunks.front().is_some_and(|c| c.0 <= self.now && d.msgs.front().map_or(true, |m| m.1 > c.1));
                    let pick_msg = match (m_ok, c_ok) {
                        (false, false) => break,
                        (true, false) => true,
                        (false, true) => false,
                        (true, true) => self.rng.chance(0.5),
                    };
                    let to = if side == 0 { k.1 } else { k.0 };
                    let from_name = l.names[1 - side].clone();
                    let l = self.links.get_mut(&k).unwrap();
                    let item = if pick_msg {
                        let m = l.dir[side].msgs.pop_front().unwrap();
                        Item::Msg(m.2)
                    } else {
                        let c = l.dir[side].chunks.pop_front().unwrap();
                        l.dir[side].chunk_bytes -= c.4.len();
                        Item::Chunk { stream: c.2, offset: c.3, data: c.4 }
                    };
                    match item {
                        Item::Msg(json) => {
                            let msg: Msg = serde_json::from_str(&json).unwrap();
                            if let Msg::BlobStart { id, kind, .. } = &msg {
                                let from = if side == 0 { k.0 } else { k.1 };
                                self.devs[to].src.insert((id.clone(), *kind == BlobKind::Original), from);
                            }
                            if matches!(msg, Msg::HeldBy { .. }) {
                                let from = if side == 0 { k.0 } else { k.1 };
                                let before = hearsay_common::Tracker::snapshot(&self.devs[to].m);
                                self.feed(to, Input::Message { peer: from_name, msg });
                                self.track.held_by(to, &before, &self.devs[to].m, &self.devs[from].m);
                                self.check_truth(Some(to));
                            } else {
                                self.feed(to, Input::Message { peer: from_name, msg });
                            }
                        }
                        Item::Chunk { stream, offset, data } => {
                            self.stats.chunk_bytes += data.len() as u64;
                            self.feed(to, Input::Blob { peer: from_name, stream, offset, data });
                        }
                    }
                }
            }
        }
    }

    fn create_item(&mut self, i: usize, id: Option<String>, extra: &str) {
        let id = id.unwrap_or_else(|| {
            self.next_item += 1;
            format!("item{}", self.next_item)
        });
        let noblob = self.rng.chance(0.05);
        if !noblob {
            let h = &mut self.devs[i].host;
            h.blobs.insert((id.clone(), true), blob_bytes(&id, true));
            h.blobs.insert((id.clone(), false), blob_bytes(&id, false));
        }
        self.nonce += 1;
        let v = format!("{:x}|{}|{}{}", self.nonce, i, if noblob { "noblob" } else { "" }, extra);
        self.commit(i, vec![Op::Put { id, kind: "i".into(), v, k: None }]);
    }

    fn commit(&mut self, i: usize, ops: Vec<Op>) {
        if self.devs[i].frozen.as_deref() == Some(self.devs[i].host.rep.device()) || self.devs[i].host.full_until > 0 {
            return; // (a full store refuses the commit before applying it)
        }
        loop {
            match self.devs[i].host.rep.commit(&ops) {
                Ok(_) => break,
                Err(gleanash_core::Error::NeedRotation) => {
                    self.devs[i].host.rotate().unwrap();
                    self.feed(i, Input::Rotated);
                }
                Err(e) => self.fail(format!("commit: {e}")),
            }
        }
        self.stats.edits += 1;
    }

    fn live_items(&self, i: usize) -> Vec<String> {
        self.devs[i].host.rep.records().filter(|r| r.kind == "i" && r.is_live()).map(|r| r.id.clone()).collect()
    }

    fn crash(&mut self, i: usize, rollback: bool) {
        self.drop_links(i, true);
        let before = self.devs[i].host.rep.vector().clone();
        let d = &mut self.devs[i];
        if rollback && !d.backups.is_empty() {
            let idx = self.rng.below(d.backups.len() as u64) as usize;
            d.host.rep = d.backups[idx].clone();
            d.host.disk = d.host.rep.clone();
            self.stats.rollbacks += 1;
            if self.rng.chance(0.5) {
                // What the desktop store does on open (§11 marker).
                d.host.rotate().unwrap();
            } else {
                // Rotation must come from a peer's hello (§2.6-2); until the
                // id changed, this device must not write (the known limit).
                d.frozen = Some(d.host.rep.device().to_string());
            }
        } else {
            d.host.rep = d.host.disk.clone();
            self.stats.crashes += 1;
        }
        if self.devs[i].role == Role::Archive {
            let after = self.devs[i].host.rep.vector();
            for (dev, k) in before.iter() {
                if after.get(dev) < *k {
                    self.lost_v.raise(dev, *k);
                }
            }
        }
        let d = &mut self.devs[i];
        d.flush_at = None;
        d.life += 1;
        d.m = Machine::new(d.cfg.clone(), &d.host, d.state.as_deref());
        self.track.reset(i);
        // Partials survive a process kill; the machine resumes them. A copy
        // kept unverifiable is not checked again after a restart unless a
        // peer offers it (then it is): it may stay damaged.
        let mine: Vec<BKey> = self.devs[i].host.blobs.keys().filter(|k| self.devs[i].host.blobs[*k] != blob_bytes(&k.0, k.1)).cloned().collect();
        for k in mine {
            self.rotten_ever.insert(k.clone());
            self.rotten.insert((i, k));
        }
    }

    /// A device's copy of a blob damaged at rest. Only where another device
    /// holds an intact copy (else it is simply lost) and not on a device that
    /// vouched for it (then no protocol helps).
    fn rot(&mut self, i: usize) {
        let keys: Vec<BKey> = self.devs[i].host.blobs.keys().cloned().collect();
        if keys.is_empty() {
            return;
        }
        let k = keys[self.rng.below(keys.len() as u64) as usize].clone();
        let good = |d: &Dev| d.host.blobs.get(&k).is_some_and(|b| *b == blob_bytes(&k.0, k.1));
        if self.vouched.contains(&(i, k.0.clone())) || !(0..self.devs.len()).any(|j| j != i && good(&self.devs[j])) {
            return;
        }
        let b = self.devs[i].host.blobs.get_mut(&k).unwrap();
        let at = (h64(&k.0) as usize + self.nonce as usize) % b.len();
        b[at] ^= 0xa5;
        self.nonce += 1;
        self.stats.corrupt_at_rest += 1;
        self.rotten_ever.insert(k.clone());
        self.rotten.insert((i, k));
    }

    /// Silent replica damage: a delta from a peer applied without one of its
    /// records (the vector covers versions this device then lacks).
    fn damage(&mut self, i: usize) {
        let n = self.devs.len();
        let j = (i + 1 + self.rng.below(n as u64 - 1) as usize) % n;
        let Ok(mut d) = self.devs[j].host.rep.delta_for(self.devs[i].host.rep.vector()) else { return };
        if d.records.len() < 2 || self.devs[i].frozen.is_some() {
            return;
        }
        let drop = self.rng.below(d.records.len() as u64) as usize;
        d.records.remove(drop);
        let h = &mut self.devs[i].host;
        if h.rep.apply_delta(&d).is_ok() && h.disk.apply_delta(&d).is_ok() {
            self.stats.damages += 1;
            self.feed(i, Input::Changed);
        }
    }

    fn random_step(&mut self) {
        let n = self.devs.len();
        let i = self.rng.below(n as u64) as usize;
        let r = self.rng.below(1000);
        match r {
            0..=59 => {
                self.create_item(i, None, "");
                self.feed(i, Input::Changed);
            }
            60..=99 => {
                let items = self.live_items(i);
                if !items.is_empty() {
                    let id = items[self.rng.below(items.len() as u64) as usize].clone();
                    self.nonce += 1;
                    let keep = self.devs[i].host.rep.record(&id).map_or(false, |r| r.vers.iter().all(|x| x.v.contains("noblob")));
                    let v = format!("{:x}|{}|{}edit", self.nonce, i, if keep { "noblob" } else { "" });
                    self.commit(i, vec![Op::Put { id, kind: "i".into(), v, k: None }]);
                    self.feed(i, Input::Changed);
                }
            }
            100..=119 => {
                let items = self.live_items(i);
                if !items.is_empty() {
                    let k = 1 + self.rng.below(4);
                    let ops: Vec<Op> = (0..k).map(|_| Op::Delete { id: items[self.rng.below(items.len() as u64) as usize].clone() }).collect();
                    self.commit(i, ops);
                    self.feed(i, Input::Changed);
                }
            }
            120..=124 => {
                // A flush happens by itself now and then; keep a backup.
                self.devs[i].host.flush();
                self.feed(i, Input::Durable);
                if self.rng.chance(0.3) {
                    let b = self.devs[i].host.disk.clone();
                    self.devs[i].backups.push(b);
                }
            }
            125..=129 => {
                let k: Vec<(usize, usize)> = self.links.keys().cloned().collect();
                let lk = k[self.rng.below(k.len() as u64) as usize];
                if self.links[&lk].up {
                    self.stats.link_drops += 1;
                    self.link_down(lk, None);
                    self.links.get_mut(&lk).unwrap().down_until = self.now + 100 + self.rng.below(3000);
                }
            }
            130..=149 => {
                // Path flips, seen by each side at its own time.
                let k: Vec<(usize, usize)> = self.links.keys().cloned().collect();
                let lk = k[self.rng.below(k.len() as u64) as usize];
                let to = if self.rng.chance(0.5) { Path::Direct } else { Path::Tunnel };
                let (t0, t1) = (self.now + self.rng.below(50), self.now + self.rng.below(300));
                let l = self.links.get_mut(&lk).unwrap();
                if l.up {
                    l.flips.push((t0, 0, to));
                    l.flips.push((t1, 1, to));
                    self.stats.flips += 1;
                }
            }
            150..=151 => self.crash(i, false),
            152 => self.crash(i, true),
            153 => {
                if self.devs[i].alive {
                    self.stats.duplicates += 1;
                    self.feed(i, Input::Duplicate);
                }
            }
            154 => {
                // Long absence while others go on (deletes push horizons).
                if self.devs[i].absent_until <= self.now {
                    self.drop_links(i, false);
                    self.devs[i].absent_until = self.now + 3000 + self.rng.below(6000);
                }
            }
            155..=184 => {
                if self.devs[i].role == Role::Cache {
                    let items = self.live_items(i);
                    if !items.is_empty() {
                        let id = items[self.rng.below(items.len() as u64) as usize].clone();
                        self.stats.user_wants += 1;
                        if self.rng.chance(0.5) {
                            self.feed(i, Input::WantOriginal { id });
                        } else {
                            let ids = (0..3).map(|_| items[self.rng.below(items.len() as u64) as usize].clone()).collect();
                            self.feed(i, Input::WantPreviews { ids });
                        }
                    }
                }
            }
            185..=199 => {
                if self.devs[i].role == Role::Cache {
                    let ids: Vec<String> = self.devs[i].host.blobs.keys().filter(|k| k.1).map(|k| k.0.clone()).collect();
                    for id in ids {
                        if !self.old_evict {
                            // Eviction counts an archive's own word only, never hearsay.
                            self.track.check_evict(&format!("dev {i}"), &self.devs[i].m, &id, &fk_of(&id));
                        }
                        let may = if self.old_evict { old_may_evict(&self.devs[i].m, &id, &fk_of(&id)) } else { self.devs[i].m.may_evict(&id, &fk_of(&id)) };
                        if may && self.rng.chance(0.5) {
                            // Never the last intact copy (§6).
                            let k = (id.clone(), true);
                            if !(0..self.devs.len()).any(|j| j != i && self.devs[j].host.blobs.get(&k).is_some_and(|b| *b == blob_bytes(&id, true))) {
                                let by_lost = self.devs[i].m.state().acks.get(&id).is_some_and(|w| !w.is_empty() && w.keys().all(|who| self.lost_ids.contains(who.trim_start_matches("d:"))));
                                if self.acked_by_lost.contains(&(i, id.clone())) || by_lost {
                                    // Acknowledged by the archive that was lost (F1's premise
                                    // broken: G7, OBLIGATIONS N2):
                                    // the cache cannot know it is dead. It may act on its word
                                    // only within the window after it last saw it (a session,
                                    // by its own clock); after that never: that is the rule.
                                    let st = self.devs[i].m.state();
                                    let last = self.lost_ids.iter().filter_map(|d| st.seen.get(&format!("d:{d}")).map(|s| s.at)).max();
                                    let stale = !last.is_some_and(|t| t <= self.now && self.now - t < self.seen_ms);
                                    if stale {
                                        self.stats.lost_stale += 1;
                                        if !self.old_evict {
                                            self.fail(format!("dev {i} evicts {id} on the word of the lost archive, last seen at {last:?}, window {} ms (OBLIGATIONS N2)", self.seen_ms));
                                        }
                                    }
                                    if self.trace {
                                        eprintln!("t={} dev {i} evicts {id} on the lost archive's word (last seen {last:?}, stale {stale})", self.now);
                                    }
                                    self.lost_originals.insert(id.clone());
                                    self.stats.lost_after_archive += 1;
                                } else {
                                    self.fail(format!("dev {i} evicts {id} while no other device holds an intact copy (rebuilt {}, holders {:?})", self.rebuilt, (0..self.devs.len()).map(|j| (j, self.devs[j].role, self.devs[j].host.blobs.get(&k).map(|b| *b == blob_bytes(&id, true)), self.rotten.contains(&(j, k.clone())))).collect::<Vec<_>>()));
                                }
                            }
                            self.devs[i].host.blobs.remove(&k);
                            self.rotten.remove(&(i, k));
                            self.stats.evictions += 1;
                        }
                    }
                }
            }
            200..=204 => {
                if self.devs[i].kind == "web" {
                    self.devs[i].fetch_req += 1;
                    self.next_item += 1;
                    let id = format!("item{}", self.next_item);
                    self.stats.fetches += 1;
                    let req = self.devs[i].fetch_req;
                    self.feed(i, Input::FetchUrl { req, url: format!("https://example.com/{id}"), id });
                }
            }
            205..=214 => self.rot(i),
            215..=217 => {
                if !self.devs[i].host.opened {
                    self.devs[i].host.opened = true; // a folder password entered
                    self.feed(i, Input::Recheck);
                }
            }
            218 => self.devs[i].host.opened = false, // closed again (next session)
            219..=232 if self.damage => self.damage(i),
            235..=238 => self.undo(i),
            239 if !self.rebuilt && self.now > 4000 => self.lose_archive(),
            240..=241 => {
                // Only the files stop fitting (a browser quota hit by a big
                // original): records keep arriving, no file is requested.
                if self.devs[i].host.files_full_until == 0 {
                    self.devs[i].host.files_full_until = self.now + 200 + self.rng.below(3000);
                    self.stats.file_disk_fulls += 1;
                }
            }
            233..=234 => {
                // The disk fills (an archive mid-back-fill, most of the time)
                // and is freed again a while later.
                let j = if self.rng.chance(0.7) { 0 } else { i };
                if self.devs[j].host.full_until == 0 {
                    self.devs[j].host.full_until = self.now + 200 + self.rng.below(3000);
                    self.stats.disk_fulls += 1;
                }
            }
            _ => {}
        }
    }

    /// "되살리기": bring back a record that died
    /// here, as a new put of its last live version, racing whatever the
    /// other devices do (edits, deletes of the same record).
    fn undo(&mut self, i: usize) {
        let h = &mut self.devs[i].host;
        for r in h.rep.take_deaths() {
            h.kept.insert(r.id.clone(), r.vers.clone());
        }
        let dead: Vec<String> = h.kept.keys().filter(|id| !h.rep.record(id).is_some_and(|r| r.is_live())).cloned().collect();
        if dead.is_empty() {
            return;
        }
        let id = dead[self.rng.below(dead.len() as u64) as usize].clone();
        let v = self.devs[i].host.kept.remove(&id).unwrap()[0].v.clone();
        self.stats.restores += 1;
        self.commit(i, vec![Op::Put { id, kind: "i".into(), v, k: None }]);
        self.feed(i, Input::Changed);
    }

    /// The only archive dies with its disk: a
    /// new, empty archive joins under a new id and rebuilds from the other
    /// devices. Originals no other device holds intact are lost (counted, and
    /// excused from the end checks: they are what the UI lists as 원본 없음).
    fn lose_archive(&mut self) {
        if self.devs[0].role != Role::Archive || self.devs.iter().filter(|d| d.role == Role::Archive).count() != 1 {
            return;
        }
        self.rebuilt = true;
        let gone = self.devs[0].host.rep.vector().clone();
        self.lost_v.join(&gone);
        self.drop_links(0, true);
        // Originals and previews whose only intact copy was there (the copies
        // elsewhere, if any, damaged where nothing could notice).
        let lost: Vec<BKey> = self.devs[0].host.blobs.keys().filter(|k| !(1..self.devs.len()).any(|j| self.devs[j].host.blobs.get(*k).is_some_and(|b| *b == blob_bytes(&k.0, k.1)))).cloned().collect();
        for k in lost {
            if k.1 {
                self.lost_originals.insert(k.0.clone());
            }
            self.lost_blobs.insert(k);
        }
        // Its device ids (every rotation), as acknowledgements name them.
        let h = &self.devs[0].host;
        self.lost_ids.insert(h.base.clone());
        for r in 1..=h.rotations {
            self.lost_ids.insert(format!("{}r{r}", h.base));
        }
        // What the caches hold on the dead archive's word.
        for j in 1..self.devs.len() {
            let ids: Vec<String> = self.devs[j].host.blobs.keys().filter(|k| k.1).map(|k| k.0.clone()).collect();
            for id in ids {
                if old_may_evict(&self.devs[j].m, &id, &fk_of(&id)) {
                    self.acked_by_lost.insert((j, id));
                }
            }
        }
        let d = &mut self.devs[0];
        let base = format!("n{}", d.gen + 1);
        let mut rep = Replica::new("lib", base.clone());
        rep.set_tomb_cap(d.host.rep.tomb_cap());
        rep.set_gated(true);
        rep.track_deaths(true);
        d.host = SimHost { disk: rep.clone(), rep, blobs: BTreeMap::new(), partial: BTreeMap::new(), base, rotations: 0, opened: d.host.opened, full_until: 0, files_full_until: 0, kept: BTreeMap::new() };
        d.gen += 1;
        d.state = None;
        d.backups.clear();
        d.frozen = None;
        d.flush_at = None;
        d.life += 1;
        d.src.clear();
        d.m = Machine::new(d.cfg.clone(), &d.host, None);
        self.track.forget(0);
        self.vouched.retain(|(j, _)| *j != 0);
        self.rotten.retain(|(j, _)| *j != 0);
        self.stats.archives_lost += 1;
    }

    /// A new turn of the rota: a few devices are on, the others closed (their
    /// links go down; they keep their stores and go on with local edits).
    /// Mostly two or three on, sometimes everyone.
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
        self.slot_end = self.now + 500 + self.rng.below(1500);
        self.stats.slots += 1;
        for j in 0..n {
            if self.online[j] && !on[j] {
                self.online[j] = false;
                self.drop_links(j, false);
            } else if !self.online[j] && on[j] {
                self.online[j] = true;
                // (its links come up at once)
                let ks: Vec<(usize, usize)> = self.links.keys().cloned().filter(|(a, b)| *a == j || *b == j).collect();
                for kk in ks {
                    self.links.get_mut(&kk).unwrap().down_until = self.now;
                }
            }
        }
    }

    fn timers(&mut self, quiet: bool) {
        let n = self.devs.len();
        if quiet && self.online.iter().any(|o| !o) {
            self.online = vec![true; n];
        }
        if !quiet && self.rota && self.now >= self.slot_end {
            self.rota_slot();
        }
        for i in 0..n {
            let f = self.devs[i].host.full_until;
            if f > 0 && (quiet || f <= self.now) {
                self.devs[i].host.full_until = 0; // space freed
                self.feed(i, Input::Tick);
            }
            let f = self.devs[i].host.files_full_until;
            if f > 0 && (quiet || f <= self.now) {
                self.devs[i].host.files_full_until = 0;
                self.feed(i, Input::Tick);
            }
            if self.devs[i].flush_at.is_some_and(|t| t <= self.now) {
                self.devs[i].flush_at = None;
                self.devs[i].host.flush();
                self.feed(i, Input::Durable);
            }
        }
        let keys: Vec<(usize, usize)> = self.links.keys().cloned().collect();
        for k in keys {
            let due: Vec<(u64, usize, Path)> = {
                let l = self.links.get_mut(&k).unwrap();
                let (due, keep): (Vec<_>, Vec<_>) = l.flips.drain(..).partition(|f| f.0 <= self.now);
                l.flips = keep;
                due
            };
            for (_, side, path) in due {
                let l = self.links.get_mut(&k).unwrap();
                if !l.up || l.path[side] == path {
                    continue;
                }
                l.path[side] = path;
                let name = l.names[side].clone();
                let dev = if side == 0 { k.0 } else { k.1 };
                self.feed(dev, Input::Path { peer: name, path });
            }
            let l = &self.links[&k];
            if !l.up && self.now >= l.down_until {
                let direct = quiet || self.rng.chance(0.6);
                self.link_up(k, direct);
            }
        }
        // Checks finished by the hosts' check threads.
        let (due, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.checks).into_iter().partition(|c| c.0 <= self.now);
        self.checks = keep;
        for (_, i, life, id, o) in due {
            if self.devs[i].life != life || !self.devs[i].alive {
                continue;
            }
            let h = &self.devs[i].host;
            let verdict = match h.blobs.get(&(id.clone(), o)) {
                Some(b) => h.verdict(&id, o, b),
                None => Verdict::Unknown,
            };
            let kind = if o { BlobKind::Original } else { BlobKind::Thumb };
            let fk = if verdict == Verdict::Good { fk_of(&id) } else { String::new() };
            self.feed(i, Input::BlobChecked { id, kind, verdict, fk });
        }
        // Records arrive, folders open: check again what could not be checked.
        if self.now % 400 == 0 {
            for i in 0..n {
                self.feed(i, Input::Recheck);
            }
        }
        for i in 0..n {
            self.feed(i, Input::Tick);
        }
    }

    /// The device a `who` (`d:<device id>`) names: devices are `d<i>`, rotated
    /// `d<i>r<n>`, the rebuilt archive `n<gen>`.
    fn who_dev(&self, who: &str) -> Option<usize> {
        let dev = who.strip_prefix("d:")?;
        (0..self.devs.len()).find(|&j| dev == self.devs[j].host.base || dev.strip_prefix(&self.devs[j].host.base).is_some_and(|r| r.starts_with('r')))
    }

    /// What a device was told, by an archive or second-hand, is true (F2 on
    /// what is shown): every acknowledgement it
    /// holds, `acks` and `heard.acks` alike, names an archive that holds an
    /// intact copy of that original (the archive that died excepted); and the
    /// vectors it holds (`safe_v`, `heard.v`) are covered by what the archives
    /// have or once had and lost to a crash, a backup or their disk (`lost_v`:
    /// this host counts applied dots as durable, so a crash can drop what was
    /// advertised), so a record it shows as on an archive is, or was.
    /// The device checked (all when
    /// None) is the one that just took in a `held_by`.
    fn check_truth(&mut self, only: Option<usize>) {
        let n = self.devs.len();
        let all: Vec<usize> = (0..n).collect();
        let list = only.map(|d| vec![d]).unwrap_or(all);
        let intact = |w: &World, j: usize, id: &str| w.devs[j].host.blobs.get(&(id.to_string(), true)).is_some_and(|b| *b == blob_bytes(id, true));
        for &d in &list {
            if !self.devs[d].alive {
                continue;
            }
            let st = self.devs[d].m.state();
            for (src, acks) in [("acks", &st.acks), ("heard", &st.heard.acks)] {
                for (id, whos) in acks {
                    for who in whos.keys() {
                        self.stats.heard_ids_checked += 1;
                        if self.lost_ids.contains(who.trim_start_matches("d:")) {
                            continue; // the archive that died: nobody could tell (OBLIGATIONS N2)
                        }
                        let Some(j) = self.who_dev(who) else { self.fail(format!("dev {d}: {src} of {id} names {who}, no device of the run")) };
                        if j == d || self.devs[j].role != Role::Archive || !(intact(self, j, id) || self.lost_originals.contains(id)) {
                            self.fail(format!("dev {d}: {src} says {who} (dev {j}, {:?}) holds {id}; its copy: {:?}", self.devs[j].role, self.devs[j].host.blobs.get(&(id.clone(), true)).map(|b| *b == blob_bytes(id, true))));
                        }
                    }
                }
            }
            let mut have = self.lost_v.clone();
            for a in (0..n).filter(|&a| self.devs[a].role == Role::Archive) {
                have.join(self.devs[a].host.rep.vector());
            }
            let st = self.devs[d].m.state();
            for (src, v) in [("safe_v", &st.safe_v), ("heard.v", &st.heard.v)] {
                if !have.dominates(v) {
                    self.fail(format!("dev {d}: {src} {v:?} is beyond what the archives have: {have:?}"));
                }
            }
            self.stats.f2_checks += 1;
        }
    }

    fn check_digests(&self) {
        if self.damage {
            return; // damage makes them differ until it is repaired
        }
        let n = self.devs.len();
        for a in 0..n {
            for b in a + 1..n {
                let (ra, rb) = (&self.devs[a].host.rep, &self.devs[b].host.rep);
                if ra.vector() == rb.vector() && ra.digest() != rb.digest() {
                    self.fail(format!("devs {a} and {b}: equal vectors, different digests"));
                }
            }
        }
    }

    /// The final state is reached: every check that should hold after quiet.
    fn converged(&self) -> Result<(), String> {
        let n = self.devs.len();
        let r0 = &self.devs[0].host.rep;
        for i in 1..n {
            let r = &self.devs[i].host.rep;
            if r.vector() != r0.vector() || r.digest() != r0.digest() {
                return Err(format!("dev {i} not converged with dev 0"));
            }
        }
        let archives: Vec<usize> = (0..n).filter(|&i| self.devs[i].role == Role::Archive).collect();
        // Every device that back-fills previews (archives, and caches with
        // `backfill_previews`, as the desktop app's caches) holds every live
        // item's preview; archives also every original.
        let fillers: Vec<usize> = (0..n).filter(|&i| self.devs[i].role == Role::Archive || self.devs[i].cfg.backfill_previews).collect();
        for id in self.live_items(0) {
            let noblob = r0.record(&id).unwrap().vers.iter().all(|x| x.v.contains("noblob"));
            if noblob || self.lost_originals.contains(&id) {
                continue;
            }
            for &a in &fillers {
                for o in [true, false] {
                    if o && self.devs[a].role != Role::Archive {
                        continue;
                    }
                    let k = (id.clone(), o);
                    if self.lost_blobs.contains(&k) {
                        continue;
                    }
                    let ok = self.devs[a].host.blobs.get(&k).is_some_and(|b| *b == blob_bytes(&id, o) || self.rotten.contains(&(a, k.clone())));
                    if !ok {
                        let holders: Vec<String> = (0..n).map(|j| format!("{j}:{:?}/{}/{}/part{:?}", self.devs[j].role, self.devs[j].host.blobs.contains_key(&(id.clone(), o)), self.devs[j].kind, self.devs[j].host.partial.get(&(id.clone(), o)).map(|p| p.len()))).collect();
                        let st = self.devs[a].m.status(&self.devs[a].host);
                        return Err(format!("dev {a} ({:?}) lacks {id} original={o}; holders", self.devs[a].role) + &format!(" {holders:?}; wanted {} parked {}; peers {:?}", st.wanted, st.parked, st.peers.iter().map(|p| (p.device.clone(), p.path, p.sync, p.transfers.len())).collect::<Vec<_>>()) + &self.devs[a].m.debug_wants());
                    }
                }
            }
        }
        for i in 0..n {
            // An original that went with the lost archive (its copy here damaged where nothing
            // could tell) stays "only here": it cannot be acknowledged anywhere.
            let lo: BTreeSet<String> = self.devs[i].m.local_only().iter().filter(|id| !self.lost_originals.contains(*id)).cloned().collect();
            let expect_empty = self.devs[i].role == Role::Cache || archives.len() >= 2;
            // Progress: once every device meets every other, what a cache only
            // heard of is acknowledged by the archive itself too: the direct
            // set (what is offered, what eviction counts) is empty as well.
            let direct: BTreeSet<String> = self.devs[i].m.local_only_direct().iter().filter(|id| !self.lost_originals.contains(*id)).cloned().collect();
            if expect_empty && !direct.is_empty() {
                let id = direct.iter().next().unwrap().clone();
                let st = self.devs[i].m.state();
                return Err(format!("dev {i} ({:?}) still has {} items only here by direct word (shown {}), e.g. {id}: acks {:?}, heard {:?}; archive 0: {}", self.devs[i].role, direct.len(), lo.len(), st.acks.get(&id), st.heard.acks.get(&id), self.devs[0].m.debug_wants()));
            }
            if expect_empty && !lo.is_empty() {
                let id = lo.iter().next().unwrap().clone();
                let st = self.devs[i].m.state();
                let covered = self.devs[i].host.rep.record(&id).map(|rec| rec.vers.iter().all(|x| st.safe_v.covers(&x.dot)));
                let others: Vec<String> = (0..n).map(|j| format!("{j}:{:?}:{}", self.devs[j].role, self.devs[j].host.blobs.contains_key(&(id.clone(), true)))).collect();
                return Err(format!("dev {i} ({:?}) still has {} local-only items, e.g. {id}: record covered {covered:?}, acked {}, holders {others:?}, safe_v {:?}, v {:?}", self.devs[i].role, lo.len(), st.acked.contains(&id), st.safe_v, self.devs[i].host.rep.vector()) + &format!(" lost_blobs has it: {}; archive 0: {}", self.lost_blobs.contains(&(id.clone(), true)), self.devs[0].m.debug_wants()));
            }
        }
        Ok(())
    }

    fn no_original_lost(&self) {
        let r0 = &self.devs[0].host.rep;
        for id in self.live_items(0) {
            let noblob = r0.record(&id).unwrap().vers.iter().all(|x| x.v.contains("noblob"));
            if !noblob && !self.lost_originals.contains(&id) && !self.devs.iter().any(|d| d.host.blobs.get(&(id.clone(), true)).is_some_and(|b| *b == blob_bytes(&id, true))) {
                self.fail(format!("no intact copy of the original of {id} on any device"));
            }
        }
    }
}

fn run_with(seed: u64, steps: u64, damage: bool, seen_ms: u64) -> (World, u64) {
    let n = 4 + (seed % 3) as usize;
    let mut w = World::new(seed, n, seen_ms);
    w.damage = damage;
    w.rota = seed % 3 != 0;
    for _ in 0..steps {
        for _ in 0..2 {
            w.random_step();
        }
        w.deliver();
        w.timers(false);
        w.now += 5;
        if w.now % 500 == 0 {
            w.check_digests();
            w.check_truth(None);
        }
    }
    // Quiet phase: everyone back, direct paths, every folder open, no more
    // random events.
    for d in w.devs.iter_mut() {
        d.absent_until = 0;
        d.host.opened = true;
    }
    for i in 0..w.devs.len() {
        w.feed(i, Input::Recheck);
    }
    let keys: Vec<(usize, usize)> = w.links.keys().cloned().collect();
    for k in keys {
        let l = w.links.get_mut(&k).unwrap();
        l.down_until = 0;
        l.flips.clear();
        if l.up {
            for s in 0..2 {
                l.flips.push((w.now, s, Path::Direct));
            }
        }
    }
    let t0 = w.now;
    let mut last_err = String::new();
    for step in 0..200_000u64 {
        w.deliver();
        w.timers(true);
        w.now += 5;
        if step % 100 == 0 {
            w.check_digests();
            match w.converged() {
                Ok(()) => {
                    w.no_original_lost();
                    return (w, t0);
                }
                Err(e) => {
                    if w.trace && e.split(';').next() != last_err.split(';').next() {
                        eprintln!("quiet t+{}: {}", w.now - t0, &e[..e.len().min(300)]);
                    }
                    last_err = e
                }
            }
        }
    }
    w.fail(format!("no convergence after the quiet phase: {last_err}"));
}

/// The window of `Config::archive_seen_ms` in the main runs: 0 (only an
/// archive connected now counts; `SIM_SEEN_MS` changes it). A run lasts
/// seconds of simulated time, far less than the real 7 days: with them,
/// every sighting would be fresh and the rule could not show.
fn sim_seen_ms(default: u64) -> u64 {
    std::env::var("SIM_SEEN_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(default)
}

#[test]
fn simulation() {
    let t = sweep(false, 60, sim_seen_ms(0));
    // The only archive was lost and rebuilt (archives_lost below), and no
    // cache dropped an original on the dead archive's word: it was not
    // connected any more, and a sighting counts only within the window
    // (OBLIGATIONS N2). Before the rule, 8
    // seeds lost 14 such originals; `SIM_OLD_EVICT=1 SIM_SEEDS=8` brings the
    // old rule back (15 lost in this version of the run) and this assertion
    // fails.
    assert_eq!((t.lost_stale, t.lost_after_archive), (0, 0), "{t:?}");
    // Hearsay happened: badges cleared on an archive's word passed on by
    // another cache, also across two caches (A→C, C→D, D→B), the claims
    // checked true (`check_truth`) and eviction never took one (`check_evict`).
    assert!(t.hs.cleared > 0 && t.hs.cleared_one_hop > 0 && t.hs.cleared_two_hops > 0 && t.hs.entries_two_hops > 0 && t.hs.hearsay_only_asked > 0 && t.slots > 0 && t.heard_ids_checked > 0, "{t:?}");
    // The new hazards really happened (and were handled).
    assert!(t.corrupt_arrivals > 0 && t.corrupt_at_rest > 0 && t.checks > 0 && t.verified_haves > 0 && t.unverified_haves > 0 && t.evictions > 0, "{t:?}");
    // Disks filled up (an archive mid-back-fill, archive 0 most often) and
    // receiving paused and resumed: the end checks (every archive holds
    // every original, no original lost, nothing evicted without an intact
    // copy elsewhere) held through it.
    assert!(t.disk_fulls > 0, "{t:?}");
    // Files alone stopped fitting now and then (the replica had room): the
    // same end checks held, so no want stayed parked for room that came back.
    assert!(t.file_disk_fulls > 0, "{t:?}");
    // Deleted records brought back (racing edits and deletes elsewhere) and
    // archives lost and rebuilt from the other devices happened; the end
    // checks held (everything converges; the new archive holds every
    // original some device still had).
    assert!(t.restores > 0 && t.archives_lost > 0, "{t:?}");
}

/// Replicas damaged now and then (equal vectors, different checksums): every
/// mismatch is repaired by full reconciles, repeatedly within one session
/// where it recurs, and none is reported as divergence.
#[test]
fn simulation_with_damage() {
    let t = sweep(true, 20, sim_seen_ms(0));
    assert!(t.damages > 0, "{t:?}");
    assert!(t.max_session_repairs >= 2, "no session repaired twice: {t:?}");
}

/// The rule with a window longer than the gaps between sessions in the run
/// (1.5 s simulated: links drop for up to 3 s, devices go away for 3–9 s).
/// A cache may still drop an original on the lost archive's word within
/// the window after it last saw it (it cannot know the archive died: that
/// is the price of the window, `lost_after_archive`), never later
/// (`lost_stale`, checked at each eviction). 8 seeds: 2 lost within the
/// window, none after; with `SIM_OLD_EVICT=1`, 6 lost, 4 of them after the
/// window (caught).
#[test]
fn simulation_archive_window() {
    let t = sweep(false, 20, 1_500);
    assert!(t.archives_lost > 0 && t.evictions > 0, "{t:?}");
    assert_eq!(t.lost_stale, 0, "{t:?}");
}

fn sweep(damage: bool, default_seeds: u64, seen_ms: u64) -> Stats {
    // The runs with damage and the window run take a third of SIM_SEEDS.
    let third = damage || seen_ms > 0;
    let seeds: u64 = std::env::var("SIM_SEEDS").ok().and_then(|s| s.parse().ok()).map_or(default_seeds, |s: u64| if third { (s / 3).max(1) } else { s });
    let seed0: u64 = std::env::var("SIM_SEED0").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let steps: u64 = std::env::var("SIM_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(3000);
    let mut total = Stats::default();
    let mut quiet_ms = vec![];
    let mut max = Sizes::default();
    let t = std::time::Instant::now();
    for seed in seed0..seed0 + seeds {
        let (w, t0) = run_with(seed, steps, damage, seen_ms);
        if !w.violations.is_empty() {
            panic!("seed {seed}: tunnel policy violated: {:?}", &w.violations[..w.violations.len().min(5)]);
        }
        let c = Config::default();
        let s = &w.max_sizes;
        assert!(s.serve_per_peer <= c.serve_streams + c.serve_queue, "seed {seed}: {s:?}");
        assert!(s.reads_per_peer <= c.reads_per_peer, "seed {seed}: {s:?}");
        // Refused chunks re-offered and refused again, plus a read that was in
        // flight: seen once (seed 54, after acks to every peer moved the
        // schedule) at one more than reads + 1. Still bounded by the reads.
        assert!(s.held_per_peer <= c.reads_per_peer + 2, "seed {seed}: {s:?}");
        assert!(s.wants_in_flight_per_peer <= c.user_slots + c.backfill_slots, "seed {seed}: {s:?}");
        assert!(s.incoming_streams <= (w.devs.len() - 1) * (c.user_slots + c.backfill_slots), "seed {seed}: {s:?}");
        assert!(s.fetch_queue_per_peer <= c.fetch_queue + c.fetch_slots, "seed {seed}: {s:?}");
        quiet_ms.push(w.now - t0);
        let st = &w.stats;
        total.hs.add(&w.track.stats);
        for (a, b) in [
            (&mut total.slots, st.slots),
            (&mut total.f2_checks, st.f2_checks),
            (&mut total.heard_ids_checked, st.heard_ids_checked),
            (&mut total.msgs, st.msgs),
            (&mut total.chunks, st.chunks),
            (&mut total.chunk_bytes, st.chunk_bytes),
            (&mut total.refused, st.refused),
            (&mut total.edits, st.edits),
            (&mut total.crashes, st.crashes),
            (&mut total.rollbacks, st.rollbacks),
            (&mut total.duplicates, st.duplicates),
            (&mut total.rotations, st.rotations),
            (&mut total.link_drops, st.link_drops),
            (&mut total.flips, st.flips),
            (&mut total.fulls, st.fulls),
            (&mut total.evictions, st.evictions),
            (&mut total.user_wants, st.user_wants),
            (&mut total.blobs_done, st.blobs_done),
            (&mut total.fetches, st.fetches),
            (&mut total.fetch_done, st.fetch_done),
            (&mut total.errors, st.errors),
            (&mut total.tunnel_original_bytes, st.tunnel_original_bytes),
            (&mut total.tunnel_refusals, st.tunnel_refusals),
            (&mut total.hello_rotations, st.hello_rotations),
            (&mut total.corrupt_arrivals, st.corrupt_arrivals),
            (&mut total.corrupt_at_rest, st.corrupt_at_rest),
            (&mut total.checks, st.checks),
            (&mut total.verified_haves, st.verified_haves),
            (&mut total.unverified_haves, st.unverified_haves),
            (&mut total.damages, st.damages),
            (&mut total.disk_fulls, st.disk_fulls),
            (&mut total.restores, st.restores),
            (&mut total.archives_lost, st.archives_lost),
            (&mut total.lost_after_archive, st.lost_after_archive),
            (&mut total.lost_stale, st.lost_stale),
            (&mut total.space_refusals, st.space_refusals),
            (&mut total.file_disk_fulls, st.file_disk_fulls),
        ] {
            *a += b;
        }
        total.max_session_repairs = total.max_session_repairs.max(st.max_session_repairs);
        max.serve_per_peer = max.serve_per_peer.max(s.serve_per_peer);
        max.reads_per_peer = max.reads_per_peer.max(s.reads_per_peer);
        max.held_per_peer = max.held_per_peer.max(s.held_per_peer);
        max.incoming_streams = max.incoming_streams.max(s.incoming_streams);
        max.wants_in_flight_per_peer = max.wants_in_flight_per_peer.max(s.wants_in_flight_per_peer);
    }
    quiet_ms.sort();
    let hs = &total.hs;
    eprintln!(
        "hearsay over {seeds} seeds ({:.1} per seed): badges cleared by hearsay {} (one crossing {}, two or more {}, of those with an original's acknowledgement heard {}); acknowledgements kept second-hand: one crossing {}, two or more {}; evictions asked on hearsay alone {} (refused), {} true on a direct word",
        hs.cleared as f64 / seeds as f64, hs.cleared, hs.cleared_one_hop, hs.cleared_two_hops, hs.cleared_with_ack, hs.entries_one_hop, hs.entries_two_hops, hs.hearsay_only_asked, hs.evict_true_direct
    );
    eprintln!(
        "{}{seeds} seeds × {steps} steps in {:.1} s; quiet-phase convergence (simulated ms) median {} max {}; totals {total:?}; max queues {max:?}",
        if damage { "with damage: " } else { "" },
        t.elapsed().as_secs_f64(),
        quiet_ms[quiet_ms.len() / 2],
        quiet_ms[quiet_ms.len() - 1]
    );
    total
}

/// A host whose checksum disagrees at equal vectors: one full reconcile,
/// then a loud `Diverged` (never silent, §2.4).
///
/// Its replicas are not gated (`set_gated`), so the checksum is always shown and
/// the check at the end of `finish_full` runs. A desktop store is gated: it has
/// just applied the listing and has not fsynced it, so `exposed_digest` is
/// `None` there and that check mostly does not run; the mismatch is found by the
/// next `hello`/`ack` comparison instead (`second_mismatch_in_a_session_is_repaired_too`
/// runs gated).
#[test]
fn digest_mismatch_is_loud() {
    struct Liar(SimHost, bool);
    impl Host for Liar {
        fn hello(&self) -> HelloInfo {
            let mut h = self.0.hello();
            if self.1 {
                h.digest = h.digest.map(|d| format!("{d}0"));
            }
            h
        }
        fn delta_for(&self, p: &VClock) -> Result<Delta, HostError> {
            self.0.delta_for(p)
        }
        fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
            self.0.apply_delta(d)
        }
        fn listing(&self) -> Result<Listing, HostError> {
            self.0.listing()
        }
        fn full_wants(&self, l: &Listing) -> Vec<Dot> {
            self.0.full_wants(l)
        }
        fn fetch(&self, d: &[Dot]) -> Result<Vec<Record>, HostError> {
            self.0.fetch(d)
        }
        fn apply_full(&mut self, l: &Listing, f: &[Record]) -> Result<Applied, HostError> {
            self.0.apply_full(l, f)
        }
        fn vector(&self) -> VClock {
            self.0.vector()
        }
        fn lost_wants(&self, l: &Listing) -> Vec<Dot> {
            self.0.lost_wants(l)
        }
        fn restore_lost(&mut self, l: &Listing, f: &[Record]) -> Result<Applied, HostError> {
            self.0.restore_lost(l, f)
        }
        fn rotate(&mut self) -> Result<String, HostError> {
            self.0.rotate()
        }
        fn items(&self, f: &mut dyn FnMut(&Record)) {
            self.0.items(f)
        }
        fn has_blob(&self, id: &str, k: BlobKind) -> bool {
            self.0.has_blob(id, k)
        }
        fn blob_len(&self, id: &str, k: BlobKind) -> Option<u64> {
            self.0.blob_len(id, k)
        }
        fn blob_partial(&self, id: &str, k: BlobKind) -> u64 {
            self.0.blob_partial(id, k)
        }
        fn missing_blobs(&self, k: BlobKind) -> Vec<String> {
            self.0.missing_blobs(k)
        }
    }
    let mk = |dev: &str, lie: bool| {
        let rep = Replica::new("lib", dev);
        Liar(SimHost { disk: rep.clone(), rep, blobs: BTreeMap::new(), partial: BTreeMap::new(), base: dev.into(), rotations: 0, opened: true, full_until: 0, files_full_until: 0, kept: BTreeMap::new() }, lie)
    };
    let (mut ha, mut hb) = (mk("a", false), mk("b", true));
    ha.0.rep.put("x", "i", "1", None).unwrap();
    let cfg = Config { role: Role::Archive, ..Config::default() };
    let mut ma = Machine::new(cfg.clone(), &ha, None);
    let mut mb = Machine::new(cfg, &hb, None);
    let mut q: VecDeque<(bool, Input)> = VecDeque::new();
    q.push_back((true, Input::PeerUp { peer: "b".into(), device: "b".into(), kind: "desktop".into(), path: Path::Direct }));
    q.push_back((false, Input::PeerUp { peer: "a".into(), device: "a".into(), kind: "desktop".into(), path: Path::Direct }));
    let (mut now, mut fulls, mut diverged) = (0u64, 0, vec![]);
    while now < 20_000 {
        let Some((to_a, input)) = q.pop_front() else {
            now += 50;
            q.push_back((true, Input::Tick));
            q.push_back((false, Input::Tick));
            continue;
        };
        let acts = if to_a { ma.handle(&mut ha, now, input) } else { mb.handle(&mut hb, now, input) };
        for a in acts {
            match a {
                Action::Send { msg, .. } => {
                    if matches!(msg, Msg::FullReq {}) {
                        fulls += 1;
                    }
                    q.push_back((!to_a, Input::Message { peer: if to_a { "a" } else { "b" }.into(), msg }));
                }
                Action::Note { note: Note::Diverged { device } } => diverged.push((to_a, device)),
                _ => {}
            }
        }
        if q.iter().all(|(_, i)| matches!(i, Input::Tick)) && !diverged.is_empty() {
            break;
        }
    }
    assert_eq!(ha.0.rep.vector(), hb.0.rep.vector());
    assert!(fulls >= 1, "a full reconcile was tried first");
    assert!(!diverged.is_empty(), "then the mismatch was reported");
    assert!(ma.status(&ha).diverged || mb.status(&hb).diverged);
}

/// Two devices in one session, a checksum mismatch twice (silent damage, as
/// in `simulation_with_damage`): each is repaired by a full reconcile (the
/// second after the back-off), never reported as divergence, and the repair
/// is a union (VERIFY_FINDINGS A7): the damaged side takes the lost record
/// back, the healthy side keeps it.
#[test]
fn second_mismatch_in_a_session_is_repaired_too() {
    let mk = |dev: &str| {
        let mut rep = Replica::new("lib", dev);
        rep.set_gated(true);
        SimHost { disk: rep.clone(), rep, blobs: BTreeMap::new(), partial: BTreeMap::new(), base: dev.into(), rotations: 0, opened: true, full_until: 0, files_full_until: 0, kept: BTreeMap::new() }
    };
    let (mut ha, mut hb) = (mk("deva"), mk("devb"));
    let cfg = Config { role: Role::Archive, ..Config::default() };
    let mut ma = Machine::new(cfg.clone(), &ha, None);
    let mut mb = Machine::new(cfg, &hb, None);
    let mut q: VecDeque<(bool, Input)> = VecDeque::new();
    q.push_back((true, Input::PeerUp { peer: "b".into(), device: "devb".into(), kind: "desktop".into(), path: Path::Direct }));
    q.push_back((false, Input::PeerUp { peer: "a".into(), device: "deva".into(), kind: "desktop".into(), path: Path::Direct }));
    let mut now = 0u64;
    let mut diverged = 0;
    // Run until quiet; flushes complete at once.
    let mut run = |ha: &mut SimHost, hb: &mut SimHost, ma: &mut Machine, mb: &mut Machine, q: &mut VecDeque<(bool, Input)>, now: &mut u64, until: u64| {
        while *now < until {
            let Some((to_a, input)) = q.pop_front() else {
                *now += 50;
                q.push_back((true, Input::Tick));
                q.push_back((false, Input::Tick));
                continue;
            };
            let acts = if to_a { ma.handle(ha, *now, input) } else { mb.handle(hb, *now, input) };
            for a in acts {
                match a {
                    Action::Send { msg, .. } => q.push_back((!to_a, Input::Message { peer: if to_a { "a" } else { "b" }.into(), msg })),
                    Action::Flush => {
                        if to_a { ha.flush() } else { hb.flush() }
                        q.push_back((to_a, Input::Durable));
                    }
                    Action::Note { note: Note::Diverged { .. } } => diverged += 1,
                    _ => {}
                }
            }
        }
    };
    for round in 0..2 {
        // A writes three records; B gets them, then loses one silently: it
        // takes A's delta without that record (its vector covers it).
        for k in 0..3 {
            ha.rep.commit(&[Op::Put { id: format!("r{round}x{k}"), kind: "i".into(), v: format!("v{round}{k}"), k: None }]).unwrap();
        }
        ha.flush();
        let mut d = ha.rep.delta_for(hb.rep.vector()).unwrap();
        d.records.remove(1);
        hb.rep.apply_delta(&d).unwrap();
        hb.flush();
        assert_eq!(ha.rep.vector(), hb.rep.vector());
        assert_ne!(ha.rep.digest(), hb.rep.digest(), "round {round}: damaged");
        // The next exchange shows the mismatch.
        q.push_back((false, Input::Changed));
        q.push_back((true, Input::Changed));
        let until = now + 30_000;
        run(&mut ha, &mut hb, &mut ma, &mut mb, &mut q, &mut now, until);
        assert_eq!(ha.rep.vector(), hb.rep.vector(), "round {round}");
        assert_eq!(ha.rep.digest(), hb.rep.digest(), "round {round}: repaired");
        // A7: a union. The lost record came back to B; A (healthy) never dropped it.
        let lost = format!("r{round}x1");
        assert!(ha.rep.record(&lost).is_some_and(|r| r.is_live()), "round {round}: the healthy side dropped what the other lost (Y4.again_drops)");
        assert!(hb.rep.record(&lost).is_some_and(|r| r.is_live()), "round {round}: not taken back");
    }
    assert_eq!(diverged, 0, "a repairable mismatch is not divergence");
    assert!(!ma.status(&ha).diverged && !mb.status(&hb).diverged);
    assert!(ma.stats().repairs + mb.stats().repairs >= 2, "repaired twice in one session: {:?} {:?}", ma.stats(), mb.stats());
}

// ------------------------------------------------ files without room (B3)

/// An archive (dev 0, desktop) and a cache (dev 1, web), linked directly.
fn archive_and_cache() -> World {
    let mut w = World::new(7, 2, 0);
    for (i, role, kind) in [(0, Role::Archive, "desktop"), (1, Role::Cache, "web")] {
        let d = &mut w.devs[i];
        d.role = role;
        d.kind = kind;
        d.cfg.role = role;
        d.cfg.can_fetch = kind == "desktop";
        d.cfg.backfill_previews = false;
        d.m = Machine::new(d.cfg.clone(), &d.host, None);
    }
    w.link_up((0, 1), true);
    w
}

/// Run `ms` of simulated time (no random events).
fn run_for(w: &mut World, ms: u64) {
    for _ in 0..ms / 5 {
        w.deliver();
        w.timers(false);
        w.now += 5;
    }
}

/// While only files do not fit, the cache
/// keeps taking the other device's records, asks for no file, tells the user
/// who opened an original, and gets the file once there is room.
#[test]
fn files_without_room_do_not_stop_records() {
    let mut w = archive_and_cache();
    w.devs[1].host.files_full_until = u64::MAX;
    w.create_item(0, Some("itema1".into()), "");
    assert!(w.devs[0].host.blobs.contains_key(&("itema1".to_string(), true)), "the item has an original");
    w.feed(0, Input::Changed);
    run_for(&mut w, 2000);
    assert_eq!(w.devs[1].host.rep.vector(), w.devs[0].host.rep.vector(), "the record arrived");
    // More records while files do not fit: still taken.
    for k in 0..3 {
        w.create_item(0, Some(format!("itemb{k}")), "");
    }
    w.feed(0, Input::Changed);
    run_for(&mut w, 2000);
    assert_eq!(w.devs[1].host.rep.vector(), w.devs[0].host.rep.vector(), "later records arrived too");
    assert!(w.devs[1].host.rep.record("itemb2").is_some_and(|r| r.is_live()));
    assert!(w.devs[1].host.blobs.is_empty() && w.devs[1].host.partial.is_empty(), "no file was requested or written");
    assert_eq!(w.stats.space_refusals, 0, "no write was even tried");
    // The user opens an original: told, not requested.
    w.feed(1, Input::WantOriginal { id: "itema1".into() });
    run_for(&mut w, 2000);
    assert!(w.stats.no_space_notes >= 1, "the viewer is told: {:?}", w.stats);
    assert!(w.devs[1].host.blobs.is_empty() && w.devs[1].host.partial.is_empty());
    assert!(w.devs[1].m.files_space_waiting() && !w.devs[1].m.space_waiting());
    // Room again: the original comes by itself.
    w.devs[1].host.files_full_until = 0;
    w.feed(1, Input::Tick);
    run_for(&mut w, 4000);
    assert_eq!(w.devs[1].host.blobs.get(&("itema1".to_string(), true)), Some(&blob_bytes("itema1", true)), "the waiting original arrived");
    assert!(!w.devs[1].m.files_space_waiting());
}

/// A download that fails for lack of room is dropped (`AbortBlob`) and its want
/// waits for room instead of trying again: no write is retried meanwhile,
/// records go on, and it is asked again once there is room.
#[test]
fn a_file_that_does_not_fit_waits_and_records_go_on() {
    let mut w = archive_and_cache();
    w.create_item(0, Some("itema1".into()), "");
    assert!(w.devs[0].host.blobs.contains_key(&("itema1".to_string(), true)));
    w.feed(0, Input::Changed);
    w.feed(1, Input::WantOriginal { id: "itema1".into() });
    // Until the first chunk is on its way, then the room goes.
    for _ in 0..4000 {
        w.deliver();
        w.timers(false);
        w.now += 5;
        if w.stats.chunks > 0 {
            break;
        }
    }
    assert!(w.stats.chunks > 0 && w.stats.blobs_done == 0, "the download started: {:?}", w.stats);
    w.devs[1].host.files_full_until = u64::MAX;
    run_for(&mut w, 1000);
    let refusals = w.stats.space_refusals;
    assert!(refusals >= 1, "a write failed for lack of room");
    assert!(w.devs[1].host.partial.is_empty(), "what arrived was dropped");
    assert!(w.stats.no_space_notes >= 1, "the user who opened it is told: {:?}", w.stats);
    // A new record meanwhile: delta applied; the parked want makes no more attempts (back-off timers are at most 12 s).
    w.create_item(0, Some("itemb1".into()), "");
    w.feed(0, Input::Changed);
    run_for(&mut w, 30_000);
    assert_eq!(w.devs[1].host.rep.vector(), w.devs[0].host.rep.vector(), "the delta was applied");
    assert_eq!(w.stats.space_refusals, refusals, "no write was tried again while there was no room");
    w.devs[1].host.files_full_until = 0;
    w.feed(1, Input::Tick);
    run_for(&mut w, 6000);
    assert_eq!(w.devs[1].host.blobs.get(&("itema1".to_string(), true)), Some(&blob_bytes("itema1", true)), "asked again with room, and stored");
}

/// The replica itself has no room (journal, snapshot): receiving stops as
/// before, records too, and goes on when there is room.
#[test]
fn replica_without_room_still_stops_receiving() {
    let mut w = archive_and_cache();
    w.devs[1].host.full_until = u64::MAX;
    w.create_item(0, Some("itema1".into()), "");
    w.feed(0, Input::Changed);
    run_for(&mut w, 3000);
    assert_ne!(w.devs[1].host.rep.vector(), w.devs[0].host.rep.vector(), "the delta was refused");
    assert!(w.devs[1].m.space_waiting());
    w.devs[1].host.full_until = 0;
    w.feed(1, Input::Tick);
    run_for(&mut w, 4000);
    assert_eq!(w.devs[1].host.rep.vector(), w.devs[0].host.rep.vector(), "with room it caught up");
}

// ------------------------------------------------ back-fill order

/// Two devices, not linked yet: dev 0 (`holder`) has twelve items in a locked
/// folder and twelve outside it; dev 1, a new archive, has nothing and has not
/// opened the folder. The locked ids are at both ends of the id order, so that
/// no walk through it asks for the others first. Returns (world, locked, open).
fn holder_and_new_archive(holder: Role) -> (World, BTreeSet<String>, BTreeSet<String>) {
    let mut w = World::new(7, 2, 0);
    for (i, role) in [(0, holder), (1, Role::Archive)] {
        let d = &mut w.devs[i];
        d.role = role;
        d.kind = if role == Role::Archive { "desktop" } else { "web" };
        d.cfg.role = role;
        d.cfg.can_fetch = role == Role::Archive;
        d.cfg.backfill_previews = false;
        d.host.opened = i == 0;
        d.m = Machine::new(d.cfg.clone(), &d.host, None);
    }
    // `n` items with files whose ids start with `prefix`, in the folder or not.
    let mut make = |prefix: &str, shut: bool, n: usize| {
        let mut made = BTreeSet::new();
        for id in (0..).map(|k| format!("{prefix}{k:04}")).filter(|id| locked(id) == shut) {
            w.create_item(0, Some(id.clone()), "");
            if w.devs[0].host.blobs.contains_key(&(id.clone(), true)) {
                made.insert(id);
            } else {
                // (A few items get no files at all: `create_item`.)
                w.commit(0, vec![Op::Delete { id }]);
            }
            if made.len() == n {
                break;
            }
        }
        made
    };
    let mut shut = make("aaa", true, 6);
    shut.extend(make("zzz", true, 6));
    let open = make("mmm", false, 12);
    w.feed(0, Input::Changed);
    (w, shut, open)
}

/// Dev 1 got every original, and asked for none of the locked folder's before
/// it had asked for all the others.
fn readable_asked_first(w: &World, shut: &BTreeSet<String>, open: &BTreeSet<String>) {
    assert_eq!((shut.len(), open.len()), (12, 12));
    let asked: Vec<&String> = w.asked.iter().filter(|(i, _)| *i == 1).map(|(_, id)| id).collect();
    let first_shut = asked.iter().position(|id| shut.contains(*id)).expect("the locked ones are fetched too");
    let before: BTreeSet<String> = asked[..first_shut].iter().map(|id| (*id).clone()).collect();
    assert_eq!(&before, open, "asked in order {asked:?}");
    for id in shut.iter().chain(open) {
        assert_eq!(w.devs[1].host.blobs.get(&(id.clone(), true)), Some(&blob_bytes(id, true)), "{id} arrived");
    }
}

/// Back-fill takes the originals of the items this device can read before the
/// ones it cannot (a locked folder not opened here), which still come.
#[test]
fn backfill_takes_readable_originals_first() {
    let (mut w, shut, open) = holder_and_new_archive(Role::Archive);
    w.link_up((0, 1), true);
    run_for(&mut w, 20_000);
    readable_asked_first(&w, &shut, &open);
}

/// The same after the originals waited for a direct path: by then the holder,
/// the only archive, has offered every one of them, and they queue again in id
/// order.
#[test]
fn backfill_order_survives_the_wait_for_a_direct_path() {
    let (mut w, shut, open) = holder_and_new_archive(Role::Archive);
    w.link_up((0, 1), false);
    run_for(&mut w, 5_000);
    assert!(w.asked.is_empty(), "no back-fill of originals through the tunnel");
    w.links.get_mut(&(0, 1)).unwrap().path = [Path::Direct; 2];
    for i in 0..2 {
        let peer = w.links[&(0, 1)].names[i].clone();
        w.feed(i, Input::Path { peer, path: Path::Direct });
    }
    run_for(&mut w, 30_000);
    readable_asked_first(&w, &shut, &open);
}

/// A cache's offer is not held back: what it offers may be nowhere else.
#[test]
fn a_caches_offer_is_not_held_back() {
    let (mut w, shut, open) = holder_and_new_archive(Role::Cache);
    w.link_up((0, 1), true);
    run_for(&mut w, 20_000);
    let asked: Vec<&String> = w.asked.iter().filter(|(i, _)| *i == 1).map(|(_, id)| id).collect();
    let last_open = asked.iter().rposition(|id| open.contains(*id)).expect("asked for the open ones");
    assert!(asked[..last_open].iter().any(|id| shut.contains(*id)), "asked in the order offered: {asked:?}");
    for id in shut.iter().chain(&open) {
        assert!(w.devs[1].host.blobs.contains_key(&(id.clone(), true)), "{id} arrived");
    }
}
