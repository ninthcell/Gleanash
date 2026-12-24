//! Scale bench of record sync (P5): native nodes with the real store and the
//! real transport over a local relay (`relay/test/dev.mjs`, as in `live.rs`;
//! needs `npm install` in relay/). Records are opaque sealed strings of
//! realistic size (sync never opens them). Skipped unless `SYNC_BENCH` is set:
//!
//!   SYNC_BENCH=1 cargo test -p gleanash-sync --features native --release --test bench -- --nocapture
//!
//! `SYNC_BENCH_ITEMS` (default 50,000), `SYNC_BENCH_PORT` (relay, default 8871).
//! Phases (one machine; every device on it):
//! 1. first sync of the whole library to a new device in a child process
//!    (time; working set and peak of both processes, sampled);
//! 2. steady state, two devices: one-edit latency both ways, and how long a
//!    commit on the sender waits for the store lock meanwhile;
//! 3. four devices, two writers making 3,000 random changes (edits, new
//!    records, deletions) between them: converge time, message bytes on the
//!    wire (all four), full reconciles (expected 0);
//! 4. a device that was away since phase 1 comes back after the others pruned
//!    tombs past it: full reconcile at full size (time, bytes, memory).

use gleanash_net::RoomSecrets;
use gleanash_store::core::{Op, VClock};
use gleanash_store::{new_id, KeyBundle, Options, Store};
use gleanash_sync::native::{Node, NodeConfig};
use gleanash_sync::*;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path as FsPath, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CHILD: &str = "GLEANASH_SYNC_BENCH_CHILD";

struct Relay {
    child: Child,
    ws: String,
}

impl Relay {
    fn start(port: u16, tmp: &FsPath) -> Relay {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let dev = root.join("relay").join("test").join("dev.mjs").canonicalize().expect("relay/test/dev.mjs");
        let launcher = tmp.join("relay-launch.mjs");
        std::fs::write(
            &launcher,
            r#"import { pathToFileURL } from "node:url";
const { startRelay } = await import(pathToFileURL(process.argv[2]).href);
const r = await startRelay({ port: +process.argv[3], vars: { RATE_PER_SEC: "100000", RATE_BURST: "200000" } });
console.log("ready " + r.ws);
process.stdin.on("end", async () => { await r.stop(); process.exit(0); });
process.stdin.resume();
"#,
        )
        .unwrap();
        let mut child = Command::new("node").arg(&launcher).arg(&dev).arg(port.to_string()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("node");
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ws = loop {
            match lines.next() {
                Some(Ok(l)) if l.starts_with("ready ") => break l[6..].to_string(),
                Some(Ok(_)) => continue,
                _ => panic!("relay did not start"),
            }
        };
        Relay { child, ws }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.stdin.take().map(|mut s| s.flush());
        if cfg!(windows) {
            let pid = self.child.id().to_string();
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        } else {
            // The launcher stops the relay when its input ends, and only it can: wrangler has a process group of its
            // own, and killed first the launcher would leave a relay behind that answers on this port.
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(15) && matches!(self.child.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn keys() -> KeyBundle {
    KeyBundle { salt: "cw==".into(), iter: 1, wrapped_dk: "dw==".into(), ..Default::default() }
}

/// A sealed record of realistic size (an encrypted item is ~450-650 chars).
fn sealed(seed: u64, len: usize) -> String {
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            B64[(x % 64) as usize] as char
        })
        .collect()
}

fn human(b: u64) -> String {
    format!("{:.1} MB", b as f64 / (1 << 20) as f64)
}

/// (working set, peak working set) of this process; (0, 0) off Windows (no measurement there).
#[cfg(not(windows))]
fn mem() -> (u64, u64) {
    (0, 0)
}

/// (working set, peak working set) of this process.
#[cfg(windows)]
fn mem() -> (u64, u64) {
    #[repr(C)]
    #[derive(Default)]
    struct Pmc {
        cb: u32,
        faults: u32,
        peak_ws: usize,
        ws: usize,
        rest: [usize; 6],
    }
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(h: isize, p: *mut Pmc, cb: u32) -> i32;
    }
    let mut p = Pmc { cb: std::mem::size_of::<Pmc>() as u32, ..Default::default() };
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut p, p.cb) };
    if ok == 0 {
        return (0, 0);
    }
    (p.ws as u64, p.peak_ws as u64)
}

/// Samples a process's working set until dropped; `max()` is the largest seen.
struct Sampler {
    stop: Arc<AtomicBool>,
    max: Arc<AtomicU64>,
    t: Option<std::thread::JoinHandle<()>>,
}
impl Sampler {
    fn new() -> Sampler {
        let (stop, max) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (s, m) = (stop.clone(), max.clone());
        let t = std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                m.fetch_max(mem().0, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Sampler { stop, max, t: Some(t) }
    }
    fn finish(mut self) -> u64 {
        self.stop.store(true, Ordering::Relaxed);
        self.t.take().map(|t| t.join());
        self.max.load(Ordering::Relaxed)
    }
}

/// Longest wait for the store lock seen by a probe thread.
struct LockProbe {
    stop: Arc<AtomicBool>,
    t: Option<std::thread::JoinHandle<f64>>,
}
impl LockProbe {
    fn new(s: Arc<Store>) -> LockProbe {
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let t = std::thread::spawn(move || {
            let mut worst = 0f64;
            while !st.load(Ordering::Relaxed) {
                let t = Instant::now();
                s.with(|r| r.counter());
                worst = worst.max(t.elapsed().as_secs_f64() * 1000.0);
                std::thread::sleep(Duration::from_micros(500));
            }
            worst
        });
        LockProbe { stop, t: Some(t) }
    }
    fn finish(mut self) -> f64 {
        self.stop.store(true, Ordering::Relaxed);
        self.t.take().unwrap().join().unwrap()
    }
}

struct Dev {
    name: String,
    store: Arc<Store>,
    node: Option<Node>,
    notes: Arc<Mutex<Vec<Note>>>,
}

fn node_cfg(ws: &str, dk: &[u8; 32], app: &FsPath, notes: Arc<Mutex<Vec<Note>>>) -> NodeConfig {
    let mut c = NodeConfig::new(ws, RoomSecrets::from_dk(dk));
    c.stun = None;
    let ms = Duration::from_millis;
    c.timeouts = Some(gleanash_net::Timeouts { leave_grace: ms(1000), direct_retry: ms(1000), direct_retry_max: ms(4000), ice: ms(5000), ..Default::default() });
    c.instance = Some(format!("inst-{}", app.to_string_lossy().bytes().map(|b| b as usize).sum::<usize>()));
    c.sync = Config { role: Role::Archive, ..Config::default() };
    c.state_path = Some(app.join("sync-state.json"));
    // Records only: these items have no blobs to back-fill.
    c.has_kind = Some(Arc::new(|_, _| false));
    c.notify = Some(Arc::new(move |n: &Note| {
        if let Note::Error { text } = n {
            eprintln!("  note: {text}");
        }
        notes.lock().unwrap().push(n.clone())
    }));
    c
}

fn start(name: &str, store: Arc<Store>, app: &FsPath, ws: &str, dk: &[u8; 32]) -> Dev {
    std::fs::create_dir_all(app).unwrap();
    let notes = Arc::new(Mutex::new(vec![]));
    let node = Node::start(store.clone(), node_cfg(ws, dk, app, notes.clone())).unwrap();
    Dev { name: name.into(), store, node: Some(node), notes }
}

impl Dev {
    fn state(&self) -> (VClock, String) {
        self.store.with(|r| (r.vector().clone(), r.digest()))
    }
    fn node(&self) -> &Node {
        self.node.as_ref().unwrap()
    }
    fn stop(&mut self) {
        if let Some(n) = self.node.take() {
            n.stop();
        }
    }
    fn diverged(&self) -> bool {
        self.notes.lock().unwrap().iter().any(|n| matches!(n, Note::Diverged { .. }))
    }
    fn bytes(&self) -> (u64, u64) {
        let c = self.node().counters();
        (c.msg_bytes_out, c.msg_bytes_in)
    }
    fn stats(&self) -> MachineStats {
        self.node().query(|m, _| m.stats().clone()).unwrap()
    }
}

impl Drop for Dev {
    fn drop(&mut self) {
        self.stop();
    }
}

fn wait_until(what: &str, limit: Duration, mut f: impl FnMut() -> bool) -> Duration {
    let t = Instant::now();
    while !f() {
        if t.elapsed() > limit {
            panic!("timed out after {limit:?}: {what}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    t.elapsed()
}

fn converged(devs: &[&Dev]) -> bool {
    let s0 = devs[0].state();
    devs.iter().all(|d| d.state() == s0)
}

fn all_in_sync(devs: &[&Dev]) -> bool {
    devs.iter().all(|d| {
        let st = d.node().status();
        st.peers.len() == devs.len() - 1 && st.peers.iter().all(|p| p.sync == PeerSync::InSync)
    })
}

fn peers_up(devs: &[&Dev]) -> Duration {
    wait_until("peers connected and hello'd", Duration::from_secs(60), || {
        devs.iter().all(|d| {
            let st = d.node().status();
            st.peers.len() == devs.len() - 1 && st.peers.iter().all(|p| p.role.is_some())
        })
    })
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn copy_dir(from: &FsPath, to: &FsPath) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

fn close(d: Dev) {
    let mut d = d;
    d.stop();
    let s = d.store.clone();
    drop(d);
    if let Ok(s) = Arc::try_unwrap(s) {
        s.close().unwrap();
    }
}

fn dk() -> [u8; 32] {
    let mut k = [7u8; 32];
    for (i, b) in format!("{}{}", new_id(), std::process::id()).bytes().enumerate() {
        k[i % 32] = k[i % 32].wrapping_mul(31).wrapping_add(b);
    }
    k
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Child of phase 1: a new device receiving everything.
fn child_main() {
    let dir = PathBuf::from(std::env::var(CHILD).unwrap());
    let app = PathBuf::from(std::env::var(format!("{CHILD}_APP")).unwrap());
    let ws = std::env::var(format!("{CHILD}_WS")).unwrap();
    let want: usize = std::env::var(format!("{CHILD}_N")).unwrap().parse().unwrap();
    let h = std::env::var(format!("{CHILD}_DK")).unwrap();
    let mut dk = [0u8; 32];
    for i in 0..32 {
        dk[i] = u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap();
    }
    let store = Arc::new(Store::create(&dir, &app, "lib-bench", &keys(), Options::default()).unwrap());
    let sampler = Sampler::new();
    let t = Instant::now();
    let d = start("b", store.clone(), &app, &ws, &dk);
    wait_until("first sync (child)", Duration::from_secs(900), || store.with(|r| r.records().count()) >= want && all_in_sync(&[&d, &d]));
    let secs = t.elapsed().as_secs_f64();
    let peak_ws = sampler.finish();
    let (_, peak) = mem();
    let (o, i) = d.bytes();
    println!("\n@@ {secs} {peak_ws} {peak} {o} {i}");
    close(d);
}

#[test]
fn bench() {
    if std::env::var(CHILD).is_ok() {
        return child_main();
    }
    if std::env::var("SYNC_BENCH").is_err() {
        eprintln!("sync bench skipped (set SYNC_BENCH=1)");
        return;
    }
    let n: usize = std::env::var("SYNC_BENCH_ITEMS").ok().and_then(|s| s.parse().ok()).unwrap_or(50_000);
    let port: u16 = std::env::var("SYNC_BENCH_PORT").ok().and_then(|s| s.parse().ok()).unwrap_or(8871);
    let base = std::env::temp_dir().join(format!("gleanash-sync-bench-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let relay = Relay::start(port, &base);
    let ws = relay.ws.clone();
    let dk = dk();
    eprintln!("sync bench: {n} items + 200 folders, relay {ws} (one machine)");
    let p = |name: &str| (base.join(name).join("lib"), base.join(name).join("app"));

    // ---- 1. first sync to a new device (child process)
    let (da, aa) = p("a");
    let sa = Arc::new(Store::create(&da, &aa, "lib-bench", &keys(), Options::default()).unwrap());
    for chunk in (0..n).collect::<Vec<_>>().chunks(500) {
        sa.commit(&chunk.iter().map(|&k| Op::Put { id: format!("it{k:08}"), kind: "i".into(), v: sealed(k as u64 + 1, 450 + k % 200), k: None }).collect::<Vec<_>>()).unwrap();
    }
    sa.commit(&(0..200).map(|k| Op::Put { id: format!("fo{k:06}"), kind: "f".into(), v: sealed(k + 900_000, 200), k: None }).collect::<Vec<_>>()).unwrap();
    sa.flush_now().unwrap();
    sa.compact().unwrap();
    let total = n + 200;
    // The absent device of phase 4: a copy of the library as it is now.
    drop(Arc::try_unwrap(sa).ok().unwrap());
    let (de, ae) = p("e");
    copy_dir(&da, &de);
    let sa = Arc::new(Store::open(&da, &aa, Options::default()).unwrap());
    let a = start("a", sa, &aa, &ws, &dk);
    let (db, ab) = p("b");
    let (ws0, _) = mem();
    let sampler = Sampler::new();
    let t0 = Instant::now();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "bench", "--nocapture", "--test-threads=1"])
        .env(CHILD, &db)
        .env(format!("{CHILD}_APP"), &ab)
        .env(format!("{CHILD}_WS"), &ws)
        .env(format!("{CHILD}_N"), total.to_string())
        .env(format!("{CHILD}_DK"), hex(&dk))
        .output()
        .unwrap();
    let wall = t0.elapsed().as_secs_f64();
    let a_peak = sampler.finish();
    let so = String::from_utf8_lossy(&out.stdout);
    let line = so.lines().find_map(|l| l.split_once("@@ ").map(|x| x.1)).unwrap_or_else(|| panic!("child failed: {so} {}", String::from_utf8_lossy(&out.stderr)));
    let v: Vec<f64> = line.split_whitespace().map(|x| x.parse().unwrap()).collect();
    eprintln!(
        "[1] first sync of {total} records: {:.2} s on the receiver from its start ({wall:.2} s incl. process start and exit); receiver working set up to {} (peak {}), sender up to {} (was {} before); the receiver got {} of messages and sent {}",
        v[0],
        human(v[1] as u64),
        human(v[2] as u64),
        human(a_peak),
        human(ws0),
        human(v[4] as u64),
        human(v[3] as u64)
    );

    // ---- 2. steady state: one-edit latency
    let sb = Arc::new(Store::open(&db, &ab, Options::default()).unwrap());
    let b = start("b", sb, &ab, &ws, &dk);
    peers_up(&[&a, &b]);
    wait_until("a, b in sync", Duration::from_secs(120), || converged(&[&a, &b]) && all_in_sync(&[&a, &b]));
    let probe = LockProbe::new(a.store.clone());
    let mut lat = vec![];
    for k in 0..30 {
        let (from, to) = if k % 2 == 0 { (&a, &b) } else { (&b, &a) };
        let id = format!("it{:08}", (k * 7919) % n);
        let v = sealed(k as u64 + 5_000_000, 500);
        from.store.commit(&[Op::Put { id: id.clone(), kind: "i".into(), v: v.clone(), k: None }]).unwrap();
        let t = Instant::now();
        wait_until("one edit arrives", Duration::from_secs(20), || to.store.with(|r| r.record(&id).is_some_and(|x| x.vers.iter().any(|y| y.v == v))));
        lat.push(t.elapsed().as_secs_f64() * 1000.0);
        std::thread::sleep(Duration::from_millis(20));
    }
    let worst = probe.finish();
    eprintln!("[2] steady state at {total} records: one-edit latency median {:.1} ms, max {:.1} ms; store lock wait on the sender up to {worst:.1} ms", median(lat.clone()), lat.iter().cloned().fold(0.0, f64::max));
    // The whole-library passes the engine makes after changes (back-fill
    // rescan: `missing_blobs` per kind; local-only set: every item record).
    let t = Instant::now();
    let m = a.store.missing_blobs(gleanash_store::BlobKind::Thumb).len() + a.store.missing_blobs(gleanash_store::BlobKind::Original).len();
    let t_missing = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let lo = a.store.with(|r| r.records().filter(|x| x.kind == "i" && x.is_live() && a.store.has_blob(&x.id, gleanash_store::BlobKind::Original)).count());
    let t_lo = t.elapsed().as_secs_f64() * 1000.0;
    eprintln!("    whole-library passes after a change: missing_blobs (both kinds, {m} ids) {t_missing:.1} ms; local-only pass over every item under the store lock {t_lo:.1} ms ({lo} held)");

    // ---- 3. four devices, two writers, 3,000 random changes
    let (dc, ac) = p("c");
    let (dd, ad) = p("d");
    // c and d start as copies of a (they rotate their device ids on open).
    a.store.flush_now().unwrap();
    a.store.compact().unwrap();
    copy_dir(&da, &dc);
    copy_dir(&da, &dd);
    let c = start("c", Arc::new(Store::open(&dc, &ac, Options::default()).unwrap()), &ac, &ws, &dk);
    let d = start("d", Arc::new(Store::open(&dd, &ad, Options::default()).unwrap()), &ad, &ws, &dk);
    let all = [&a, &b, &c, &d];
    peers_up(&all);
    wait_until("four in sync", Duration::from_secs(120), || converged(&all) && all_in_sync(&all));
    std::thread::sleep(Duration::from_millis(500));
    let bytes0: Vec<(u64, u64)> = all.iter().map(|d| d.bytes()).collect();
    let stats0: Vec<MachineStats> = all.iter().map(|d| d.stats()).collect();
    let probe = LockProbe::new(c.store.clone());
    let t0 = Instant::now();
    std::thread::scope(|s| {
        for (w, dev) in [&a, &b].into_iter().enumerate() {
            s.spawn(move || {
                let mut x = 0x9e37_79b9u64 + w as u64;
                for k in 0..1500 {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    let r = (x % 100) as usize;
                    let id = format!("it{:08}", (x / 100) as usize % n);
                    let op = if r < 80 {
                        Op::Put { id, kind: "i".into(), v: sealed(x, 500), k: None }
                    } else if r < 90 {
                        Op::Put { id: format!("new-{}-{w}-{k}", dev.name), kind: "i".into(), v: sealed(x, 500), k: None }
                    } else {
                        Op::Delete { id }
                    };
                    dev.store.commit(&[op]).unwrap();
                    if k % 50 == 0 {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
            });
        }
    });
    let t_write = t0.elapsed();
    let t = wait_until("four devices converge", Duration::from_secs(600), || converged(&all));
    wait_until("four in sync", Duration::from_secs(60), || all_in_sync(&all));
    let worst = probe.finish();
    std::thread::sleep(Duration::from_millis(500));
    let wire: u64 = all.iter().zip(&bytes0).map(|(d, b0)| d.bytes().0 - b0.0).sum();
    let stats: Vec<MachineStats> = all.iter().map(|d| d.stats()).collect();
    let listings: u64 = stats.iter().zip(&stats0).map(|(s, s0)| s.listings_out - s0.listings_out).sum();
    let deltas: u64 = stats.iter().zip(&stats0).map(|(s, s0)| s.deltas_out - s0.deltas_out).sum();
    let gaps: u64 = stats.iter().zip(&stats0).map(|(s, s0)| s.gaps - s0.gaps).sum();
    eprintln!(
        "[3] 4 devices, 2 writers, 3,000 random changes at {total} records: written in {:.2} s, converged {:.2} s after the last write; {} of messages on the wire (all devices), {deltas} delta messages, {gaps} gaps, {listings} full reconciles; store lock wait on a reader up to {worst:.1} ms",
        t_write.as_secs_f64(),
        t.as_secs_f64(),
        human(wire)
    );
    assert_eq!(listings, 0, "no full reconcile expected");
    assert!(all.iter().all(|d| !d.diverged()));

    // ---- 4. long-absent device: the others pruned tombs past it
    let tombs = a.store.with(|r| r.tomb_count());
    close(b);
    close(c);
    close(d);
    let ah = aa.clone();
    close(a);
    let small = || Options { tomb_cap: 10, ..Options::default() };
    let sa = Arc::new(Store::open(&da, &ah, small()).unwrap());
    let h = sa.with(|r| r.horizon().clone());
    let se = Arc::new(Store::open(&de, &ae, Options::default()).unwrap());
    assert!(!se.with(|r| r.vector().dominates(&h)), "e does not cover a's horizon ({tombs} tombs)");
    let a = start("a", sa, &ah, &ws, &dk);
    let me_ws = mem().0;
    let sampler = Sampler::new();
    let t0 = Instant::now();
    let e = start("e", se, &ae, &ws, &dk);
    peers_up(&[&a, &e]);
    let t = wait_until("full reconcile converges", Duration::from_secs(600), || converged(&[&a, &e]));
    let peak = sampler.finish();
    let (fulls, listings) = (e.stats().fulls_in, a.stats().listings_out);
    std::thread::sleep(Duration::from_millis(400));
    let (ao, ai) = a.bytes();
    eprintln!(
        "[4] long-absent device at {total} records: converged {:.2} s after start ({:.2} s after hello), full reconciles applied {fulls}, listings sent {listings}; {} sent by the up-to-date side, {} by the absent one; this process (both nodes) working set up to {} (was {})",
        t0.elapsed().as_secs_f64(),
        t.as_secs_f64(),
        human(ao),
        human(ai),
        human(peak),
        human(me_ws)
    );
    assert!(fulls >= 1 && listings >= 1, "went through a full reconcile");
    assert!(!a.diverged() && !e.diverged());
    close(a);
    close(e);
    drop(relay);
    std::thread::sleep(Duration::from_millis(300));
    let _ = std::fs::remove_dir_all(&base);
}

// ------------------------------------------------------------------ transfer volume (F1, F2)

/// Transfer volume of record sync (VERIFY_FINDINGS F1, F2), measured on real
/// machines over a simulated network (deterministic, no relay): every device
/// connected to every other, per direction one FIFO link with a latency and a
/// bandwidth (direct 20 ms / 40 MB/s, tunnel 60 ms / 4 MB/s), timers at the
/// machines' deadlines, flushes answered at once. Skipped unless
/// `SYNC_VOLUME` is set:
///
///   SYNC_VOLUME=1 cargo test -p gleanash-sync --features native --release --test bench volume -- --nocapture
///
/// Reports, for 2–6 connected devices: messages, bytes and record-carrying
/// delta pieces for one change and for 100 changes (made on one device, until
/// quiet); and for a new device joining 4 devices online with
/// `SYNC_VOLUME_ITEMS` records (default 50,000; one of them on a direct path,
/// the others behind the relay): bytes it receives, delta pieces with records
/// it gets, and the most bytes of incomplete deltas it held at once (the
/// assembler: what a receiver keeps in memory before applying).
#[test]
fn volume() {
    if std::env::var("SYNC_VOLUME").is_err() {
        eprintln!("skipped (set SYNC_VOLUME=1)");
        return;
    }
    println!("| devices | 1 change: messages | bytes | pieces with records | 100 changes: messages | bytes | pieces with records |");
    println!("|---|---|---|---|---|---|---|");
    for n in 2..=6 {
        let one = vol::steady(n, 1);
        let many = vol::steady(n, 100);
        println!("| {n} | {} | {} | {} | {} | {} | {} |", one.msgs, one.bytes, one.pieces, many.msgs, many.bytes, many.pieces);
    }
    let items: usize = std::env::var("SYNC_VOLUME_ITEMS").ok().and_then(|v| v.parse().ok()).unwrap_or(50_000);
    let j = vol::join(items);
    println!();
    println!("| new device, 4 online, {items} records | bytes received | pieces with records received | peak bytes held in incomplete deltas | library size (one copy) | simulated time to sync |");
    println!("|---|---|---|---|---|---|");
    println!("| | {} | {} | {} | {} | {:.1} s |", j.bytes_in, j.pieces_in, j.peak_held, j.library, j.ms as f64 / 1000.0);
}

mod vol {
    use gleanash_store::core::{Applied, Delta, Dot, Listing, Record, Replica, VClock};
    use gleanash_sync::*;
    use std::collections::{BTreeMap, VecDeque};

    pub struct Host {
        rep: Replica,
    }
    fn ce(e: gleanash_store::core::Error) -> HostError {
        HostError::Core(e)
    }
    impl gleanash_sync::Host for Host {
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
        fn apply_delta_owned(&mut self, d: Delta) -> Result<Applied, HostError> {
            self.rep.apply_delta_owned(d).map_err(ce)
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
        fn items(&self, _f: &mut dyn FnMut(&Record)) {}
        fn has_blob(&self, _: &str, _: BlobKind) -> bool {
            false
        }
        fn blob_len(&self, _: &str, _: BlobKind) -> Option<u64> {
            None
        }
        fn blob_partial(&self, _: &str, _: BlobKind) -> u64 {
            0
        }
        fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
            vec![]
        }
    }

    struct Dev {
        host: Host,
        m: Machine,
    }

    /// (deliver at, from, to, message)
    type Ev = (u64, usize, usize, Msg);

    struct Net {
        devs: Vec<Dev>,
        now: u64,
        q: VecDeque<Ev>,
        /// Per direction: when its link is free again.
        busy: BTreeMap<(usize, usize), u64>,
        direct: Box<dyn Fn(usize, usize) -> bool>,
        up: Vec<(usize, usize)>,
        msgs: u64,
        bytes: u64,
        pieces: u64,
        /// Per receiver: bytes received, pieces with records, and per sender the
        /// bytes of an incomplete delta (the assembler), and the most at once.
        rx: Vec<(u64, u64, BTreeMap<usize, u64>, u64)>,
    }

    fn name(i: usize) -> String {
        format!("p{i}")
    }

    impl Net {
        fn new(devs: Vec<Dev>, direct: Box<dyn Fn(usize, usize) -> bool>) -> Net {
            let n = devs.len();
            Net { devs, now: 1000, q: VecDeque::new(), busy: BTreeMap::new(), direct, up: vec![], msgs: 0, bytes: 0, pieces: 0, rx: (0..n).map(|_| (0, 0, BTreeMap::new(), 0)).collect() }
        }
        fn connect(&mut self, a: usize, b: usize) {
            self.up.push((a, b));
            let path = |x, y| if (self.direct)(x, y) { Path::Direct } else { Path::Tunnel };
            let (pa, pb) = (path(a, b), path(b, a));
            let (da, db) = (self.devs[b].host.rep.device().to_string(), self.devs[a].host.rep.device().to_string());
            self.feed(a, Input::PeerUp { peer: name(b), device: da, kind: "desktop".into(), path: pa });
            self.feed(b, Input::PeerUp { peer: name(a), device: db, kind: "desktop".into(), path: pb });
        }
        fn feed(&mut self, i: usize, input: Input) {
            let mut q = VecDeque::from([input]);
            while let Some(inp) = q.pop_front() {
                let d = &mut self.devs[i];
                let acts = d.m.handle(&mut d.host, self.now, inp);
                for a in acts {
                    match a {
                        Action::Send { peer, msg } => {
                            let to: usize = peer[1..].parse().unwrap();
                            let len = serde_json::to_string(&msg).unwrap().len() as u64;
                            self.msgs += 1;
                            self.bytes += len;
                            if matches!(&msg, Msg::Delta { records, .. } if !records.is_empty()) {
                                self.pieces += 1;
                            }
                            let (lat, bw) = if (self.direct)(i, to) { (20, 40_000) } else { (60, 4_000) }; // ms, bytes per ms
                            let free = self.busy.get(&(i, to)).copied().unwrap_or(0).max(self.now);
                            let done = free + len / bw;
                            self.busy.insert((i, to), done);
                            let at = done + lat;
                            let pos = self.q.iter().position(|e| e.0 > at).unwrap_or(self.q.len());
                            self.q.insert(pos, (at, i, to, msg));
                        }
                        Action::Flush => q.push_back(Input::Durable),
                        _ => {}
                    }
                }
            }
        }
        /// Deliver and run timers until nothing is in flight or due (or `limit` ms).
        fn run(&mut self, limit: u64) {
            let end = self.now + limit;
            loop {
                let next_msg = self.q.front().map(|e| e.0);
                let next_timer = self.devs.iter().filter_map(|d| d.m.next_deadline()).min();
                let t = match (next_msg, next_timer) {
                    (None, None) => break,
                    (a, b) => a.unwrap_or(u64::MAX).min(b.unwrap_or(u64::MAX)),
                };
                if t > end {
                    break;
                }
                // Timers far in the future with nothing in flight: quiet.
                if next_msg.is_none() && t > self.now + 30_000 {
                    break;
                }
                self.now = self.now.max(t);
                if next_msg == Some(t) {
                    let (_, from, to, msg) = self.q.pop_front().unwrap();
                    let len = serde_json::to_string(&msg).unwrap().len() as u64;
                    let r = &mut self.rx[to];
                    r.0 += len;
                    match &msg {
                        Msg::Delta { records, .. } => {
                            if !records.is_empty() {
                                r.1 += 1;
                            }
                            *r.2.entry(from).or_default() += len;
                            r.3 = r.3.max(r.2.values().sum());
                        }
                        Msg::DeltaEnd { .. } => {
                            r.2.remove(&from);
                        }
                        _ => {}
                    }
                    self.feed(to, Input::Message { peer: name(from), msg });
                } else {
                    for i in 0..self.devs.len() {
                        if self.devs[i].m.next_deadline().is_some_and(|d| d <= self.now) {
                            self.feed(i, Input::Tick);
                        }
                    }
                }
            }
        }
    }

    fn cfg(seed: u64) -> Config {
        Config { role: Role::Archive, seed, ..Config::default() }
    }

    fn dev(rep: Replica, seed: u64) -> Dev {
        let host = Host { rep };
        let m = Machine::new(cfg(seed), &host, None);
        Dev { host, m }
    }

    fn sealed(seed: u64) -> String {
        super::sealed(seed, 520)
    }

    pub struct Steady {
        pub msgs: u64,
        pub bytes: u64,
        pub pieces: u64,
    }

    /// `n` devices, all connected and in sync; device 0 makes `changes`
    /// changes (10 ms apart); count everything sent until quiet.
    pub fn steady(n: usize, changes: usize) -> Steady {
        let devs: Vec<Dev> = (0..n).map(|i| dev(Replica::new("lib", format!("d{i}")), i as u64 + 7)).collect();
        let mut net = Net::new(devs, Box::new(|_, _| true));
        for a in 0..n {
            for b in a + 1..n {
                net.connect(a, b);
            }
        }
        net.run(60_000);
        let base = (net.msgs, net.bytes, net.pieces);
        for k in 0..changes {
            net.devs[0].host.rep.put(&format!("rec{}", k % 37), "i", &sealed(k as u64), None).unwrap();
            net.feed(0, Input::Changed);
            net.now += 10;
            net.run(10);
        }
        net.run(600_000);
        let v0 = net.devs[0].host.rep.vector().clone();
        assert!(net.devs.iter().all(|d| d.host.rep.vector() == &v0), "not converged");
        Steady { msgs: net.msgs - base.0, bytes: net.bytes - base.1, pieces: net.pieces - base.2 }
    }

    pub struct Join {
        pub bytes_in: u64,
        pub pieces_in: u64,
        pub peak_held: u64,
        pub library: u64,
        pub ms: u64,
    }

    /// Four devices hold `items` records (in sync); a fifth, empty, connects
    /// to all at once (direct to device 0, through the relay to the others).
    pub fn join(items: usize) -> Join {
        let mut base = Replica::new("lib", "d0");
        for k in 0..items {
            base.put(&format!("item{k}"), "i", &sealed(k as u64), None).unwrap();
        }
        let library = serde_json::to_string(&base.delta_for(&VClock::new()).unwrap().records).unwrap().len() as u64;
        let mut devs = vec![];
        for i in 0..4 {
            let mut r = base.clone();
            if i > 0 {
                r.rotate(format!("d{i}")).unwrap();
            }
            devs.push(dev(r, i as u64 + 11));
        }
        devs.push(dev(Replica::new("lib", "d4"), 99));
        let mut net = Net::new(devs, Box::new(|a, b| (a == 0 && b == 4) || (a == 4 && b == 0)));
        for a in 0..4 {
            for b in a + 1..4 {
                net.connect(a, b);
            }
        }
        net.run(60_000);
        let t0 = net.now;
        for a in 0..4 {
            net.connect(a, 4);
        }
        net.run(3_600_000);
        assert_eq!(net.devs[4].host.rep.vector(), net.devs[0].host.rep.vector(), "the new device did not catch up");
        Join { bytes_in: net.rx[4].0, pieces_in: net.rx[4].1, peak_held: net.rx[4].3, library, ms: net.now - t0 }
    }

    #[allow(dead_code)]
    fn _unused(_: Dot) {}
}
