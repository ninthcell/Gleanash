//! Measurement (ignored; run by hand): what a stream of verified
//! `blob_have` acknowledgements costs the engine at realistic arrival rates.
//!
//! A. `cache` (Gleanash Go): `n` originals held here, `archives` archives
//!    acknowledge every one of them, interleaved, each at `rate` per second
//!    (an archive checks each offered copy again before it says so).
//! B. `archive` (Gleanash): a cache offers `n` originals this device holds;
//!    the first `checks` (`GL378_CHECKS`, 2000) come back checked at `rate`
//!    per second and each is acknowledged
//!    (`vouch`: the mark that this device vouches as an archive is saved
//!    before its first acknowledgement leaves; pins are saved lazily). The
//!    state already holds one other archive's acknowledgement of every id
//!    (two desktops in the library).
//!
//! Each run reports the time spent inside `handle()` over the whole stream,
//! the same with the debounced timers (local-only recount, state save)
//! switched off (the per-message floor), the longest single call, and the
//! `SaveState` actions: count and bytes. The JSON is built inside `handle()`,
//! so its cost is in the busy time; writing it (fsync natively, IndexedDB on
//! the web) is not.
//!
//! `cargo test -p gleanash-sync --release --test blob_have_cost -- --ignored --nocapture`
//! (`GL378_N=10000,50000`, `GL378_RATES=50,200,1000` to pick).
//!
//! The scenario code below is also built for wasm (no `std::time` there: the clock is passed in).

use gleanash_core::member::{Card, Chain};
use gleanash_core::wire::{BlobKind, Msg, Role};
use gleanash_core::{Applied, Delta, Dot, Listing, Op, Record, Replica, VClock};
use gleanash_sync::*;

const T0: u64 = 1_800_000_000_000;

pub struct H {
    rep: Replica,
    /// The host's file index is still loading (the web page before its
    /// first full `sync.blobs`).
    unknown_index: bool,
}

fn ce(e: gleanash_core::Error) -> HostError {
    HostError::Core(e)
}

impl Host for H {
    fn hello(&self) -> HelloInfo {
        let r = &self.rep;
        HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() }
    }
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError> {
        self.rep.delta_for(peer).map_err(ce)
    }
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
        self.rep.apply_delta(d).map_err(ce)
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
        self.rep.apply_full(l, fetched).map_err(ce)
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        Err(HostError::Other("no rotation here".into()))
    }
    fn items(&self, f: &mut dyn FnMut(&Record)) {
        for r in self.rep.records().filter(|r| r.kind == "i" && r.is_live()) {
            f(r);
        }
    }
    fn has_blob(&self, id: &str, kind: BlobKind) -> bool {
        kind == BlobKind::Original && self.rep.record(id).is_some()
    }
    fn blob_index_known(&self) -> bool {
        !self.unknown_index
    }
    fn blob_len(&self, id: &str, kind: BlobKind) -> Option<u64> {
        self.has_blob(id, kind).then_some(3_000_000)
    }
    fn blob_partial(&self, _: &str, _: BlobKind) -> u64 {
        0
    }
    fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
        vec![]
    }
    fn file_key(&self, id: &str) -> Option<String> {
        self.rep.record(id).map(|_| FK.to_string())
    }
    fn wall_ms(&self) -> Option<u64> {
        Some(T0)
    }
}

/// A file key identity of realistic length (base64 of 32 bytes).
const FK: &str = "kQ3n8Jb0rTzE1yVwXc4pLm7sDf2gHa9uKe6iOq5vNt0";

fn member(n: u8) -> Chain {
    let mut raw = vec![4u8];
    raw.extend(std::iter::repeat_n(n, gleanash_core::member::SIGN_KEY_LEN - 1));
    vec![Card { sign: gleanash_core::sha256::b64e(&raw), rk: "E".into(), cert: Default::default() }]
}

fn id(i: usize) -> String {
    // Item ids are 26 characters in the apps.
    format!("01jx{i:022}")
}

fn hello(device: &str, role: Role, chain: Chain, v: VClock) -> Msg {
    Msg::Hello { lib: "lib".into(), device: device.into(), v, h: VClock::new(), digest: String::new(), role, proto: 1, epoch: Default::default(), linger: false, chain, range: false, heard: false }
}

#[derive(Default, Debug, Clone)]
pub struct Out {
    /// Simulated seconds the stream took.
    pub sim_s: f64,
    /// Messages fed.
    pub msgs: u64,
    /// Time inside `handle()` over the stream (and the settling after it).
    pub busy_ms: f64,
    pub max_call_ms: f64,
    pub saves: u64,
    pub save_bytes: u64,
    pub last_save: u64,
    /// Verified `blob_have` of originals sent.
    pub acks_sent: u64,
}

struct Run<'a> {
    h: H,
    m: Machine,
    now: u64,
    clock: &'a dyn Fn() -> f64,
    out: Out,
    on: bool,
    /// The last saved state says this device vouched as an archive: an
    /// archive sends no verified acknowledgement before that (A6).
    mark: bool,
    /// The last `SaveState` JSON (what a crash would leave).
    last: Option<String>,
}

impl Run<'_> {
    fn feed(&mut self, i: Input) {
        let t = (self.clock)();
        let acts = self.m.handle(&mut self.h, self.now, i);
        let d = (self.clock)() - t;
        if self.on {
            self.out.busy_ms += d;
            self.out.max_call_ms = self.out.max_call_ms.max(d);
            for a in &acts {
                if let Action::SaveState { json } = a {
                    self.out.saves += 1;
                    self.out.save_bytes += json.len() as u64;
                    self.out.last_save = json.len() as u64;
                }
            }
        }
        let archive = self.m.config().role == Role::Archive;
        for a in &acts {
            match a {
                Action::SaveState { json } => {
                    self.mark = serde_json::from_str::<SyncState>(json).unwrap().archived;
                    self.last = Some(json.clone());
                }
                Action::Send { msg: Msg::BlobHave { id, kind: BlobKind::Original, verified: true, .. }, .. } => {
                    self.out.acks_sent += 1;
                    assert!(!archive || self.mark, "acknowledged {id} before the archive mark was saved");
                }
                _ => {}
            }
        }
    }
    /// Let `ms` pass, a tick every 100 ms (the drivers tick at least that often).
    fn settle(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 100;
            self.feed(Input::Tick);
        }
    }
}

fn replica(n: usize) -> Replica {
    let mut rep = Replica::new("lib", "dev");
    let ops: Vec<Op> = (0..n).map(|i| Op::Put { id: id(i), kind: "i".into(), v: "sealed".into(), k: None }).collect();
    for c in ops.chunks(5_000) {
        rep.commit(c).unwrap();
    }
    rep
}

fn cfg(role: Role, timers: bool) -> Config {
    let mut c = Config { role, ..Config::default() };
    if !timers {
        c.local_only_ms = u64::MAX / 4;
        c.save_ms = u64::MAX / 4;
    }
    c
}

/// Scenario A: a cache receiving the acknowledgements.
pub fn cache(n: usize, archives: u8, rate: u32, timers: bool, clock: &dyn Fn() -> f64) -> Out {
    let h = H { rep: replica(n), unknown_index: false };
    let m = Machine::new(cfg(Role::Cache, timers), &h, None);
    let mut r = Run { h, m, now: 1000, clock, out: Out::default(), on: false, mark: false, last: None };
    let peers: Vec<String> = (1..=archives).map(|a| format!("a{a}")).collect();
    for (a, p) in peers.iter().enumerate() {
        r.feed(Input::PeerUp { peer: p.clone(), device: format!("pc{a}"), kind: "desktop".into(), path: Path::Direct });
        r.feed(Input::Message { peer: p.clone(), msg: hello(&format!("pc{a}"), Role::Archive, member(a as u8 + 1), r.h.rep.hello_vector()) });
    }
    r.settle(5_000);
    r.on = true;
    let step = 1000.0 / (rate as f64 * archives as f64);
    let start = r.now;
    let mut t = r.now as f64;
    for i in 0..n {
        for p in &peers {
            t += step;
            r.now = t as u64;
            r.feed(Input::Message { peer: p.clone(), msg: Msg::BlobHave { id: id(i), kind: BlobKind::Original, verified: true, fk: FK.into() } });
            r.out.msgs += 1;
        }
    }
    r.out.sim_s = (r.now - start) as f64 / 1000.0;
    r.settle(5_000);
    assert!(!timers || r.m.local_only().is_empty(), "local-only left: {} of {n}", r.m.local_only().len());
    r.out
}

/// An archive holding `n` originals that another archive acknowledged (its
/// state saved), with a phone connected.
fn archive_setup<'a>(n: usize, timers: bool, clock: &'a dyn Fn() -> f64) -> Run<'a> {
    let h = H { rep: replica(n), unknown_index: false };
    let m = Machine::new(cfg(Role::Archive, timers), &h, None);
    let mut r = Run { h, m, now: 1000, clock, out: Out::default(), on: false, mark: false, last: None };
    // The other desktop: it has acknowledged every original already.
    r.feed(Input::PeerUp { peer: "pc2".into(), device: "pc2".into(), kind: "desktop".into(), path: Path::Direct });
    r.feed(Input::Message { peer: "pc2".into(), msg: hello("pc2", Role::Archive, member(2), r.h.rep.hello_vector()) });
    for i in 0..n {
        r.now += 1;
        r.feed(Input::Message { peer: "pc2".into(), msg: Msg::BlobHave { id: id(i), kind: BlobKind::Original, verified: true, fk: FK.into() } });
    }
    r.feed(Input::PeerDown { peer: "pc2".into() });
    // The phone offers its originals.
    r.feed(Input::PeerUp { peer: "go".into(), device: "go".into(), kind: "phone".into(), path: Path::Direct });
    r.feed(Input::Message { peer: "go".into(), msg: hello("go", Role::Cache, member(3), r.h.rep.hello_vector()) });
    r.settle(5_000);
    r
}

/// Scenario B: an archive checking offered originals and acknowledging them.
/// Only the first `checks` offered originals come back checked (before
/// the per-ack save was dropped it made the whole stream too slow to time at 50,000).
pub fn archive(n: usize, checks: usize, rate: u32, timers: bool, clock: &dyn Fn() -> f64) -> Out {
    let mut r = archive_setup(n, timers, clock);
    let ids: Vec<String> = (0..n).map(id).collect();
    for c in ids.chunks(2000) {
        r.now += 10;
        r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: c.to_vec() } });
    }
    r.on = true;
    let step = 1000.0 / rate as f64;
    let start = r.now;
    let mut t = r.now as f64;
    for i in ids.into_iter().take(checks) {
        t += step;
        r.now = t as u64;
        r.feed(Input::BlobChecked { id: i, kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
        r.out.msgs += 1;
    }
    r.out.sim_s = (r.now - start) as f64 / 1000.0;
    // The last pins' save may wait up to 30 s (timers on).
    r.settle(35_000);
    assert_eq!(r.m.state().vouched.len(), checks.min(n));
    assert_eq!(r.out.acks_sent as usize, checks.min(n), "every check acknowledged once");
    r.out
}

pub fn line(what: &str, n: usize, rate: u32, on: &Out, off: &Out) -> String {
    format!(
        "{what:<10} n={n:>6} rate={rate:>4}/s  stream {:>6.0} s  busy {:>9.1} ms (timers off {:>8.1} ms, extra {:>9.1} ms = {:>5.2}% of one core)  max call {:>6.1} ms  saves {:>6} ({:>8.1} MB, last {:>6.0} KB)",
        on.sim_s,
        on.busy_ms,
        off.busy_ms,
        on.busy_ms - off.busy_ms,
        100.0 * (on.busy_ms - off.busy_ms) / (on.sim_s * 1000.0),
        on.max_call_ms,
        on.saves,
        on.save_bytes as f64 / 1e6,
        on.last_save as f64 / 1e3
    )
}

#[allow(dead_code)]
fn env_list<T: std::str::FromStr>(k: &str, d: &[T]) -> Vec<T>
where
    T: Copy,
{
    match std::env::var(k) {
        Ok(v) => v.split(',').filter_map(|s| s.trim().parse().ok()).collect(),
        Err(_) => d.to_vec(),
    }
}

#[test]
#[ignore]
fn blob_have_cost() {
    let t0 = std::time::Instant::now();
    let clock = move || t0.elapsed().as_secs_f64() * 1e3;
    let ns = env_list("GL378_N", &[10_000usize, 50_000]);
    let rates = env_list("GL378_RATES", &[50u32, 200, 1000]);
    for &n in &ns {
        for &rate in &rates {
            for archives in [1u8, 2] {
                let on = cache(n, archives, rate, true, &clock);
                let off = cache(n, archives, rate, false, &clock);
                println!("{}", line(&format!("cache/{archives}"), n, rate, &on, &off));
            }
            let checks = env_list("GL378_CHECKS", &[2000usize])[0];
            let on = archive(n, checks, rate, true, &clock);
            let off = archive(n, checks, rate, false, &clock);
            println!("{}", line("archive", n, rate, &on, &off));
        }
    }
}

fn zero() -> f64 {
    0.0
}

/// A stream of checks on an archive with a large state (1000 originals
/// another archive acknowledged: ~150 KB): every acknowledgement leaves in
/// the call of its check (none waits for a save), after the archive mark was
/// saved (asserted in `Run::feed`), and the pins share a few saves.
#[test]
fn archive_acks_do_not_wait() {
    let o = archive(1000, 300, 200, true, &zero);
    assert_eq!(o.acks_sent, 300);
    assert!(o.saves < 10, "{} saves for 300 pins", o.saves);
    let mut r = archive_setup(1000, true, &zero);
    r.on = true;
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: (0..20).map(id).collect() } });
    for i in 0..20 {
        r.feed(Input::BlobChecked { id: id(i), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
        assert_eq!(r.out.acks_sent, i as u64 + 1, "acknowledged at once");
    }
}

/// The mark is saved once, before the first acknowledgement; later pins wait
/// for the debounced save (also with a small state).
#[test]
fn archive_mark_saved_once() {
    let mut r = archive_setup(20, true, &zero);
    r.on = true;
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: vec![id(0), id(1)] } });
    r.feed(Input::BlobChecked { id: id(0), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    assert_eq!((r.out.acks_sent, r.out.saves), (1, 1));
    r.feed(Input::BlobChecked { id: id(1), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    assert_eq!((r.out.acks_sent, r.out.saves), (2, 1));
    r.settle(5_000);
    assert_eq!(r.out.saves, 2, "the pins saved later");
    let st: SyncState = serde_json::from_str(r.last.as_deref().unwrap()).unwrap();
    assert!(st.archived && st.vouched.contains(&id(0)) && st.vouched.contains(&id(1)));
}

/// A cache counts an acknowledged original out of local-only without a full
/// recount, as the full recount would.
#[test]
fn cache_acks_leave_local_only() {
    for a in [1u8, 2] {
        let o = cache(300, a, 200, true, &zero);
        assert!(o.saves <= 5, "{} saves", o.saves);
    }
}

/// An acknowledgement speaks for the check just made (nothing waits): a copy
/// acknowledged, then found bad at the next offer, is not acknowledged again.
#[test]
fn bad_copy_not_acknowledged() {
    let mut r = archive_setup(1000, true, &zero);
    r.on = true;
    let before = r.out.acks_sent;
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: vec![id(0), id(1)] } });
    r.now += 10;
    r.feed(Input::BlobChecked { id: id(0), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    r.feed(Input::BlobChecked { id: id(1), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    assert_eq!(r.out.acks_sent, before + 2, "acknowledged at once");
    r.now += 10;
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: vec![id(0)] } });
    r.feed(Input::BlobChecked { id: id(0), kind: BlobKind::Original, verdict: Verdict::Bad, fk: String::new() });
    r.settle(35_000);
    assert_eq!(r.out.acks_sent, before + 2, "the damaged copy not acknowledged again");
}

/// A cache whose acknowledgements from the archive `pc2` are fresh: which of
/// `ids` it may drop.
fn evictable(m: &mut Machine, h: &mut H, ids: &[String]) -> Vec<String> {
    let now = 100_000;
    let _ = m.handle(h, now, Input::PeerUp { peer: "pc2".into(), device: "pc2".into(), kind: "desktop".into(), path: Path::Direct });
    let v = h.rep.hello_vector();
    let _ = m.handle(h, now, Input::Message { peer: "pc2".into(), msg: hello("pc2", Role::Archive, member(2), v) });
    for i in ids {
        let _ = m.handle(h, now, Input::Message { peer: "pc2".into(), msg: Msg::BlobHave { id: i.clone(), kind: BlobKind::Original, verified: true, fk: FK.into() } });
    }
    ids.iter().filter(|i| m.may_evict(i, FK)).cloned().collect()
}

/// An archive acknowledges, crashes before its pins are saved, and
/// starts again as a cache (its device record changed meanwhile): every
/// original it holds is pinned at the start, so none it vouched for is
/// dropped (A6). A cache that never was an archive may drop them.
#[test]
fn crash_before_pins_saved_then_cache() {
    let mut r = archive_setup(200, false, &zero);
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: (0..50).map(id).collect() } });
    for i in 0..50 {
        r.feed(Input::BlobChecked { id: id(i), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    }
    assert_eq!(r.out.acks_sent, 50);
    let json = r.last.clone().expect("the mark was saved");
    let st: SyncState = serde_json::from_str(&json).unwrap();
    assert!(st.archived);
    assert!(st.vouched.len() < 50, "the test needs pins lost in the crash ({} saved)", st.vouched.len());
    let ids: Vec<String> = (0..200).map(id).collect();
    // Control: a plain cache with the same acknowledgements may drop them.
    let mut h = H { rep: r.h.rep.clone(), unknown_index: false };
    let mut m = Machine::new(cfg(Role::Cache, true), &h, None);
    assert_eq!(evictable(&mut m, &mut h, &ids).len(), 200, "control");
    // The former archive, after the crash, as a cache.
    let mut h = H { rep: r.h.rep.clone(), unknown_index: false };
    let mut m = Machine::new(cfg(Role::Cache, true), &h, Some(&json));
    assert!(ids.iter().all(|i| m.state().vouched.contains(i)), "every held original pinned at the start");
    let acts = m.handle(&mut h, 1, Input::Tick);
    let saved: SyncState = acts.iter().find_map(|a| if let Action::SaveState { json } = a { serde_json::from_str(json).ok() } else { None }).expect("the demotion is saved");
    assert!(!saved.archived && saved.vouched.len() == 200);
    assert_eq!(evictable(&mut m, &mut h, &ids), Vec::<String>::new());
}

/// The same through `SetRole` while running.
#[test]
fn set_role_cache_pins_everything_held() {
    let mut r = archive_setup(100, false, &zero);
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: vec![id(0)] } });
    r.feed(Input::BlobChecked { id: id(0), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    r.on = true;
    let saves = r.out.saves;
    r.feed(Input::SetRole { role: Role::Cache });
    assert_eq!(r.out.saves, saves + 1, "saved at once");
    let st: SyncState = serde_json::from_str(r.last.as_deref().unwrap()).unwrap();
    assert!(!st.archived && st.vouched.len() == 100);
    let ids: Vec<String> = (0..100).map(id).collect();
    let (mut m, mut h) = (r.m, r.h);
    assert_eq!(evictable(&mut m, &mut h, &ids), Vec::<String>::new());
}

/// A state saved before the mark existed (pins, no `archived`) keeps
/// its pins, and the mark is saved before the next acknowledgement.
#[test]
fn old_state_keeps_pins_and_saves_mark() {
    let h = H { rep: replica(10), unknown_index: false };
    let old = format!(r#"{{"vouched":["{}"]}}"#, id(9));
    let m = Machine::new(cfg(Role::Archive, true), &h, Some(&old));
    assert!(m.state().vouched.contains(&id(9)) && !m.state().archived);
    let mut r = Run { h, m, now: 1000, clock: &zero, out: Out::default(), on: true, mark: false, last: None };
    r.feed(Input::PeerUp { peer: "go".into(), device: "go".into(), kind: "phone".into(), path: Path::Direct });
    r.feed(Input::Message { peer: "go".into(), msg: hello("go", Role::Cache, member(3), r.h.rep.hello_vector()) });
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: vec![id(0)] } });
    r.feed(Input::BlobChecked { id: id(0), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    assert_eq!(r.out.acks_sent, 1);
    let st: SyncState = serde_json::from_str(r.last.as_deref().unwrap()).unwrap();
    assert!(st.archived && st.vouched.contains(&id(9)) && st.vouched.contains(&id(0)));
}

/// A demotion found at the start while the host's file index is
/// still loading waits for it; meanwhile nothing may be dropped.
#[test]
fn demotion_waits_for_the_file_index() {
    let mut r = archive_setup(100, false, &zero);
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: vec![id(0)] } });
    r.feed(Input::BlobChecked { id: id(0), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    let json = r.last.clone().unwrap();
    let ids: Vec<String> = (0..100).map(id).collect();
    let mut h = H { rep: r.h.rep.clone(), unknown_index: true };
    let mut m = Machine::new(cfg(Role::Cache, true), &h, Some(&json));
    assert_eq!(m.state().vouched.len(), 1, "not pinned before the index is known");
    assert_eq!(evictable(&mut m, &mut h, &ids), Vec::<String>::new(), "nothing dropped meanwhile");
    assert!(m.state().archived);
    h.unknown_index = false;
    let acts = m.handle(&mut h, 200_000, Input::Tick);
    assert!(acts.iter().any(|a| matches!(a, Action::SaveState { .. })));
    assert!(!m.state().archived && m.state().vouched.len() == 100);
    assert_eq!(evictable(&mut m, &mut h, &ids), Vec::<String>::new());
}

/// The id an acknowledgement goes out under is saved (in `mine`)
/// before it leaves. Here a rotation's new id was not saved before a crash:
/// the saved state knows only the old one.
#[test]
fn acks_wait_for_their_device_id_to_be_saved() {
    let h = H { rep: replica(10), unknown_index: false };
    let st = r#"{"archived":true,"mine":["old"]}"#;
    let m = Machine::new(cfg(Role::Archive, false), &h, Some(st));
    let mut r = Run { h, m, now: 1000, clock: &zero, out: Out::default(), on: true, mark: true, last: None };
    r.feed(Input::PeerUp { peer: "go".into(), device: "go".into(), kind: "phone".into(), path: Path::Direct });
    r.feed(Input::Message { peer: "go".into(), msg: hello("go", Role::Cache, member(3), r.h.rep.hello_vector()) });
    r.feed(Input::Message { peer: "go".into(), msg: Msg::BlobOffer { ids: vec![id(0), id(1)] } });
    let saves = r.out.saves;
    r.feed(Input::BlobChecked { id: id(0), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    assert_eq!((r.out.acks_sent, r.out.saves), (1, saves + 1), "saved before the acknowledgement");
    let st: SyncState = serde_json::from_str(r.last.as_deref().unwrap()).unwrap();
    assert!(st.mine.contains("dev") && st.mine.contains("old"));
    r.feed(Input::BlobChecked { id: id(1), kind: BlobKind::Original, verdict: Verdict::Good, fk: FK.into() });
    assert_eq!((r.out.acks_sent, r.out.saves), (2, saves + 1), "once per id");
}
