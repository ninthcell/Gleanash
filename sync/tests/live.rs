//! The sync engine with the real store and the real transport over a local
//! relay (`relay/test/dev.mjs`, wrangler dev; needs `npm install` in relay/).
//! One relay for all scenarios, each in its own room:
//!
//! 1. two devices, edits both ways (one-edit latency, both directions);
//! 2. three devices, concurrent edits on all, forwarding;
//! 3. first sync of 3,000 records to a new device (time, throughput);
//! 4. blob back-fill with the receiver in a child process killed mid-transfer
//!    and restarted (resumes at its offset);
//! 5. a long-absent device whose vector no longer covers the horizon (full
//!    reconcile);
//! 6. a duplicated library folder (device-id rotation on open), three-way;
//! 7. forced tunnel (direct paths off): only originals within the limit cross
//!    (local-only on a cache device), a user request crosses within the 10 MiB
//!    hard cap; a larger original stays direct-only even for a user request.
//! 8. time for a new item, an edit and a preview to reach the other device with a back-fill backlog
//!    (LIVE_BACKLOG, LIVE_TRIALS).
//! 9. an original read while it arrives: a download made slow by
//!    its segment check, read through `Store::part_reader` as it grows: ranges inside the verified
//!    front equal the plaintext, the first range past it is `NotYet`, the placed file reads at the end.
//! 10. the end of an original read while it arrives (a video whose `moov` box
//!    is last): over the direct path the tail is asked for ahead (`Node::want_range`), kept in memory, and
//!    read through the segment opener, equal to the plaintext, long before the slow download ends;
//!    the bytes that came this way are counted and are within one request; the ranges go with the download.
//!
//! `cargo test -p gleanash-sync --features native --release --test live -- --nocapture`
//! (`LIVE_PORT` relay port, default 8861; `LIVE_ONLY=3` one scenario).

use gleanash_net::RoomSecrets;
use gleanash_store::core::Op;
use gleanash_store::{new_id, KeyBundle, Options, Store};
use gleanash_sync::native::{Node, NodeConfig, SegFeed};
use gleanash_sync::*;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path as FsPath, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CHILD: &str = "GLEANASH_SYNC_LIVE_CHILD";

// ------------------------------------------------------------------ relay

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

// ------------------------------------------------------------------ devices

fn dk_for(tag: &str) -> [u8; 32] {
    let seed = format!("{tag}{}{}", new_id(), std::process::id());
    let mut dk = [0u8; 32];
    for (i, b) in seed.bytes().enumerate() {
        dk[i % 32] = dk[i % 32].wrapping_mul(31).wrapping_add(b);
    }
    dk
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> [u8; 32] {
    let mut o = [0u8; 32];
    for i in 0..32 {
        o[i] = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    o
}

struct Dev {
    name: String,
    store: Arc<Store>,
    node: Option<Node>,
    notes: Arc<Mutex<Vec<Note>>>,
}

fn keys() -> KeyBundle {
    KeyBundle { salt: "cw==".into(), iter: 1, wrapped_dk: "dw==".into(), ..Default::default() }
}

fn create(base: &FsPath, name: &str, lib: &str) -> (Arc<Store>, PathBuf, PathBuf) {
    let (dir, app) = (base.join(name).join("lib"), base.join(name).join("app"));
    let s = Store::create(&dir, &app, lib, &keys(), Options::default()).unwrap();
    (Arc::new(s), dir, app)
}

struct Opt {
    role: Role,
    direct: bool,
    limit: u64,
    /// The transport's window of unacknowledged bytes (None: its default, 8 MiB).
    window: Option<usize>,
}

impl Default for Opt {
    fn default() -> Opt {
        Opt { role: Role::Archive, direct: true, limit: 20 * 1024 * 1024, window: None }
    }
}

fn node_cfg(ws: &str, dk: &[u8; 32], app: &FsPath, o: &Opt, notes: Arc<Mutex<Vec<Note>>>) -> NodeConfig {
    let mut c = NodeConfig::new(ws, RoomSecrets::from_dk(dk));
    c.stun = None;
    c.direct = o.direct;
    c.window = o.window;
    if std::env::var("LIVE_DEFAULT_TIMEOUTS").is_err() {
        // Shorter transport timers (as net's own tests do): a restarted peer
        // is noticed and its direct path retried within seconds.
        let ms = Duration::from_millis;
        c.timeouts = Some(gleanash_net::Timeouts { leave_grace: ms(1000), direct_retry: ms(1000), direct_retry_max: ms(4000), ice: ms(5000), ..Default::default() });
    }
    c.instance = Some(format!("inst-{}", app.display().to_string().len() + app.to_string_lossy().bytes().map(|b| b as usize).sum::<usize>()));
    c.sync = Config { role: o.role, tunnel_original_limit: o.limit, ..Config::default() };
    c.state_path = Some(app.join("sync-state.json"));
    // The files here are not sealed with item keys (no session): every copy
    // counts as checked. The checks themselves are in tests/sim.rs and the
    // app's tests.
    c.verify = Some(Arc::new(|id: &str, _: gleanash_sync::BlobKind, _: gleanash_sync::native::BlobSrc| (gleanash_sync::Verdict::Good, format!("fk-{id}"))));
    // Scenario 4's originals are real segmented files (docs/FILE_FORMAT.md)
    // under a key per id: downloads are checked segment by segment.
    c.seg_check = Some(Arc::new(|id: &str, kind: BlobKind| {
        // Scenario 9's "play" originals are checked slowly: the download takes seconds.
        let delay = if id.starts_with("play") { Duration::from_millis(15) } else { Duration::ZERO };
        (kind == BlobKind::Original && (id.starts_with("blob") || id.starts_with("play")))
            .then(|| Box::new(Feed(gleanash_fileseal::PrefixVerifier::new(&seal_key(id), &format!("gleanash:original:{id}")), delay)) as Box<dyn SegFeed>)
    }));
    c.notify = Some(Arc::new(move |n: &Note| {
        if let Note::Error { text } = n {
            eprintln!("  note: {text}");
        }
        notes.lock().unwrap().push(n.clone())
    }));
    c
}

fn start(name: &str, store: Arc<Store>, dir: PathBuf, app: PathBuf, ws: &str, dk: &[u8; 32], o: Opt) -> Dev {
    std::fs::create_dir_all(&app).unwrap();
    let notes = Arc::new(Mutex::new(vec![]));
    let node = Node::start(store.clone(), node_cfg(ws, dk, &app, &o, notes.clone())).unwrap();
    let _ = dir;
    Dev { name: name.into(), store, node: Some(node), notes }
}

impl Dev {
    fn put(&self, n: usize, tag: &str) -> Vec<String> {
        let mut ids = vec![];
        for i in 0..n {
            let id = new_id();
            self.store.commit(&[Op::Put { id: id.clone(), kind: "i".into(), v: format!("sealed-{tag}-{i}-{}", "x".repeat(300)), k: None }]).unwrap();
            ids.push(id);
        }
        ids
    }
    fn state(&self) -> (gleanash_store::core::VClock, String) {
        self.store.with(|r| (r.vector().clone(), r.digest()))
    }
    fn stop(&mut self) {
        if let Some(n) = self.node.take() {
            n.stop();
        }
    }
    fn diverged(&self) -> bool {
        self.notes.lock().unwrap().iter().any(|n| matches!(n, Note::Diverged { .. }))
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
        let st = d.node.as_ref().unwrap().status();
        st.peers.len() == devs.len() - 1 && st.peers.iter().all(|p| p.sync == PeerSync::InSync)
    })
}

fn peers_up(devs: &[&Dev]) -> Duration {
    wait_until("peers connected and hello'd", Duration::from_secs(60), || {
        devs.iter().all(|d| {
            let st = d.node.as_ref().unwrap().status();
            st.peers.len() == devs.len() - 1 && st.peers.iter().all(|p| p.role.is_some())
        })
    })
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

// ------------------------------------------------------------------ scenarios

fn two_devices(base: &FsPath, ws: &str) {
    let dk = dk_for("two");
    let (sa, da, aa) = create(base, "two-a", "lib-two");
    let (sb, db, ab) = create(base, "two-b", "lib-two");
    let a = start("a", sa, da, aa, ws, &dk, Opt::default());
    let b = start("b", sb, db, ab, ws, &dk, Opt { role: Role::Cache, ..Opt::default() });
    let up = peers_up(&[&a, &b]);
    a.put(20, "a");
    b.put(20, "b");
    let t = wait_until("two devices converge", Duration::from_secs(30), || converged(&[&a, &b]));
    // One edit, then poll the other store: latency both ways.
    let mut lat = vec![];
    for k in 0..20 {
        let (from, to) = if k % 2 == 0 { (&a, &b) } else { (&b, &a) };
        let id = from.put(1, "lat").pop().unwrap();
        lat.push(wait_until("one edit arrives", Duration::from_secs(10), || to.store.with(|r| r.record(&id).is_some())).as_secs_f64() * 1000.0);
    }
    wait_until("in sync", Duration::from_secs(10), || converged(&[&a, &b]) && all_in_sync(&[&a, &b]));
    let path = a.node.as_ref().unwrap().status().peers[0].path;
    eprintln!("[1] two devices: peers up {:.2} s, 40 records converge {:.0} ms, one-edit latency median {:.1} ms max {:.1} ms (path {path:?})", up.as_secs_f64(), t.as_secs_f64() * 1000.0, median(lat.clone()), lat.iter().cloned().fold(0.0, f64::max));
    assert!(!a.diverged() && !b.diverged());
}

fn three_devices(base: &FsPath, ws: &str) {
    let dk = dk_for("three");
    let mut devs = vec![];
    for n in ["a", "b", "c"] {
        let (s, d, ap) = create(base, &format!("three-{n}"), "lib-three");
        devs.push(start(n, s, d, ap, ws, &dk, Opt { role: if n == "c" { Role::Cache } else { Role::Archive }, ..Opt::default() }));
    }
    let refs: Vec<&Dev> = devs.iter().collect();
    peers_up(&refs);
    let t0 = Instant::now();
    std::thread::scope(|s| {
        for d in &devs {
            s.spawn(move || {
                for k in 0..10 {
                    d.put(10, &format!("{}{k}", d.name));
                    std::thread::sleep(Duration::from_millis(30));
                }
            });
        }
    });
    // Concurrent edits of the same records from all three.
    let shared: Vec<String> = devs[0].put(10, "shared");
    wait_until("shared records everywhere", Duration::from_secs(20), || devs.iter().all(|d| shared.iter().all(|id| d.store.with(|r| r.record(id).is_some()))));
    for (i, d) in devs.iter().enumerate() {
        for id in &shared {
            d.store.commit(&[Op::Put { id: id.clone(), kind: "i".into(), v: format!("edit-{i}"), k: None }]).unwrap();
        }
    }
    let t = wait_until("three devices converge", Duration::from_secs(60), || converged(&refs));
    wait_until("three in sync", Duration::from_secs(20), || all_in_sync(&refs));
    let siblings = devs[0].store.with(|r| shared.iter().map(|id| r.record(id).unwrap().vers.len()).max().unwrap());
    let st: Vec<_> = devs.iter().map(|d| d.node.as_ref().unwrap().query(|m, _| m.stats().clone()).unwrap()).collect();
    eprintln!("[2] three devices: 310 records + 3×10 concurrent edits converge {:.2} s after the first edit ({:.2} s after the last), up to {siblings} siblings; machine stats {st:?}", t0.elapsed().as_secs_f64(), t.as_secs_f64());
    assert!(devs.iter().all(|d| !d.diverged()));
}

fn first_sync(base: &FsPath, ws: &str) {
    let dk = dk_for("first");
    let (sa, da, aa) = create(base, "first-a", "lib-first");
    let n = 3000;
    let t = Instant::now();
    sa.commit(&(0..n).map(|i| Op::Put { id: format!("rec{i:05}"), kind: "i".into(), v: format!("sealed-{i}-{}", "y".repeat(400)), k: None }).collect::<Vec<_>>()).unwrap();
    sa.flush_now().unwrap();
    let bytes = sa.delta_for(&Default::default()).map(|d| serde_json::to_string(&d).unwrap().len()).unwrap();
    eprintln!("    ({n} records committed in {:.2} s, delta {:.1} KB)", t.elapsed().as_secs_f64(), bytes as f64 / 1024.0);
    let a = start("a", sa, da, aa, ws, &dk, Opt::default());
    let (sb, db, ab) = create(base, "first-b", "lib-first");
    let t0 = Instant::now();
    let b = start("b", sb, db, ab, ws, &dk, Opt::default());
    let up = peers_up(&[&a, &b]);
    wait_until("first sync", Duration::from_secs(120), || converged(&[&a, &b]));
    assert_eq!(b.store.with(|r| r.records().count()), n);
    let path = b.node.as_ref().unwrap().status().peers[0].path;
    eprintln!(
        "[3] first sync of {n} records: {:.2} s from start ({:.2} s after hello), {:.0} records/s, {:.2} MB/s of delta JSON (path {path:?})",
        t0.elapsed().as_secs_f64(),
        (t0.elapsed() - up).as_secs_f64(),
        n as f64 / (t0.elapsed() - up).as_secs_f64(),
        bytes as f64 / 1e6 / (t0.elapsed() - up).as_secs_f64()
    );
}

/// Run 1 of scenario 4: the child's download stops for good inside one file, once more than `at` bytes of originals have come
/// in all and 2 MiB of that file (a checkpoint has then recorded verified segments), and says so. The parent kills it there.
/// A kill on a sample of the received bytes could land right after a file was stored, with nothing to resume from.
struct Stall {
    feed: Feed,
    own: u64,
    all: Arc<AtomicU64>,
    at: u64,
}
impl SegFeed for Stall {
    fn feed(&mut self, d: &[u8]) -> Result<Option<u64>, ()> {
        let all = self.all.fetch_add(d.len() as u64, Ordering::SeqCst) + d.len() as u64;
        self.own += d.len() as u64;
        if all > self.at && self.own > 2 * gleanash_store::PART_CHECKPOINT {
            println!("@@stall {all}");
            loop {
                std::thread::park();
            }
        }
        self.feed.feed(d)
    }
    fn more_follows(&mut self) -> Result<Option<u64>, ()> {
        self.feed.more_follows()
    }
}

/// Child process of `backfill_kill`: an archive receiving originals.
fn child_main() {
    let dir = PathBuf::from(std::env::var(CHILD).unwrap());
    let app = PathBuf::from(std::env::var(format!("{CHILD}_APP")).unwrap());
    let ws = std::env::var(format!("{CHILD}_WS")).unwrap();
    let dk = unhex(&std::env::var(format!("{CHILD}_DK")).unwrap());
    let store = Arc::new(Store::open(&dir, &app, Options::default()).unwrap());
    let notes = Arc::new(Mutex::new(vec![]));
    let mut cfg = node_cfg(&ws, &dk, &app, &Opt::default(), notes);
    if let Ok(at) = std::env::var(format!("{CHILD}_STALL")) {
        let (at, all) = (at.parse().unwrap(), Arc::new(AtomicU64::new(0)));
        cfg.seg_check = Some(Arc::new(move |id: &str, kind: BlobKind| {
            (kind == BlobKind::Original).then(|| {
                let feed = Feed(gleanash_fileseal::PrefixVerifier::new(&seal_key(id), &format!("gleanash:original:{id}")), Duration::ZERO);
                Box::new(Stall { feed, own: 0, all: all.clone(), at }) as Box<dyn SegFeed>
            })
        }));
    }
    let node = Node::start(store.clone(), cfg).unwrap();
    let t = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let c = node.counters();
        let st = node.status();
        let have = store.status().originals;
        let path = st.peers.first().map(|p| format!("{:?}", p.path)).unwrap_or_default();
        let total_records = store.with(|r| r.records().count());
        println!("@@ {} {} {} {} {}", c.blob_bytes_in, have, total_records, path, store.missing_blobs(BlobKind::Original).len());
        if total_records > 0 && store.missing_blobs(BlobKind::Original).is_empty() && store.missing_blobs(BlobKind::Thumb).is_empty() {
            println!("@@done {:.2}", t.elapsed().as_secs_f64());
            break;
        }
    }
    node.stop();
    drop(store);
}

/// The file key of scenario 4's item `id` (no records are opened here).
fn seal_key(id: &str) -> [u8; 32] {
    let mut k = [0u8; 32];
    for (i, b) in id.bytes().enumerate() {
        k[i % 32] ^= b.wrapping_mul(31).wrapping_add(i as u8);
    }
    k
}

struct Feed(gleanash_fileseal::PrefixVerifier, Duration);
impl SegFeed for Feed {
    fn feed(&mut self, d: &[u8]) -> Result<Option<u64>, ()> {
        std::thread::sleep(self.1);
        self.0.feed(d).map_err(|_| ())
    }
    fn more_follows(&mut self) -> Result<Option<u64>, ()> {
        self.0.more_follows().map_err(|_| ())
    }
}

/// The durable lengths of the partial downloads in a library folder.
fn part_records(dir: &FsPath) -> Vec<(String, u64)> {
    let Ok(rd) = std::fs::read_dir(dir.join("tmp")) else { return vec![] };
    rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".len"))
        .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).ok()?.split(' ').next()?.trim().parse().ok()?)))
        .collect()
}

fn blob_bytes(seed: usize, len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 131 + seed * 7) % 251) as u8).collect()
}

fn backfill_kill(base: &FsPath, ws: &str) {
    let dk = dk_for("kill");
    let (sa, da, aa) = create(base, "kill-a", "lib-kill");
    let (n, size) = (12usize, 4 * 1024 * 1024);
    let mut ids = vec![];
    let mut sealed = vec![];
    for i in 0..n {
        let id = format!("blob{i:04}");
        let s = gleanash_fileseal::seal_bytes(&seal_key(&id), &format!("gleanash:original:{id}"), &blob_bytes(i, size));
        sa.put_original(&id, &mut &s[..]).unwrap();
        sealed.push(s);
        sa.put_preview(&id, &blob_bytes(i, 2000)).unwrap();
        sa.commit(&[Op::Put { id: id.clone(), kind: "i".into(), v: format!("sealed-{i}"), k: None }]).unwrap();
        ids.push(id);
    }
    let a = start("a", sa, da, aa, ws, &dk, Opt::default());
    let (sb, db, ab) = create(base, "kill-b", "lib-kill");
    drop(sb); // the child opens it
    let total = sealed.iter().map(|s| s.len() as u64).sum::<u64>();
    let spawn = |stall: Option<u64>| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        if let Some(at) = stall {
            cmd.env(format!("{CHILD}_STALL"), at.to_string());
        }
        cmd.args(["--exact", "live", "--nocapture", "--test-threads=1"])
            .env(CHILD, &db)
            .env(format!("{CHILD}_APP"), &ab)
            .env(format!("{CHILD}_WS"), ws)
            .env(format!("{CHILD}_DK"), hex(&dk))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    // Run 1: the child stops inside a download once a third of the bytes arrived (`Stall`), and is
    // killed there.
    let t0 = Instant::now();
    let mut c = spawn(Some(total / 3));
    let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
    let (mut got1, mut path) = (0u64, String::new());
    loop {
        let Some(Ok(l)) = lines.next() else { panic!("child ended early") };
        if let Some(fed) = l.strip_prefix("@@stall ") {
            got1 = got1.max(fed.parse().unwrap());
            break;
        }
        let Some(rest) = l.strip_prefix("@@ ") else { continue };
        let f: Vec<&str> = rest.split(' ').collect();
        got1 = f[0].parse().unwrap();
        path = f[3].to_string();
        assert!(t0.elapsed() < Duration::from_secs(120), "no progress: {rest}");
    }
    c.kill().unwrap();
    let _ = c.wait();
    let t1 = t0.elapsed();
    let parts: u64 = std::fs::read_dir(db.join("tmp")).map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("in-original")).map(|e| e.metadata().map(|m| m.len()).unwrap_or(0)).sum()).unwrap_or(0);
    // Only whole verified segments are durable progress: every recorded
    // length is 0 or the header plus whole segments.
    let recs = part_records(&db);
    let seg = (1u64 << gleanash_fileseal::SEG_LOG) + gleanash_fileseal::TAG_LEN as u64;
    for (f, len) in &recs {
        assert!(*len == 0 || (*len - gleanash_fileseal::HEADER_LEN as u64) % seg == 0, "{f}: durable length {len} is not at a segment boundary");
    }
    let resumable: u64 = recs.iter().map(|r| r.1).sum();
    // Run 2: restart; it must resume, not start over.
    std::thread::sleep(Duration::from_millis(300));
    let t2 = Instant::now();
    let mut c = spawn(None);
    let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
    let mut got2 = 0u64;
    loop {
        let Some(Ok(l)) = lines.next() else { panic!("child 2 ended early") };
        if l.starts_with("@@done") {
            break;
        }
        let Some(rest) = l.strip_prefix("@@ ") else { continue };
        if std::env::var("LIVE_TRACE").is_ok() {
            eprintln!("  run2 {:.2}: {rest}", t2.elapsed().as_secs_f64());
        }
        got2 = rest.split(' ').next().unwrap().parse().unwrap();
        assert!(t2.elapsed() < Duration::from_secs(180), "run 2 stuck: {rest}");
    }
    let _ = c.wait();
    let t3 = t2.elapsed();
    // Verify every byte.
    let sb = Store::open(&db, &ab, Options::default()).unwrap();
    for (i, id) in ids.iter().enumerate() {
        let got = sb.read_blob(id, BlobKind::Original, 0, sealed[i].len() + 1).unwrap();
        assert!(got == sealed[i], "original {id} differs");
        assert_eq!(gleanash_fileseal::open_bytes(&seal_key(id), &format!("gleanash:original:{id}"), &got).unwrap(), blob_bytes(i, size));
        assert_eq!(sb.read_blob(id, BlobKind::Thumb, 0, 5000).unwrap(), blob_bytes(i, 2000));
    }
    drop(sb);
    eprintln!(
        "[4] back-fill {n} × {} MB originals: killed after {:.2} s at {:.1} MB received ({:.1} MB in part files, path {path}); restart finished in {:.2} s receiving {:.1} MB; total received {:.1} MB for {:.1} MB of data; {:.1} MB/s overall",
        size / (1024 * 1024),
        t1.as_secs_f64(),
        got1 as f64 / 1e6,
        parts as f64 / 1e6,
        t3.as_secs_f64(),
        got2 as f64 / 1e6,
        (got1 + got2) as f64 / 1e6,
        total as f64 / 1e6,
        total as f64 / 1e6 / (t1 + t3).as_secs_f64()
    );
    eprintln!("[4] resumable after the kill: {:.1} MB in {} part records, all at segment boundaries", resumable as f64 / 1e6, recs.len());
    assert!(parts > 0, "a partial download survives the kill");
    assert!(resumable > 0, "verified segments were kept as progress");
    assert!(got1 + got2 < total + total / 4, "resumed instead of starting over ({} of {total})", got1 + got2);
    drop(a);
}

fn long_absent(base: &FsPath, ws: &str) {
    let dk = dk_for("absent");
    let opts = || Options { tomb_cap: 5, ..Options::default() };
    let mk = |name: &str| {
        let (dir, app) = (base.join(name).join("lib"), base.join(name).join("app"));
        let s = Store::create(&dir, &app, "lib-absent", &keys(), opts()).unwrap();
        (Arc::new(s), dir, app)
    };
    let (sa, da, aa) = mk("absent-a");
    let (sc, dc, ac) = mk("absent-c");
    let a = start("a", sa, da, aa, ws, &dk, Opt::default());
    let mut c = start("c", sc, dc.clone(), ac.clone(), ws, &dk, Opt::default());
    let ids = a.put(60, "a");
    wait_until("c has everything", Duration::from_secs(30), || converged(&[&a, &c]));
    // c goes away; a deletes 40 records (tomb cap 5: the horizon passes c).
    c.stop();
    let cstore = c.store.clone();
    drop(c);
    drop(Arc::try_unwrap(cstore).ok().unwrap());
    for id in &ids[..40] {
        a.store.commit(&[Op::Delete { id: id.clone() }]).unwrap();
    }
    a.put(10, "later");
    let h = a.store.with(|r| r.horizon().clone());
    assert!(!h.is_empty(), "the horizon moved");
    let sc = Arc::new(Store::open(&dc, &ac, opts()).unwrap());
    assert!(!sc.with(|r| r.vector().dominates(&h)), "c does not cover a's horizon");
    let t0 = Instant::now();
    let c = start("c", sc, dc, ac, ws, &dk, Opt::default());
    let t = wait_until("full reconcile converges", Duration::from_secs(60), || converged(&[&a, &c]));
    let live = c.store.with(|r| r.records().filter(|x| x.is_live()).count());
    let fulls = c.node.as_ref().unwrap().query(|m, _| m.stats().fulls_in).unwrap();
    let listings = a.node.as_ref().unwrap().query(|m, _| m.stats().listings_out).unwrap();
    eprintln!("[5] long-absent device: horizon passed, converged {:.2} s after restart ({:.2} s after hello), {live} live records, full reconciles applied {fulls}, listings sent {listings}", t0.elapsed().as_secs_f64(), t.as_secs_f64());
    assert_eq!(live, 30);
    assert!(fulls >= 1 && listings >= 1, "went through a full reconcile");
    assert!(!a.diverged() && !c.diverged());
}

fn copied_folder(base: &FsPath, ws: &str) {
    let dk = dk_for("copy");
    let (sa, da, aa) = create(base, "copy-a", "lib-copy");
    sa.commit(&[Op::Put { id: "before".into(), kind: "i".into(), v: "x".into(), k: None }]).unwrap();
    let dev_a = sa.device();
    sa.flush_now().unwrap();
    drop(Arc::try_unwrap(sa).ok().unwrap());
    // Copy the closed folder (a backup, or a second PC).
    let da2 = base.join("copy-a2").join("lib");
    copy_dir(&da, &da2);
    let sa = Arc::new(Store::open(&da, &aa, Options::default()).unwrap());
    let sa2 = Arc::new(Store::open(&da2, &aa, Options::default()).unwrap());
    assert_eq!(sa.device(), dev_a, "the original keeps its id");
    assert_ne!(sa2.device(), dev_a, "the copy rotates on open");
    assert_eq!(sa2.rotated_on_open(), Some(dev_a.as_str()));
    let (sb, db, ab) = create(base, "copy-b", "lib-copy");
    let a = start("a", sa, da, aa.clone(), ws, &dk, Opt::default());
    let a2 = start("a2", sa2, da2, base.join("copy-a2").join("app"), ws, &dk, Opt::default());
    let b = start("b", sb, db, ab, ws, &dk, Opt::default());
    peers_up(&[&a, &a2, &b]);
    for d in [&a, &a2, &b] {
        d.put(30, &d.name);
    }
    let t = wait_until("copies converge", Duration::from_secs(60), || converged(&[&a, &a2, &b]));
    let devices: std::collections::BTreeSet<String> = [&a, &a2, &b].iter().map(|d| d.store.device()).collect();
    eprintln!("[6] duplicated folder: copy rotated on open ({} → {}), three devices converged in {:.2} s, {} distinct device ids", dev_a, a2.store.device(), t.as_secs_f64(), devices.len());
    assert_eq!(devices.len(), 3);
    assert!(!a.diverged() && !a2.diverged() && !b.diverged());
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

fn forced_tunnel(base: &FsPath, ws: &str) {
    let dk = dk_for("tunnel");
    let limit = 2 * 1024 * 1024;
    let (sp, dp, ap) = create(base, "tunnel-phone", "lib-tunnel");
    let (small, big, huge) = ("smallone".to_string(), "bigone01".to_string(), "huge0001".to_string());
    for (id, len) in [(&small, 1024 * 1024), (&big, 3 * 1024 * 1024), (&huge, RELAY_BLOB_CAP as usize + 1)] {
        sp.put_original(id, &mut &blob_bytes(len, len)[..]).unwrap();
        sp.put_preview(id, &blob_bytes(1, 1500)).unwrap();
        sp.commit(&[Op::Put { id: id.clone(), kind: "i".into(), v: format!("sealed-{id}"), k: None }]).unwrap();
    }
    let phone = start("phone", sp, dp, ap, ws, &dk, Opt { role: Role::Cache, direct: false, limit, window: None });
    let (sa, da, aa) = create(base, "tunnel-archive", "lib-tunnel");
    let archive = start("archive", sa, da, aa, ws, &dk, Opt { role: Role::Archive, direct: false, limit, window: None });
    peers_up(&[&phone, &archive]);
    let t0 = Instant::now();
    let t = wait_until("small original over the tunnel", Duration::from_secs(60), || {
        if std::env::var("LIVE_TRACE").is_ok() {
            let (a, p) = (archive.node.as_ref().unwrap().status(), phone.node.as_ref().unwrap().status());
            eprintln!("  {:.2} archive wanted {} parked {} {:?} | phone lo {:?} {:?}", t0.elapsed().as_secs_f64(), a.wanted, a.parked, a.peers.iter().map(|p| (p.sync, p.transfers.len())).collect::<Vec<_>>(), p.local_only, p.peers.iter().map(|p| (p.sync, p.transfers.len())).collect::<Vec<_>>());
            std::thread::sleep(Duration::from_millis(100));
        }
        archive.store.has_blob(&small, BlobKind::Original)
    });
    let tp = wait_until("previews by back-fill", Duration::from_secs(30), || archive.store.has_blob(&big, BlobKind::Thumb) && archive.store.has_blob(&small, BlobKind::Thumb));
    // Give the big one every chance to (wrongly) come through.
    std::thread::sleep(Duration::from_secs(3));
    assert!(!archive.store.has_blob(&big, BlobKind::Original), "an original over the limit crossed the tunnel without a user request");
    let path = phone.node.as_ref().unwrap().status().peers[0].path;
    assert_eq!(path, Path::Tunnel);
    let lo = phone.node.as_ref().unwrap().status().local_only;
    assert!(lo.contains(&big) && lo.contains(&huge), "the phone shows both large originals as only here: {lo:?}");
    assert!(phone.node.as_ref().unwrap().may_evict(&small, &format!("fk-{small}")) && !phone.node.as_ref().unwrap().may_evict(&big, &format!("fk-{big}")));
    let before = phone.node.as_ref().unwrap().counters().tunnel_original_bytes_out;
    // The user opens the 3 MB one on the archive: within the hard cap it may
    // cross. The 10 MiB+ one may not, even though the user opened it.
    let t1 = Instant::now();
    archive.node.as_ref().unwrap().want_original(&big);
    wait_until("user-requested original over the tunnel", Duration::from_secs(60), || archive.store.has_blob(&big, BlobKind::Original));
    archive.node.as_ref().unwrap().want_original(&huge);
    std::thread::sleep(Duration::from_secs(3));
    assert!(!archive.store.has_blob(&huge, BlobKind::Original), "a 10 MiB+ original crossed the tunnel for a user request");
    std::thread::sleep(Duration::from_millis(400)); // counters refresh every 200 ms
    let after = phone.node.as_ref().unwrap().counters().tunnel_original_bytes_out;
    wait_until("only the hard-cap original is still local-only", Duration::from_secs(10), || {
        let lo = phone.node.as_ref().unwrap().status().local_only;
        !lo.contains(&big) && lo.contains(&huge)
    });
    eprintln!(
        "[7] forced tunnel, limit {} MB: 1 MB local-only original pushed in {:.2} s, previews back-filled {:.2} s later ({:.1} MB of originals through the tunnel), 3 MB one held back; after the user opened it, it crossed in {:.2} s ({:.1} MB more); the 10 MiB+ one stayed direct-only",
        limit / (1024 * 1024),
        t.as_secs_f64(),
        tp.as_secs_f64(),
        before as f64 / 1e6,
        t1.elapsed().as_secs_f64(),
        (after - before) as f64 / 1e6
    );
    assert!(before <= 1024 * 1024 + 64 * 1024, "only the small original went through before ({before} B)");
}

/// Time for a change on one device to reach the other while both are up, with the archive holding a
/// back-fill backlog (records whose previews and originals nobody here has), as in a real library:
/// 8. a new small item (original + preview + record), an edit of a known record, an edit going the
///    other way; over the tunnel and over the direct path.
fn latency(base: &FsPath, ws: &str) {
    let backlog: usize = std::env::var("LIVE_BACKLOG").ok().and_then(|s| s.parse().ok()).unwrap_or(3000);
    let trials: usize = std::env::var("LIVE_TRIALS").ok().and_then(|s| s.parse().ok()).unwrap_or(4);
    for (tag, direct) in [("tunnel", false), ("direct", true)] {
        let dk = dk_for(&format!("lat-{tag}"));
        let lib = format!("lib-lat-{tag}");
        let (sa, da, aa) = create(base, &format!("lat-archive-{tag}"), &lib);
        sa.commit(&(0..backlog).map(|i| Op::Put { id: format!("rec{i:05}"), kind: "i".into(), v: format!("sealed-{i}-{}", "y".repeat(400)), k: None }).collect::<Vec<_>>()).unwrap();
        sa.flush_now().unwrap();
        let (sp, dp, ap) = create(base, &format!("lat-phone-{tag}"), &lib);
        let archive = start("archive", sa, da, aa, ws, &dk, Opt { role: Role::Archive, direct, ..Opt::default() });
        let phone = start("phone", sp, dp, ap, ws, &dk, Opt { role: Role::Cache, direct, ..Opt::default() });
        peers_up(&[&archive, &phone]);
        wait_until("first sync", Duration::from_secs(120), || converged(&[&archive, &phone]) && all_in_sync(&[&archive, &phone]));
        // Let the archive's back-fill of what the phone lacks settle into its steady cycle.
        std::thread::sleep(Duration::from_secs(5));
        if direct {
            wait_until("direct path", Duration::from_secs(30), || phone.node.as_ref().unwrap().status().peers.iter().any(|p| p.path == Path::Direct));
        }
        let st = archive.node.as_ref().unwrap().status();
        eprintln!("[8:{tag}] backlog {backlog}: archive wanted {} parked {}, path {:?}", st.wanted, st.parked, st.peers.iter().map(|p| p.path).collect::<Vec<_>>());
        let poll = |f: &mut dyn FnMut() -> bool| -> Option<f64> {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(120) {
                if f() {
                    return Some(t.elapsed().as_secs_f64());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            None
        };
        let (mut rec, mut prev, mut orig, mut edit, mut back) = (vec![], vec![], vec![], vec![], vec![]);
        for k in 0..trials {
            // A new item as the apps add it: the original and preview first, then the record.
            let id = new_id();
            phone.store.put_original(&id, &mut &blob_bytes(k, 100 * 1024)[..]).unwrap();
            phone.store.put_preview(&id, &blob_bytes(1, 1500)).unwrap();
            phone.store.commit(&[Op::Put { id: id.clone(), kind: "i".into(), v: format!("sealed-new-{k}"), k: None }]).unwrap();
            let t0 = Instant::now();
            // One loop, so the three times are from the same start.
            let (mut r, mut p, mut o) = (None, None, None);
            while t0.elapsed() < Duration::from_secs(120) && (r.is_none() || p.is_none() || o.is_none()) {
                let now = t0.elapsed().as_secs_f64();
                if r.is_none() && archive.store.with(|x| x.record(&id).is_some()) {
                    r = Some(now);
                }
                if p.is_none() && archive.store.has_blob(&id, BlobKind::Thumb) {
                    p = Some(now);
                }
                if o.is_none() && archive.store.has_blob(&id, BlobKind::Original) {
                    o = Some(now);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            rec.push(r);
            prev.push(p);
            orig.push(o);
            // An edit of a record both know, then one the other way.
            let target = format!("rec{:05}", k);
            phone.store.commit(&[Op::Put { id: target.clone(), kind: "i".into(), v: format!("edited-by-phone-{k}"), k: None }]).unwrap();
            edit.push(poll(&mut || converged(&[&archive, &phone])));
            archive.store.commit(&[Op::Put { id: target, kind: "i".into(), v: format!("edited-by-archive-{k}"), k: None }]).unwrap();
            back.push(poll(&mut || converged(&[&archive, &phone])));
        }
        let fmt = |v: &Vec<Option<f64>>| v.iter().map(|x| x.map_or("never(120+)".to_string(), |x| format!("{x:.2}"))).collect::<Vec<_>>().join(" ");
        eprintln!(
            "[8:{tag}] seconds until the archive has it, per trial:\n    new item record:   {}\n    new item preview:  {}\n    new item original: {}\n    edit phone→archive converged: {}\n    edit archive→phone converged: {}",
            fmt(&rec),
            fmt(&prev),
            fmt(&orig),
            fmt(&edit),
            fmt(&back)
        );
        assert!(!archive.diverged() && !phone.diverged());
        // The bound for "both are on": a new item reaches the other device within a few seconds (the
        // debounce is 1 s; the rest is the machine's own scheduling) and an edit within one. Slack for a loaded host.
        let max = std::env::var("LIVE_LAT_MAX_S").ok().and_then(|s| s.parse::<f64>().ok()).unwrap_or(5.0);
        for (what, v, bound) in [("new item record", &rec, 2.0), ("new item preview", &prev, max), ("new item original", &orig, max), ("edit phone to archive", &edit, 2.0), ("edit archive to phone", &back, 2.0)] {
            for (k, x) in v.iter().enumerate() {
                assert!(x.is_some_and(|x| x <= bound), "[{tag}] {what}, trial {k}: {x:?} s, bound {bound} s");
            }
        }
    }
}

/// A partial download as sealed bytes at positions, for `gleanash_fileseal::Opener`.
struct PartSrc(Arc<gleanash_store::PartReader>);
impl gleanash_fileseal::ReadAt for PartSrc {
    fn size(&self) -> std::io::Result<u64> {
        Ok(self.0.size())
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        self.0.read_exact_at(buf, off)
    }
}

/// 9. A 6 MB original travels to an archive whose segment check is slow (15 ms per chunk, so
/// it takes seconds); while it arrives, ranges are read from the part through the store's reader.
fn read_while_arriving(base: &FsPath, ws: &str) {
    use gleanash_store::{part_error, PartError};
    let dk = dk_for("play");
    let (sa, da, aa) = create(base, "play-a", "lib-play");
    let id = "play0000";
    let plain = blob_bytes(9, 6 * 1024 * 1024 + 123);
    let (key, aad) = (seal_key(id), format!("gleanash:original:{id}"));
    let sealed = gleanash_fileseal::seal_bytes(&key, &aad, &plain);
    sa.put_original(id, &mut &sealed[..]).unwrap();
    sa.commit(&[Op::Put { id: id.into(), kind: "i".into(), v: "sealed-play".into(), k: None }]).unwrap();
    let a = start("a", sa, da, aa, ws, &dk, Opt::default());
    let (sb, db, ab) = create(base, "play-b", "lib-play");
    let b = start("b", sb.clone(), db, ab, ws, &dk, Opt::default());
    let seg = 1u64 << gleanash_fileseal::SEG_LOG;
    let t0 = Instant::now();
    let (mut reads, mut not_yet, mut first, mut last_ready, mut gen) = (0usize, 0usize, None::<u64>, 0u64, None::<u64>);
    while !sb.has_blob(id, BlobKind::Original) {
        assert!(t0.elapsed() < Duration::from_secs(120), "no download");
        let Some(p) = sb.part_pub(id) else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        let Ok(r) = sb.part_reader(id) else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        assert_eq!(r.size(), sealed.len() as u64, "the total is the sealed length");
        let r = Arc::new(r);
        let g = *gen.get_or_insert(r.generation());
        assert_eq!(r.generation(), g, "one download, one generation");
        let Ok(ready) = r.readable() else { break };
        assert!(ready >= last_ready, "the readable front only grows");
        last_ready = ready;
        let o = match gleanash_fileseal::Opener::new(PartSrc(r.clone()), &key, &aad) {
            Ok(o) => o,
            Err(e) => {
                match e {
                    gleanash_fileseal::Error::Io(ref io) => assert!(matches!(part_error(io), Some(PartError::NotYet { .. }) | Some(PartError::Changed { .. })), "{e:?}"),
                    e => panic!("{e:?}"),
                }
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
        };
        assert_eq!(o.len(), plain.len() as u64);
        first.get_or_insert(ready);
        // The readable plaintext: whole segments inside the verified front.
        let n = (ready - gleanash_fileseal::HEADER_LEN as u64) / (seg + gleanash_fileseal::TAG_LEN as u64);
        let up = n * seg;
        if up > 0 {
            // Two ranges inside: the last bytes of the front, and the middle of it.
            for (s, l) in [(up.saturating_sub(100), 100), (up / 2, 777.min(up - up / 2))] {
                match o.read_range(s, l) {
                    Ok(got) => {
                        assert_eq!(got, plain[s as usize..(s + l) as usize], "range {s}+{l} of the part");
                        reads += 1;
                    }
                    Err(gleanash_fileseal::Error::Io(ref io)) if matches!(part_error(io), Some(PartError::Changed { .. })) => break,
                    Err(e) => panic!("{e:?}"),
                }
            }
        }
        // The first range past the front is not here yet (unless the download moved on meanwhile).
        match o.read_range(up, 10) {
            Err(gleanash_fileseal::Error::Io(ref io)) if matches!(part_error(io), Some(PartError::NotYet { .. })) => not_yet += 1,
            Err(gleanash_fileseal::Error::Io(ref io)) if matches!(part_error(io), Some(PartError::Changed { .. })) => break,
            Ok(got) => assert_eq!(got, plain[up as usize..up as usize + 10], "the front moved on"),
            Err(e) => panic!("{e:?}"),
        }
        let _ = p;
        std::thread::sleep(Duration::from_millis(5));
    }
    let took = t0.elapsed();
    assert!(reads >= 10, "ranges were read while the original arrived ({reads} reads, {took:?})");
    assert!(not_yet >= 1, "a range past the front was refused at least once");
    assert!(first.is_some_and(|f| f < sealed.len() as u64 / 2), "the first reads came early ({first:?} of {})", sealed.len());
    // Done: placed, byte-identical, readable from the file; the part is gone.
    wait_until("original placed", Duration::from_secs(60), || sb.has_blob(id, BlobKind::Original));
    assert_eq!(sb.read_blob(id, BlobKind::Original, 0, sealed.len() + 1).unwrap(), sealed);
    assert!(sb.part_reader(id).is_err(), "no part any more");
    assert!(!b.diverged() && !a.diverged());
    eprintln!("[9] read {reads} ranges while the 6 MB original arrived over {:.1} s ({not_yet} refused past the front, first read with {:?} bytes verified)", took.as_secs_f64(), first);
    drop(b);
    drop(a);
}

/// 10. The tail of a 6 MB original is read, while it still arrives slowly, from a range asked for ahead.
fn read_tail_while_arriving(base: &FsPath, ws: &str) {
    use gleanash_store::{range_window, RangeClaim, RANGE_MAX};
    let dk = dk_for("tail");
    let (sa, da, aa) = create(base, "tail-a", "lib-tail");
    let (sb, db, ab) = create(base, "tail-b", "lib-tail");
    // A small window: the slow segment checks of `b` stall its engine, and a download queued whole
    // behind them (the default window is 8 MiB) would hold the range back as well.
    let small = || Opt { window: Some(128 << 10), ..Opt::default() };
    let a = start("a", sa.clone(), da, aa, ws, &dk, small());
    let b = start("b", sb.clone(), db, ab, ws, &dk, small());
    // Both up on a direct path first: a range preview is a direct-path message.
    wait_until("direct path", Duration::from_secs(60), || {
        let st = b.node.as_ref().unwrap().status();
        st.peers.len() == 1 && st.peers[0].role.is_some() && st.peers[0].path == Path::Direct
    });
    let id = "play0001";
    let plain = blob_bytes(11, 6 * 1024 * 1024 + 123);
    let (key, aad) = (seal_key(id), format!("gleanash:original:{id}"));
    let sealed = gleanash_fileseal::seal_bytes(&key, &aad, &plain);
    sa.put_original(id, &mut &sealed[..]).unwrap();
    sa.commit(&[Op::Put { id: id.into(), kind: "i".into(), v: "sealed-tail".into(), k: None }]).unwrap();
    let seg = 1u64 << gleanash_fileseal::SEG_LOG;
    let total = sealed.len() as u64;
    let geo = gleanash_fileseal::Geometry::of_sealed(gleanash_fileseal::SEG_LOG, total).unwrap();
    let tail = plain.len() as u64 - 1000;
    let t0 = Instant::now();
    // The download starts (back-fill) and publishes; the player asks for the tail.
    let share = loop {
        assert!(t0.elapsed() < Duration::from_secs(60), "no download");
        if let Some(p) = sb.part_pub(id) {
            if p.state().total > 0 {
                break p;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let r = Arc::new(sb.part_reader(id).unwrap().with_tag(Some("player".into())));
    let (off, len) = range_window(total, geo.seg_log, geo.segment_offset(tail / seg)).unwrap();
    assert!(len <= RANGE_MAX);
    assert_eq!(share.range_claim(Some("player"), off, len), RangeClaim::Ask { off, len });
    b.node.as_ref().unwrap().want_range(id, off, len);
    let got = loop {
        assert!(share.range_stats().failed.is_none(), "the range failed: {:?}", share.range_stats());
        assert!(!sb.has_blob(id, BlobKind::Original), "the download ended before the tail was read ahead: {:?} {:?} {:?} {:?}", share.range_stats(), share.range_state(Some("player"), off), share.state(), t0.elapsed());
        assert!(t0.elapsed() < Duration::from_secs(60), "the range did not arrive: {:?}", share.range_stats());
        // A fresh opener: a segment that was not there yet is not cached.
        if let Ok(o) = gleanash_fileseal::Opener::new(PartSrc(r.clone()), &key, &aad) {
            match o.read_range(tail, 1000) {
                Ok(g) => break g,
                Err(gleanash_fileseal::Error::Io(ref io)) if matches!(gleanash_store::part_error(io), Some(gleanash_store::PartError::NotYet { .. })) => {}
                Err(e) => panic!("{e:?}"),
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let tail_at = t0.elapsed();
    assert_eq!(got, plain[tail as usize..], "the end of the file, from the range, equal to the plaintext");
    assert!(!sb.has_blob(id, BlobKind::Original), "read before the whole file is here");
    assert!(share.state().readable < total / 2, "the verified front is far from the end ({} of {total})", share.state().readable);
    // The bytes that came ahead are counted: one request's worth, no more.
    let node = b.node.as_ref().unwrap();
    wait_until("range bytes counted", Duration::from_secs(10), || node.counters().range_bytes_in >= len);
    let c = node.counters();
    assert!(c.range_bytes_in <= RANGE_MAX && c.range_bytes_in == len, "{} range bytes for a window of {len}", c.range_bytes_in);
    assert_eq!(share.range_stats().held, len);
    // Not asked for again: the same window is `Known`.
    assert_eq!(share.range_claim(Some("player"), off, len), RangeClaim::Known);
    // The download goes on and ends as before; the ranges are gone with it.
    wait_until("original placed", Duration::from_secs(60), || sb.has_blob(id, BlobKind::Original));
    assert_eq!(sb.read_blob(id, BlobKind::Original, 0, sealed.len() + 1).unwrap(), sealed);
    // (The file is put in place first and the publication retired after it, on the driver's thread: a moment later.)
    wait_until("ranges released when the download ended", Duration::from_secs(30), || share.range_stats().slots == 0);
    assert!(!b.diverged() && !a.diverged());
    eprintln!("[10] the last 1000 bytes of a 6 MB original read {:.2} s after the start, {} bytes came ahead (window {len}), whole file placed at {:.1} s", tail_at.as_secs_f64(), c.range_bytes_in, t0.elapsed().as_secs_f64());
    drop(b);
    drop(a);
}

#[test]
fn live() {
    if std::env::var(CHILD).is_ok() {
        return child_main();
    }
    let port: u16 = std::env::var("LIVE_PORT").ok().and_then(|s| s.parse().ok()).unwrap_or(8861);
    let only: Option<u32> = std::env::var("LIVE_ONLY").ok().and_then(|s| s.parse().ok());
    let base = std::env::temp_dir().join(format!("gleanash-sync-live-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let relay = Relay::start(port, &base);
    let ws = relay.ws.clone();
    eprintln!("relay {ws}");
    let scenarios: [(u32, fn(&FsPath, &str)); 10] = [(1, two_devices), (2, three_devices), (3, first_sync), (4, backfill_kill), (5, long_absent), (6, copied_folder), (7, forced_tunnel), (8, latency), (9, read_while_arriving), (10, read_tail_while_arriving)];
    for (k, f) in scenarios {
        if only.map_or(true, |o| o == k) {
            let t = Instant::now();
            f(&base, &ws);
            eprintln!("    scenario {k} took {:.1} s", t.elapsed().as_secs_f64());
        }
    }
    drop(relay);
    let _ = std::fs::remove_dir_all(&base);
}
