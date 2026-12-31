//! Live sync without a window: real `Session`s, each with its own library
//! folder and app-data folder, running real sync engines over a local relay
//! (`relay/test/dev.mjs`, wrangler dev; needs `npm install` in relay/ and
//! node; skipped with a message when those are missing).
//!
//! One relay for all scenarios: pairing (code, wrong password, the relay
//! handed on), edits both ways reaching the other window model, previews
//! and originals on demand on a cache device, "원본은 ○○에 있음 ·
//! 오프라인", archive back-fill on a third device, a password change
//! propagating, a folder lock hiding items until the folder is opened, device
//! rotation after copying a library folder, two devices filling the same
//! address-only item at once (the loser's blobs are dropped and fetched
//! again), and an offline start with no relay.
//!
//! `GLEANASH_TEST_RELAY_PORT` (default 8877) picks the relay port.

use crate::backend::Reply;
use crate::session::{Locked, PeerStatus, Session};
use crate::sync::SyncOpts;
use gleanash_core::wire::Role;
use gleanash_shared::{BatchRequest, Library};
use gleanash_store::BlobKind;
use gleanash_sync::PeerSync;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Relay {
    child: Child,
    ws: String,
}

impl Relay {
    fn start(port: u16, tmp: &Path) -> Option<Relay> {
        Relay::start_with(port, tmp, None)
    }
    /// `origins`: the relay's `ALLOWED_ORIGINS` (default `*`).
    fn start_with(port: u16, tmp: &Path, origins: Option<&str>) -> Option<Relay> {
        Relay::start_vars(port, tmp, origins, &[])
    }
    /// `vars`: more of the relay's variables (`MAX_PEERS`, `DAILY_MESSAGES`, …).
    fn start_vars(port: u16, tmp: &Path, origins: Option<&str>, vars: &[(&str, &str)]) -> Option<Relay> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let dev = root.join("relay").join("test").join("dev.mjs");
        if !dev.exists() || !root.join("relay").join("node_modules").exists() {
            eprintln!("live sync tests skipped: relay/test/dev.mjs or relay/node_modules missing");
            return None;
        }
        let launcher = tmp.join(format!("relay-launch-{port}.mjs"));
        std::fs::write(
            &launcher,
            r#"import { pathToFileURL } from "node:url";
const { startRelay } = await import(pathToFileURL(process.argv[2]).href);
const r = await startRelay({ port: +process.argv[3], vars: { RATE_PER_SEC: "100000", RATE_BURST: "200000", ...JSON.parse(process.env.RELAY_EXTRA_VARS || "{}"), ...(process.argv[4] ? { ALLOWED_ORIGINS: process.argv[4] } : {}) } });
console.log("ready " + r.ws);
process.stdin.on("end", async () => { await r.stop(); process.exit(0); });
process.stdin.resume();
"#,
        )
        .ok()?;
        let mut child = match Command::new("node").arg(&launcher).arg(&dev).arg(port.to_string()).args(origins).env("RELAY_EXTRA_VARS", serde_json::to_string(&vars.iter().cloned().collect::<std::collections::BTreeMap<_, _>>()).unwrap()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("live sync tests skipped: node: {e}");
                return None;
            }
        };
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ws = loop {
            match lines.next() {
                Some(Ok(l)) if l.starts_with("ready ") => break l[6..].to_string(),
                Some(Ok(_)) => continue,
                _ => panic!("the relay did not start"),
            }
        };
        Some(Relay { child, ws })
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

/// The window's model, kept the way `App::process` keeps it.
#[derive(Default)]
struct Win {
    lib: Mutex<Library>,
    peers: Mutex<PeerStatus>,
    arrived: Mutex<Vec<String>>,
    notices: Mutex<Vec<String>>,
}

impl Win {
    fn item(&self, id: &str) -> Option<gleanash_shared::Item> {
        self.lib.lock().unwrap().item(id).cloned()
    }
}

struct Dev {
    s: Arc<Session>,
    dir: PathBuf,
    app: PathBuf,
    win: Arc<Win>,
    ws: String,
}

fn attach(s: &Arc<Session>) -> Arc<Win> {
    let w = Arc::new(Win::default());
    let w2 = w.clone();
    s.attach(Box::new(move |r| match r {
        Reply::Update(u) => {
            let u = *u;
            let mut lib = w2.lib.lock().unwrap();
            if u.full {
                lib.items = u.items;
                lib.reindex();
            } else {
                for id in &u.removed {
                    lib.remove_item(id);
                }
                for it in u.items {
                    lib.put_item(it);
                }
            }
            lib.folders = u.folders;
            lib.name = u.name;
        }
        Reply::Peers(p) => *w2.peers.lock().unwrap() = p,
        Reply::BlobArrived(id) => w2.arrived.lock().unwrap().push(id),
        Reply::Notice(t) => w2.notices.lock().unwrap().push(t),
        _ => {}
    }));
    s.set_visible(true);
    w
}

fn opts(app: &Path, dir: &Path, ws: &str) -> SyncOpts {
    let mut o = SyncOpts::for_library(app, dir, ws, None, true, 20);
    o.stun = None;
    let ms = Duration::from_millis;
    o.timeouts = Some(gleanash_net::Timeouts { leave_grace: ms(1000), direct_retry: ms(1000), direct_retry_max: ms(4000), ice: ms(5000), ..Default::default() });
    o
}

impl Dev {
    fn new(s: Arc<Session>, dir: PathBuf, app: PathBuf, ws: &str) -> Dev {
        let win = attach(&s);
        Dev { s, dir, app, win, ws: ws.into() }
    }
    fn start(&self) {
        let mut o = opts(&self.app, &self.dir, &self.ws);
        // As the app starts it: the library record's relay wins.
        o.relay = crate::sync::SyncOpts::for_library(&self.app, &self.dir, &self.ws, self.s.library_relay(), true, 20).relay;
        self.s.start_sync(o).unwrap();
    }
    fn stop(&self) {
        self.s.stop_sync();
    }
    fn status(&self) -> PeerStatus {
        self.s.compute_status()
    }
}

impl Drop for Dev {
    fn drop(&mut self) {
        self.s.detach();
    }
}

fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "timed out after {secs} s: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("  {what}: {:.2} s (at {:.1} s)", t.elapsed().as_secs_f64(), since_start());
}

fn since_start() -> f64 {
    static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn png(r: u8, w: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, 40, |x, y| image::Rgb([r, (x * 3) as u8, (y * 5) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn in_sync(devs: &[&Dev]) -> bool {
    let v0 = devs[0].s.store().with(|r| (r.vector().clone(), r.digest()));
    devs.iter().all(|d| d.s.store().with(|r| (r.vector().clone(), r.digest())) == v0)
        && devs.iter().all(|d| {
            let st = d.status();
            st.peers.len() == devs.len() - 1 && st.peers.iter().all(|p| p.sync == PeerSync::InSync)
        })
}

/// Pair `b_dir` with `a` through the app's pairing (offer UI on A, join on B).
fn pair(a: &Dev, b_dir: &Path, b_app: &Path, pw: &str) -> Arc<Session> {
    let relay = a.s.sync_opts().unwrap().relay;
    let ui = crate::pairing::OfferUi::start_member(&relay, &[], a.s.pair_bundle(&relay).unwrap(), Some(crate::member::member_fn(&a.s, Default::default())), || {});
    let mut code = String::new();
    wait("pairing code shown", 30, || match ui.state() {
        crate::pairing::OfferState::Showing { code: c, .. } => {
            code = c;
            true
        }
        crate::pairing::OfferState::Failed(e) => panic!("offer failed: {e}"),
        _ => false,
    });
    assert_eq!(code.len(), 14);
    // B finds A on the library's relay; the same address comes with the bundle.
    let offer = crate::pairing::join(&relay, &code).unwrap();
    assert_eq!(offer.relay, relay, "the library's relay is handed on");
    assert_eq!(offer.lib, a.s.lib_id());
    assert!(crate::crypto::open_bundle("wrong password", &offer.keys).is_none());
    wait("offer reports the new device", 10, || matches!(ui.state(), crate::pairing::OfferState::Paired(_)));
    let b = Session::create_joined(b_dir, b_app, &offer, pw).unwrap();
    let mut l = crate::sync::LibSync::load(b_app, b_dir);
    l.relay = Some(offer.relay.clone());
    l.save(b_app, b_dir).unwrap();
    b
}

#[test]
fn live_sync() {
    let base = std::env::temp_dir().join("gleanash-p3c-tests").join(gleanash_store::new_id());
    std::fs::create_dir_all(&base).unwrap();
    let port: u16 = std::env::var("GLEANASH_TEST_RELAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8877);
    since_start();
    let Some(relay) = Relay::start(port, &base) else { return };
    let ws = relay.ws.clone();
    eprintln!("relay up at {:.1} s", since_start());
    let t0 = Instant::now();
    scenarios(&base, &ws);
    eprintln!("live sync scenarios: {:.1} s", t0.elapsed().as_secs_f64());
    drop(relay);
    let _ = std::fs::remove_dir_all(&base);
}

fn scenarios(base: &Path, ws: &str) {
    let pw = "password1";
    let d = |n: &str| (base.join(n).join("lib"), base.join(n).join("appdata"));

    // ---- offline start: no relay, everything works locally and says so.
    let (od, oa) = d("offline");
    let o = Dev::new(Session::create(&od, &oa, "Offline", pw).unwrap(), od.clone(), oa.clone(), "");
    o.s.start_sync(opts(&oa, &od, "")).unwrap();
    let it = o.s.add_file(&png(1, 30), "solo.png", None, "").unwrap();
    wait("offline window shows the item", 5, || o.win.item(&it.id).is_some());
    assert!(!o.status().running && !o.win.peers.lock().unwrap().running);
    assert!(o.s.ensure_original(&it.id, &|_| {}).is_ok(), "held locally");
    drop(o);
    eprintln!("[0] offline start without a relay: ok");

    // ---- A creates, B pairs (cache), edits both ways.
    let (ad, aa) = d("a");
    let a = Dev::new(Session::create(&ad, &aa, "Shared", pw).unwrap(), ad.clone(), aa.clone(), ws);
    a.s.set_device("Alpha", None).unwrap();
    let x1 = a.s.add_file(&png(10, 60), "one.png", None, "").unwrap();
    let x2 = a.s.add_file(&png(20, 70), "two.png", None, "").unwrap();
    a.start();
    let (bd, ba) = d("b");
    let bs = pair(&a, &bd, &ba, pw);
    let b = Dev::new(bs, bd.clone(), ba.clone(), "ws://127.0.0.1:1"); // its own setting is unused: the library relay wins
    b.s.set_device("Beta", Some(Role::Cache)).unwrap();
    b.start();
    assert_eq!(b.s.sync_opts().unwrap().relay, ws);
    wait("B's window shows A's items and name", 30, || b.win.item(&x1.id).is_some() && b.win.item(&x2.id).is_some() && b.win.lib.lock().unwrap().name == "Shared");
    wait("A and B in sync", 30, || in_sync(&[&a, &b]));
    // B in the background: off the relay, its folder marked as closed; A's edit reaches it when it is back.
    b.s.pause_sync();
    b.s.store().rest().unwrap();
    assert!(b.s.store().is_resting() && !b.status().running);
    assert_eq!(b.s.sync_opts().unwrap().relay, ws, "how it ran is kept");
    wait("A sees B leave", 30, || a.status().peers.is_empty());
    let x3 = a.s.add_file(&png(25, 65), "meanwhile.png", None, "").unwrap();
    b.s.resume_sync().unwrap();
    wait("B is back and has what A added meanwhile", 30, || b.win.item(&x3.id).is_some() && in_sync(&[&a, &b]));
    assert!(!b.s.store().is_resting(), "what came in took the mark back");
    b.s.resume_sync().unwrap(); // not paused: goes on as it is
    assert!(in_sync(&[&a, &b]));
    b.s.pause_sync();
    b.s.stop_sync();
    b.s.resume_sync().unwrap();
    assert!(!b.status().running, "stopped after the pause: stays stopped");
    b.start();
    wait("A and B in sync after the pause", 30, || in_sync(&[&a, &b]));

    // Peer names come from device records in A's merged view, which the
    // session re-merges after the store applied B's delta (its watch thread,
    // a moment later): equal stores do not mean the view has caught up yet.
    // Under full parallel load that moment was missed (the flaky failure).
    wait("A names B from its device record", 10, || a.status().peers.first().is_some_and(|p| p.name == "Beta"));
    let st = a.status();
    assert_eq!(st.peers[0].name, "Beta", "peer names come from device records");
    assert_eq!(st.peers[0].role, Some(Role::Cache));
    assert!(st.sole_archive && st.local_only.is_empty(), "A is the only archive: no per-item badges");
    let bst = b.status();
    assert_eq!(bst.role, Role::Cache);
    a.s.patch(&x1.id, &gleanash_shared::ItemPatch { name: Some("Renamed on A".into()), ..Default::default() }).unwrap();
    wait("A's edit in B's window", 10, || b.win.item(&x1.id).is_some_and(|i| i.name == "Renamed on A"));
    b.s.patch(&x2.id, &gleanash_shared::ItemPatch { star: Some(5), tags: Some(vec!["fromb".into()]), ..Default::default() }).unwrap();
    wait("B's edit in A's window", 10, || a.win.item(&x2.id).is_some_and(|i| i.star == 5 && i.tags == vec!["fromb".to_string()]));
    eprintln!("[1] pairing and edits both ways: ok");

    // ---- previews on B as it shows them, originals on demand.
    assert!(b.s.want_preview(&x1.id) && b.s.want_preview(&x2.id));
    wait("previews on B", 30, || [&x1, &x2].iter().all(|x| b.s.store().has_blob(&x.id, BlobKind::Thumb)));
    assert!(b.s.read_file(&x1.id, "thumb").is_ok());
    assert!(!b.s.store().has_blob(&x1.id, BlobKind::Original), "a cache does not back-fill originals");
    let steps = Mutex::new(vec![]);
    b.s.ensure_original(&x1.id, &|m| steps.lock().unwrap().push(m)).unwrap();
    assert_eq!(b.s.read_file(&x1.id, "original").unwrap(), png(10, 60));
    assert!(!steps.lock().unwrap().is_empty(), "progress was reported");
    // B's own picture is only on B until the archive (A) has it.
    let y = b.s.add_file(&png(30, 50), "fromb.png", None, "").unwrap();
    wait("B's picture reaches A's window and disk", 30, || a.win.item(&y.id).is_some() && a.s.store().has_blob(&y.id, BlobKind::Original));
    wait("B's local-only set empties once the archive has everything", 30, || b.status().local_only.is_empty());
    eprintln!("[2] previews and originals on demand, cache upload acknowledged: ok");

    // ---- third device C (archive): back-fill of every original.
    let (cd, ca) = d("c");
    let c = Dev::new(pair(&a, &cd, &ca, pw), cd.clone(), ca.clone(), ws);
    c.s.set_device("Gamma", None).unwrap();
    c.start();
    let ids: Vec<String> = vec![x1.id.clone(), x2.id.clone(), y.id.clone()];
    wait("C (archive) back-fills every original and preview", 60, || ids.iter().all(|id| c.s.store().has_blob(id, BlobKind::Original) && c.s.store().has_blob(id, BlobKind::Thumb)));
    wait("three in sync", 30, || in_sync(&[&a, &b, &c]));
    assert!(!a.status().sole_archive, "with C there is another archive: badges are meaningful on A");
    eprintln!("[3] three devices, archive back-fill: ok");

    // ---- originals: where they are when no holder is connected.
    let z = a.s.add_file(&png(40, 90), "late.png", None, "").unwrap();
    wait("z on B", 20, || b.win.item(&z.id).is_some());
    a.stop();
    c.stop();
    wait("B sees nobody", 20, || b.status().peers.is_empty());
    let e = b.s.ensure_original(&z.id, &|_| {}).unwrap_err();
    assert!(e.contains("Alpha") && e.contains("Gamma"), "{e}");
    a.start();
    c.start();
    wait("all back", 40, || in_sync(&[&a, &b, &c]));
    eprintln!("[4] offline holder named: {e}");

    // ---- password change on A reaches B and C (stored bundle replaced).
    a.s.change_password(pw, "newpass99").unwrap();
    wait("new password bundle on B and C", 20, || [&b, &c].iter().all(|d| d.s.store().keys().ok().is_some_and(|k| crate::crypto::open_bundle("newpass99", &k).is_some())));
    eprintln!("[5] password change propagated: ok");

    // ---- folder lock on A hides the item on B until B opens the folder.
    let f = a.s.create_folder("Private", None).unwrap();
    a.s.batch(&BatchRequest { ids: vec![x2.id.clone()], action: "add_folder".into(), folder: Some(f.id.clone()), ..Default::default() }).unwrap();
    a.s.lock_folder(&f.id, "folderpw").unwrap();
    wait("locked item hidden on B", 20, || b.win.item(&x2.id).is_none() && b.s.info().hidden >= 1);
    b.s.unlock_folder(&f.id, "folderpw").unwrap();
    wait("opened on B", 10, || b.win.item(&x2.id).is_some_and(|i| i.star == 5));
    eprintln!("[6] folder lock hides until opened: ok");

    // ---- copied library folder: opens under a new device id, all converge.
    c.stop();
    let c_dev = c.s.store().device();
    c.s.store().flush_now().unwrap();
    let dd = base.join("c-copy").join("lib");
    copy_dir(&cd, &dd);
    let l = Locked::open(&dd, &ca).unwrap();
    let k = l.key_for("newpass99").unwrap();
    let dcopy = Dev::new(l.unlock(k).unwrap(), dd.clone(), ca.clone(), ws);
    assert_ne!(dcopy.s.store().device(), c_dev, "a copy rotates its device id");
    dcopy.start();
    c.start();
    let w = dcopy.s.add_file(&png(50, 40), "fromcopy.png", None, "").unwrap();
    wait("the copy's picture on A", 30, || a.win.item(&w.id).is_some());
    wait("four in sync", 60, || in_sync(&[&a, &b, &c, &dcopy]));
    assert!(a.s.info().devices.iter().any(|d| d.id == dcopy.s.store().device()), "the copy is in the device list");
    dcopy.stop();
    drop(dcopy);
    eprintln!("[7] copied folder rotated and converged: ok");

    // ---- two devices fill the same address-only item at once.
    let u = b.s.add_address("https://example.invalid/cat.png", None).unwrap();
    wait("address-only item on A", 20, || a.win.item(&u.id).is_some_and(|i| i.ext == "url"));
    wait("in sync before", 30, || in_sync(&[&a, &b, &c]));
    a.stop();
    b.stop();
    c.stop();
    let pic = png(77, 64);
    for s in [&a.s, &b.s] {
        let p = pic.clone();
        *s.fetcher.lock().unwrap() = Arc::new(move |_u: &str, _| Ok(crate::fetch::Page::Media(p.clone(), "cat.png".into())));
        assert_eq!(s.fill_address_items(), 1);
    }
    let (fa, fb) = (a.s.item_of(&u.id).unwrap().fk, b.s.item_of(&u.id).unwrap().fk);
    assert_ne!(fa, fb, "each device sealed its own copy");
    a.start();
    b.start();
    c.start();
    wait("one file key everywhere", 30, || {
        let k = a.s.item_of(&u.id).map(|i| i.fk);
        [&b, &c].iter().all(|d| d.s.item_of(&u.id).map(|i| i.fk) == k)
    });
    wait("the loser's blobs replaced by the winner's", 60, || {
        [&a, &b].iter().all(|d| d.s.verify_blob(&u.id, BlobKind::Original) == Some(true) && d.s.verify_blob(&u.id, BlobKind::Thumb) == Some(true))
    });
    assert_eq!(a.s.read_file(&u.id, "original").unwrap(), pic);
    assert_eq!(b.s.read_file(&u.id, "original").unwrap(), pic);
    wait("C has the right original", 60, || c.s.verify_blob(&u.id, BlobKind::Original) == Some(true));
    wait("in sync after", 30, || in_sync(&[&a, &b, &c]));
    eprintln!("[8] concurrent fill healed: ok");

    // ---- fetch_url: B (as a phone would) asks a desktop to fetch an address.
    let v = b.s.add_address("https://example.invalid/dog.png", None).unwrap();
    wait("address-only item on A and C", 20, || a.win.item(&v.id).is_some() && c.win.item(&v.id).is_some());
    // Another picture than the cat's: equal content would merge the two
    // entries into one and `v` would no longer show.
    // Either desktop may serve the request (A still had the cat's fetcher).
    for d in [&a, &c] {
        let p2 = png(78, 64);
        *d.s.fetcher.lock().unwrap() = Arc::new(move |_u: &str, _| Ok(crate::fetch::Page::Media(p2.clone(), "dog.png".into())));
    }
    b.s.ask_fetch("https://example.invalid/dog.png", &v.id).unwrap();
    wait("filled by a desktop for B", 30, || b.win.item(&v.id).is_some_and(|i| i.ext == "png" && i.width == 64));
    eprintln!("[8b] fetch_url served: ok");

    // ---- a dropped picture's file replaced by a larger one reaches a device
    // that already holds the old one.
    a.s.auto_fill.store(false, std::sync::atomic::Ordering::Relaxed);
    let small = png(90, 40);
    let mut big = vec![];
    image::load_from_memory(&small).unwrap().resize_exact(120, 120, image::imageops::FilterType::Triangle).write_to(&mut std::io::Cursor::new(&mut big), image::ImageFormat::Png).unwrap();
    let p = big.clone();
    *a.s.fetcher.lock().unwrap() = Arc::new(move |_u: &str, _| Ok(crate::fetch::Page::Media(p.clone(), "big.png".into())));
    let from = "https://example.invalid/small.png";
    let (d, _) = a.s.add_dropped(&small, "small.png", None, from, vec![from.into()], false).unwrap();
    wait("C holds what was dropped", 60, || c.s.read_file(&d.id, "original").ok().as_ref() == Some(&small));
    assert_eq!(a.s.run_upgrades(), 1);
    wait("C has the larger file", 60, || c.s.read_file(&d.id, "original").ok().as_ref() == Some(&big) && c.s.verify_blob(&d.id, BlobKind::Thumb) == Some(true));
    wait("in sync after the replacement", 30, || in_sync(&[&a, &b, &c]));
    assert_eq!(a.s.read_file(&d.id, "original").unwrap(), big, "the device that replaced it keeps the new file");
    eprintln!("[8c] a replaced original reaches the peers: ok");

    // ---- a damaged blob is dropped and fetched again.
    let p = gleanash_store::original_path(&cd, &x1.id);
    let mut bytes = std::fs::read(&p).unwrap();
    let n = bytes.len() / 2;
    bytes[n] ^= 0xff;
    std::fs::write(&p, &bytes).unwrap();
    assert!(c.s.read_file(&x1.id, "original").is_err());
    wait("damaged original replaced", 30, || c.s.verify_blob(&x1.id, BlobKind::Original) == Some(true));
    assert_eq!(c.s.read_file(&x1.id, "original").unwrap(), png(10, 60));
    eprintln!("[9] damaged original healed: ok");

    for x in [&a, &b, &c] {
        assert!(!x.status().diverged);
        x.stop();
    }
}

fn copy_dir(from: &Path, to: &Path) {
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

/// 연결 끊기 over a local relay (`GLEANASH_TEST_RELAY_PORT` + 1): A, B, C;
/// C is offline with an unsynced rename when A disconnects B. B (removed)
/// keeps writing and meets A lingering in the old room: it is told it was
/// removed, by A. C comes back, gets the rekey in the old room from A,
/// follows (fresh replica, its files kept) and its rename survives; nothing
/// B wrote after the cut reaches A or C.
#[test]
fn live_disconnect() {
    let base = std::env::temp_dir().join("gleanash-r2-tests").join(gleanash_store::new_id());
    std::fs::create_dir_all(&base).unwrap();
    let port: u16 = std::env::var("GLEANASH_TEST_RELAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8877) + 1;
    since_start();
    let Some(relay) = Relay::start(port, &base) else { return };
    let ws = relay.ws.clone();
    let pw = "password1";
    let d = |n: &str| (base.join(n).join("lib"), base.join(n).join("appdata"));
    let (ad, aa) = d("a");
    let a = Dev::new(Session::create(&ad, &aa, "Shared", pw).unwrap(), ad.clone(), aa.clone(), &ws);
    a.s.set_device("Alpha", None).unwrap();
    let x1 = a.s.add_file(&png(10, 60), "one.png", None, "").unwrap();
    let x2 = a.s.add_file(&png(20, 70), "two.png", None, "").unwrap();
    a.start();
    let (bd, ba) = d("b");
    let b = Dev::new(pair(&a, &bd, &ba, pw), bd.clone(), ba.clone(), &ws);
    b.s.set_device("Beta", None).unwrap();
    b.start();
    let (cd, ca) = d("c");
    let c = Dev::new(pair(&a, &cd, &ca, pw), cd.clone(), ca.clone(), &ws);
    c.s.set_device("Gamma", None).unwrap();
    c.start();
    wait("A, B, C in sync", 60, || in_sync(&[&a, &b, &c]));
    wait("three members", 20, || a.s.members().len() == 3);
    wait("C holds the previews", 30, || c.s.store().has_blob(&x1.id, BlobKind::Thumb));
    // C goes offline and renames x1 there.
    c.stop();
    c.s.patch(&x1.id, &gleanash_shared::ItemPatch { name: Some("renamed on C offline".into()), ..Default::default() }).unwrap();
    // A disconnects B (the confirmation dialog's targets: B and whom it introduced).
    let bid = b.s.member_file().me();
    let targets = a.s.removal_targets(&bid, true);
    assert_eq!(targets, [bid.clone()].into_iter().collect());
    a.s.disconnect(targets).unwrap();
    let e1 = a.s.epoch_id();
    assert_eq!(e1.n, 1);
    eprintln!("[d1] A issued a rekey removing B: ok");
    // B is told in the old room (A lingers there) and keeps writing.
    wait("B sees it was removed, by A", 60, || b.s.member_file().removed.is_some_and(|r| r.by == vec![a.s.member_file().me()]));
    b.s.patch(&x2.id, &gleanash_shared::ItemPatch { name: Some("B after removal".into()), ..Default::default() }).unwrap();
    eprintln!("[d2] the removed device sees the removed state: ok");
    // C comes back: rekey from A in the old room, follow, base, replay.
    c.start();
    wait("C followed into epoch 1", 90, || c.s.epoch_id() == e1 && c.s.member_file().follow.is_none());
    wait("C's offline rename reached A", 60, || a.win.item(&x1.id).is_some_and(|i| i.name == "renamed on C offline"));
    wait("A and C in sync", 60, || in_sync(&[&a, &c]));
    assert!(c.s.store().has_blob(&x1.id, BlobKind::Thumb), "C kept its files");
    std::thread::sleep(Duration::from_secs(2));
    let cut = a.s.member_file().rekeys[0].cut.clone();
    let bdev = b.s.store().device();
    for dv in [&a, &c] {
        assert!(dv.win.item(&x2.id).is_some_and(|i| i.name != "B after removal"), "nothing B wrote after the cut is here");
        assert!(dv.s.store().with(|r| r.records().all(|x| x.vers.iter().all(|v| v.dot.dev != bdev || cut.covers(&v.dot)))));
    }
    eprintln!("[d3] the late device followed from the old room, its edits survived: ok");
    // B cannot reach the new room: A sees only C there.
    assert!(a.status().peers.iter().all(|p| p.name != "Beta"));
    drop((a, b, c));
    drop(relay);
    let _ = std::fs::remove_dir_all(&base);
}

/// A moves the library from relay R1 to R2 (R2 lets
/// only the Go origin `https://go.example` in). B, still on R1 with R1 in its
/// local cache, follows the record to R2 and meets A there; the person is
/// told once on each; the devices' records say which relay they are on and
/// the move shows "n/m"; the pre-check tells the failures apart.
#[test]
fn live_relay_move() {
    use crate::relaymove::{precheck, RelayError};
    let base = std::env::temp_dir().join("gleanash-relay-move-tests").join(gleanash_store::new_id());
    std::fs::create_dir_all(&base).unwrap();
    let port: u16 = std::env::var("GLEANASH_TEST_RELAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8877) + 10;
    since_start();
    let Some(r1) = Relay::start_with(port, &base, None) else { return };
    let Some(r2) = Relay::start_with(port + 1, &base, Some("https://go.example")) else { return };
    let (w1, w2) = (r1.ws.clone(), r2.ws.clone());
    let pw = "password1";
    let d = |n: &str| (base.join(n).join("lib"), base.join(n).join("appdata"));

    // ---- the pre-check against real relays: three failures, one pass.
    let t = Duration::from_secs(10);
    assert_eq!(precheck(&w2, "https://go.example", t), Ok(()));
    assert_eq!(precheck(&w2, "https://nope.example", t), Err(RelayError::OriginRefused("https://nope.example".into())), "ALLOWED_ORIGINS refuses the Go origin");
    assert_eq!(precheck(&w1, "https://nope.example", t), Ok(()), "ALLOWED_ORIGINS=* lets every origin in");
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_ws = format!("ws://127.0.0.1:{}", dead.local_addr().unwrap().port());
    drop(dead);
    assert_eq!(precheck(&dead_ws, "https://go.example", t).unwrap_err().kind(), "unreachable");
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let other_ws = format!("ws://127.0.0.1:{}", other.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for mut s in other.incoming().flatten() {
            let mut buf = [0u8; 2048];
            let _ = std::io::Read::read(&mut s, &mut buf);
            let body = r#"{"ok":true,"service":"not-gleanash"}"#;
            let _ = write!(s, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        }
    });
    assert_eq!(precheck(&other_ws, "https://go.example", t).unwrap_err().kind(), "not_relay", "/health of another service");
    eprintln!("[m0] pre-check: pass, origin refused, unreachable, not a relay: ok");

    // ---- A and B on R1.
    let (ad, aa) = d("a");
    let a = Dev::new(Session::create(&ad, &aa, "Shared", pw).unwrap(), ad.clone(), aa.clone(), &w1);
    a.s.set_device("Alpha", None).unwrap();
    a.s.add_file(&png(10, 60), "one.png", None, "").unwrap();
    a.start();
    let (bd, ba) = d("b");
    let b = Dev::new(pair(&a, &bd, &ba, pw), bd.clone(), ba.clone(), &w1);
    b.s.set_device("Beta", None).unwrap();
    b.start();
    assert_eq!(crate::sync::LibSync::load(&ba, &bd).relay.as_deref(), Some(w1.as_str()), "B's cache says R1");
    wait("A and B in sync on R1", 60, || in_sync(&[&a, &b]));
    wait("A knows B is on R1 (its device record)", 20, || a.s.info().devices.iter().any(|x| !x.this && x.relay == w1));
    assert!(a.s.library_relay_old().is_empty() && a.s.relay_progress().is_none(), "no move yet");
    eprintln!("[m1] A and B on R1: ok");

    // ---- A saves R2 in the settings (the pre-check ran in `set_settings`).
    let mut cfg = crate::config::Config::default();
    let ms0 = gleanash_store::now_ms();
    crate::config::apply_sync_settings_in(&aa, &mut cfg, Some(&a.s), w2.clone(), "https://go.example".into(), 10, true).unwrap();
    assert_eq!(a.s.library_relay().as_deref(), Some(w2.as_str()));
    let old = a.s.library_relay_old();
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].url, w1);
    assert!(old[0].until >= ms0 + crate::relaymove::OLD_RELAY_MS);
    let p = a.s.relay_progress().expect("a move is under way");
    assert_eq!((p.moved, p.total, p.left.clone()), (1, 2, vec!["Beta".to_string()]), "n/m right after the change");
    assert_eq!(cfg.relay.as_deref(), Some(w2.as_str()));
    wait("B follows the record to R2", 60, || b.s.sync_opts().map(|o| o.relay).as_deref() == Some(w2.as_str()));
    wait("A and B in sync again, now on R2", 60, || in_sync(&[&a, &b]) && a.status().relay == w2 && b.status().relay == w2);
    assert_eq!(crate::sync::LibSync::load(&ba, &bd).relay.as_deref(), Some(w2.as_str()), "B's cache followed the record");
    assert_eq!(b.s.library_relay().as_deref(), Some(w2.as_str()));
    assert_eq!(b.s.library_relay_old()[0].url, w1, "relay_old reached B with the change");
    eprintln!("[m2] B followed A to R2 and met it there: ok");

    // ---- the devices' records and the progress.
    wait("both members on R2", 30, || [&a, &b].iter().all(|dv| dv.s.relay_move_state().is_some_and(|p| p.moved == p.total)));
    assert!(a.s.relay_progress().is_none(), "nothing left to wait for");
    assert!(a.s.linger_relays().is_empty(), "everyone is on R2: no reason to stay on R1");
    assert!(a.s.info().devices.iter().all(|x| x.relay == w2), "{:?}", a.s.info().devices.iter().map(|x| (x.doc.name.clone(), x.relay.clone())).collect::<Vec<_>>());

    // ---- told once, however often the record is merged again.
    let host = |w: &str| w.trim_start_matches("ws://").to_string();
    let said = |dv: &Dev| dv.win.notices.lock().unwrap().clone();
    wait("A told that all have moved", 20, || said(&a).iter().any(|n| n.contains("모든 기기가 새 릴레이로")));
    let fa = said(&a);
    assert_eq!(fa.iter().filter(|n| n.contains("릴레이를 바꿨습니다")).count(), 1, "{fa:?}");
    assert_eq!(fa.iter().filter(|n| n.contains("모든 기기가 새 릴레이로")).count(), 1, "{fa:?}");
    wait("B told that all have moved", 20, || said(&b).iter().any(|n| n.contains("모든 기기가 새 릴레이로")));
    let fb = said(&b);
    assert_eq!(fb.iter().filter(|n| n.contains(&host(&w2)) && n.contains("이 기기도 옮겼습니다")).count(), 1, "{fb:?}");
    assert_eq!(fb.iter().filter(|n| n.contains("모든 기기가 새 릴레이로")).count(), 1, "{fb:?}");
    let x = a.s.add_file(&png(11, 50), "two.png", None, "").unwrap();
    wait("A's new item on B", 30, || b.win.item(&x.id).is_some());
    b.s.patch(&x.id, &gleanash_shared::ItemPatch { star: Some(3), ..Default::default() }).unwrap();
    wait("B's edit on A", 30, || a.win.item(&x.id).is_some_and(|i| i.star == 3));
    b.stop();
    b.start();
    wait("B back on R2 after a restart", 60, || in_sync(&[&a, &b]) && b.status().relay == w2);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(said(&a), fa, "A said nothing more");
    assert_eq!(said(&b), fb, "B said nothing more");
    eprintln!("[m3] told once, records and progress: ok");

    for x in [&a, &b] {
        assert!(!x.status().diverged);
        x.stop();
    }
    drop((a, b));
    drop((r1, r2));
    let _ = std::fs::remove_dir_all(&base);
}

/// The relay addresses the engine is connected to now, main one first, with their state.
fn relays_of(d: &Dev) -> Vec<(String, bool, bool)> {
    d.s.relay_states().into_iter().map(|r| (r.url, r.main, r.up)).collect()
}

/// The computer that moved the library stays on
/// the old relay too. B was off while A moved from R1 to R2 and C joined on R2;
/// B comes back on R1, meets A there (the only way to the record), follows it to
/// R2 and the three end with the same checksum. When every member has confirmed
/// R2, A leaves R1. Then the deadline: with a member that never moves, A leaves
/// R1 when its `until` passes (set short here).
#[test]
fn live_relay_linger() {
    let base = std::env::temp_dir().join("gleanash-relay-linger-tests").join(gleanash_store::new_id());
    std::fs::create_dir_all(&base).unwrap();
    let port: u16 = std::env::var("GLEANASH_TEST_RELAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8877) + 20;
    since_start();
    let Some(r1) = Relay::start(port, &base) else { return };
    let Some(r2) = Relay::start(port + 1, &base) else { return };
    let (w1, w2) = (r1.ws.clone(), r2.ws.clone());
    let pw = "password1";
    let d = |n: &str| (base.join(n).join("lib"), base.join(n).join("appdata"));
    let move_to = |dev: &Dev, to: &str| {
        let mut cfg = crate::config::Config::default();
        crate::config::apply_sync_settings_in(&dev.app, &mut cfg, Some(&dev.s), to.to_string(), "https://go.example".into(), 10, true).unwrap();
    };

    // ---- A and B on R1, then B goes offline.
    let (ad, aa) = d("a");
    let a = Dev::new(Session::create(&ad, &aa, "Shared", pw).unwrap(), ad.clone(), aa.clone(), &w1);
    a.s.set_device("Alpha", None).unwrap();
    a.s.add_file(&png(10, 60), "one.png", None, "").unwrap();
    a.start();
    let (bd, ba) = d("b");
    let b = Dev::new(pair(&a, &bd, &ba, pw), bd.clone(), ba.clone(), &w1);
    b.s.set_device("Beta", None).unwrap();
    b.start();
    wait("A and B in sync on R1", 60, || in_sync(&[&a, &b]));
    assert_eq!(relays_of(&a).len(), 1, "no move: no old relay");
    b.stop();
    eprintln!("[l1] A and B on R1, B off: ok");

    // ---- A moves to R2: it is on both; C joins through R2.
    move_to(&a, &w2);
    wait("A on R2 (main) and R1 (old), both connected", 60, || relays_of(&a) == vec![(w2.clone(), true, true), (w1.clone(), false, true)]);
    assert_eq!(a.s.linger_relays().iter().map(|o| o.url.clone()).collect::<Vec<_>>(), vec![w1.clone()]);
    let (cd, ca) = d("c");
    let c = Dev::new(pair(&a, &cd, &ca, pw), cd.clone(), ca.clone(), &w2);
    c.s.set_device("Gamma", None).unwrap();
    c.start();
    assert_eq!(c.s.sync_opts().unwrap().relay, w2);
    wait("A and C in sync on R2", 60, || a.status().peers.len() == 1 && a.status().peers[0].sync == PeerSync::InSync && c.status().peers.iter().all(|p| p.sync == PeerSync::InSync) && !c.status().peers.is_empty());
    eprintln!("[l2] A on both relays, C joined on R2: ok");

    // ---- B comes back knowing only R1: A, still there, gives it the record.
    b.start();
    assert_eq!(b.s.sync_opts().unwrap().relay, w1, "B starts on the relay it knows");
    wait("B follows the record to R2", 90, || b.s.sync_opts().map(|o| o.relay).as_deref() == Some(w2.as_str()));
    wait("A, B and C in sync on R2", 90, || in_sync(&[&a, &b, &c]));
    let x = c.s.add_file(&png(11, 50), "two.png", None, "").unwrap();
    wait("C's new item on A and B", 30, || a.win.item(&x.id).is_some() && b.win.item(&x.id).is_some());
    wait("one checksum", 30, || in_sync(&[&a, &b, &c]));
    eprintln!("[l3] B moved from R1 to R2 through A's stay on R1: ok");

    // ---- every member confirmed R2: A leaves R1.
    wait("all three members on R2", 60, || a.s.relay_move_state().is_some_and(|p| p.moved == p.total && p.total == 3));
    wait("A left R1", 30, || relays_of(&a) == vec![(w2.clone(), true, true)]);
    wait("B left R1", 30, || relays_of(&b) == vec![(w2.clone(), true, true)]);
    assert!(a.s.linger_relays().is_empty());
    let y = a.s.add_file(&png(12, 50), "three.png", None, "").unwrap();
    wait("A's item on B and C after leaving R1", 30, || b.win.item(&y.id).is_some() && c.win.item(&y.id).is_some());
    wait("one checksum, no divergence", 30, || in_sync(&[&a, &b, &c]));
    for x in [&a, &b, &c] {
        assert!(!x.status().diverged);
        x.stop();
    }
    drop((a, b, c));
    eprintln!("[l4] A left R1 once every member was on R2: ok");

    // ---- the deadline: a member that never moves holds the stay until `until`.
    let (ad, aa) = d("a2");
    let a = Dev::new(Session::create(&ad, &aa, "Late", pw).unwrap(), ad.clone(), aa.clone(), &w1);
    a.s.set_device("Alpha", None).unwrap();
    a.start();
    let (bd, ba) = d("b2");
    let b = Dev::new(pair(&a, &bd, &ba, pw), bd.clone(), ba.clone(), &w1);
    b.s.set_device("Beta", None).unwrap();
    b.start();
    wait("A and B in sync on R1", 60, || in_sync(&[&a, &b]));
    b.stop(); // never comes back in this test
    move_to(&a, &w2);
    wait("A on R2 and R1", 60, || relays_of(&a) == vec![(w2.clone(), true, true), (w1.clone(), false, true)]);
    // The record says 90 days; make it four seconds.
    let until = gleanash_store::now_ms() + 4000;
    a.s.edit_meta_pub(gleanash_core::merge::LIBRARY, gleanash_core::merge::kind::META, &mut |m, _c, _now| {
        let stamp = m.h.get("relay").cloned().unwrap_or_default();
        m.fields.insert("relay_old".into(), serde_json::json!([{ "url": w1, "until": until }]));
        m.h.insert("relay_old".into(), stamp);
        Ok(())
    })
    .unwrap();
    a.s.refresh();
    assert_eq!(a.s.linger_relays().len(), 1, "B has not moved and the deadline is ahead");
    wait("A leaves R1 when the deadline passes", 30, || relays_of(&a) == vec![(w2.clone(), true, true)]);
    assert!(gleanash_store::now_ms() >= until, "not before the deadline");
    assert!(a.s.linger_relays().is_empty());
    assert!(a.s.relay_progress().is_none() || a.s.relay_progress().is_some_and(|p| p.moved < p.total), "B still counts as not moved");
    a.stop();
    drop((a, b));
    drop((r1, r2));
    let _ = std::fs::remove_dir_all(&base);
    eprintln!("[l5] A left R1 at the deadline: ok");
}

/// When the main relay has said no `welcome`
/// for the threshold (30 minutes; a few seconds here), the settings carry the outage
/// (`relay_outage`) and the person gets one `Notice`. A `welcome` ends it; the next
/// outage shows and tells again. A start that never reached the relay counts too.
#[test]
fn live_relay_down_notice() {
    let base = std::env::temp_dir().join("gleanash-relay-down-tests").join(gleanash_store::new_id());
    std::fs::create_dir_all(&base).unwrap();
    let port: u16 = std::env::var("GLEANASH_TEST_RELAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8877) + 30;
    since_start();
    // Nothing listens on the port yet: the relay is down from the start.
    let ws = format!("ws://127.0.0.1:{port}");
    let (dir, app) = (base.join("lib"), base.join("appdata"));
    let a = Dev::new(Session::create(&dir, &app, "Alone", "password1").unwrap(), dir.clone(), app.clone(), &ws);
    a.s.set_device("Alpha", None).unwrap();
    a.s.set_relay_down_after(Duration::from_secs(4));
    let mut o = opts(&app, &dir, &ws);
    o.timeouts = Some(gleanash_net::Timeouts { reconnect_max: Duration::from_secs(1), ..o.timeouts.clone().unwrap() });
    a.s.start_sync(o).unwrap();
    let told = |n: usize| a.win.notices.lock().unwrap().iter().filter(|t| t.contains("30분째 연결할 수 없습니다")).count() == n;
    assert!(a.s.relay_outage().is_none() && told(0), "nothing to say right after the start");
    wait("the outage shows after the threshold", 30, || a.s.relay_outage().is_some());
    let o1 = a.s.relay_outage().unwrap();
    assert_eq!(o1.host, format!("127.0.0.1:{port}"));
    wait("the notice of the first outage", 10, || told(1));
    std::thread::sleep(Duration::from_secs(2));
    assert!(told(1) && a.s.relay_outage().is_some(), "still down, not told again");
    eprintln!("[d1] never connected: outage + one notice: ok");

    // ---- the relay comes up: the outage goes.
    let Some(r) = Relay::start(port, &base) else { return };
    wait("the outage is gone once the relay says welcome", 30, || a.s.relay_outage().is_none() && a.s.relay_states().iter().any(|x| x.main && x.welcomed));
    assert!(told(1), "no notice for the end");
    // The events thread looks about twice a second: a relay that was up for less than a tick has
    // not ended the outage (a flap is the same outage). Stay up a few ticks.
    std::thread::sleep(Duration::from_millis(1500));
    eprintln!("[d2] connected: outage gone: ok");

    // ---- the relay goes away again: shown and told once more.
    drop(r);
    wait("the second outage shows", 30, || a.s.relay_outage().is_some());
    wait("told again for the second outage", 10, || told(2)); // the notice follows the status within the same tick
    std::thread::sleep(Duration::from_secs(2));
    assert!(told(2), "and only once");
    a.stop();
    drop(a);
    let _ = std::fs::remove_dir_all(&base);
    eprintln!("[d3] second outage: shown and told again once: ok");
}

/// A relay that turns the device away for a limit of the room is told: 4008 (room full: `MAX_PEERS=1`
/// with two devices) and 4030 (daily messages) show in the status as `relay_cap` until a `welcome` ends the first
/// (the second ends after 10 s welcomed), and while it shows the generic 30-minute outage does not apply.
#[test]
fn live_relay_cap() {
    let base = std::env::temp_dir().join("gleanash-relay-cap-tests").join(gleanash_store::new_id());
    std::fs::create_dir_all(&base).unwrap();
    let port: u16 = std::env::var("GLEANASH_TEST_RELAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8877) + 50;
    since_start();
    let Some(r) = Relay::start(port, &base) else { return };
    let ws = r.ws.clone();
    let pw = "password1";
    let (ad, aa) = (base.join("a").join("lib"), base.join("a").join("appdata"));
    let (bd, ba) = (base.join("b").join("lib"), base.join("b").join("appdata"));
    let fast = |app: &Path, dir: &Path| {
        let mut o = opts(app, dir, &ws);
        let t = o.timeouts.clone().unwrap();
        o.timeouts = Some(gleanash_net::Timeouts { reconnect_min: Duration::from_millis(200), reconnect_max: Duration::from_secs(1), room_full_max: Duration::from_secs(4), ..t });
        o
    };
    let a = Dev::new(Session::create(&ad, &aa, "Cap", pw).unwrap(), ad.clone(), aa.clone(), &ws);
    a.s.set_device("Alpha", None).unwrap();
    a.s.start_sync(fast(&aa, &ad)).unwrap();
    let b = Dev::new(pair(&a, &bd, &ba, pw), bd.clone(), ba.clone(), &ws);
    b.s.start_sync(fast(&ba, &bd)).unwrap();
    wait("A and B in sync", 40, || in_sync(&[&a, &b]));
    assert!(a.s.relay_cap().is_none() && b.s.relay_cap().is_none());

    // ---- room full: the relay now holds one connection per room.
    drop(r);
    let Some(r) = Relay::start_vars(port, &base, None, &[("MAX_PEERS", "1")]) else { return };
    wait("one of the two is turned away with 4008", 60, || a.s.relay_cap().is_some() || b.s.relay_cap().is_some());
    let (out, inn) = if a.s.relay_cap().is_some() { (&a, &b) } else { (&b, &a) };
    assert_eq!(out.s.relay_cap().map(|c| c.0), Some(4008));
    assert_eq!(out.status().relay_cap.map(|c| c.0), Some(4008), "the status carries it");
    assert!(out.s.relay_outage().is_none(), "the generic outage does not apply while the relay says why");
    wait("the other one is in", 30, || inn.s.relay_states().iter().any(|x| x.main && x.welcomed));
    assert!(inn.s.relay_cap().is_none());
    // The one that is in leaves: the other gets the place and the notice goes with the `welcome`.
    inn.stop();
    wait("the notice ends with the welcome", 60, || out.s.relay_cap().is_none() && out.s.relay_states().iter().any(|x| x.main && x.welcomed));
    eprintln!("[cap1] 4008 shown and ended by a welcome: ok");

    // ---- daily messages: a relay that counts three.
    out.stop();
    inn.stop();
    drop(r);
    let Some(_r) = Relay::start_vars(port, &base, None, &[("DAILY_MESSAGES", "3")]) else { return };
    a.s.start_sync(fast(&aa, &ad)).unwrap();
    b.s.start_sync(fast(&ba, &bd)).unwrap();
    wait("a device is closed with 4030", 60, || a.s.relay_cap().is_some() || b.s.relay_cap().is_some());
    let c = if a.s.relay_cap().is_some() { &a } else { &b };
    assert_eq!(c.s.relay_cap().map(|x| x.0), Some(4030));
    assert!(c.s.relay_cap().unwrap().1 + 60_000 > gleanash_store::now_ms(), "stamped with the time of the close");
    a.stop();
    b.stop();
    drop(a);
    drop(b);
    let _ = std::fs::remove_dir_all(&base);
    eprintln!("[cap2] 4030 shown: ok");
}

/// A cache (the iPhone app, when the person chose to get originals as they are wanted) and one archive: it fetches the
/// previews it shows, says what is only on it, and lets go of originals that could come again: all of them when it is
/// asked to, the ones not opened for the longest time beyond its limit, and none it was not told another device holds.
#[test]
fn live_cache() {
    use crate::session::session_cache::CacheUsage;
    let base = std::env::temp_dir().join("gleanash-cache-tests").join(gleanash_store::new_id());
    std::fs::create_dir_all(&base).unwrap();
    let port: u16 = std::env::var("GLEANASH_TEST_RELAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8877) + 60;
    since_start();
    let Some(relay) = Relay::start(port, &base) else { return };
    let ws = relay.ws.clone();
    let pw = "password1";
    let d = |n: &str| (base.join(n).join("lib"), base.join(n).join("appdata"));
    let (ad, aa) = d("pc");
    let a = Dev::new(Session::create(&ad, &aa, "Shared", pw).unwrap(), ad.clone(), aa.clone(), &ws);
    a.s.set_device("PC", None).unwrap();
    let x: Vec<_> = (0..4u8).map(|i| a.s.add_file(&png(40 * i + 5, 200 + 10 * i as u32), &format!("{i}.png"), None, "").unwrap()).collect();
    a.start();
    let (bd, ba) = d("phone");
    let b = Dev::new(pair(&a, &bd, &ba, pw), bd.clone(), ba.clone(), &ws);
    assert_eq!(b.s.cache_clear(true), None, "without an engine nobody knows what may go");
    b.s.set_role(Role::Cache).unwrap();
    b.start();
    wait("the phone in sync", 40, || in_sync(&[&a, &b]) && b.win.item(&x[3].id).is_some());
    let nothing = Some(crate::sync::OnlyHere::default());
    wait("nothing is only on the phone", 20, || b.status().only_here == nothing);
    assert_eq!(a.status().only_here, None, "an archive has no such count");
    wait("the originals it would fetch as an archive", 10, || b.status().originals_missing.count == 4);
    assert_eq!(b.s.store().missing_blobs(BlobKind::Thumb).len(), 4, "no preview came by itself");
    assert!(b.s.want_preview(&x[0].id));
    wait("the preview it shows", 20, || b.s.store().has_blob(&x[0].id, BlobKind::Thumb));
    eprintln!("[c1] a cache fetches what it shows: ok");

    // ---- added and edited with the PC off.
    a.stop();
    wait("the phone is alone", 20, || b.status().peers.is_empty());
    let y = b.s.add_file(&png(77, 300), "phone.png", None, "").unwrap();
    b.s.add_address("https://example.invalid/a.png", None).unwrap();
    b.s.patch(&x[1].id, &gleanash_shared::ItemPatch { name: Some("renamed".into()), ..Default::default() }).unwrap();
    let len = |id: &str| b.s.store().blob_len(id, BlobKind::Original).unwrap();
    let only = Some(crate::sync::OnlyHere { ids: [y.id.clone()].into(), bytes: len(&y.id), oldest: y.added, edits: 1, addresses: 1, ..Default::default() });
    wait("what is only on the phone", 20, || b.status().only_here == only);
    assert_eq!(b.s.cache_usage().only_here, 0, "as the last status said it");
    b.s.publish_status(true);
    assert_eq!(b.s.cache_usage(), CacheUsage { previews: b.s.cache_usage().previews, originals: len(&y.id), only_here: len(&y.id) });
    assert_eq!(b.s.cache_clear(false), Some((0, 0)), "the only copy stays");
    b.s.pause_sync();
    assert_eq!(b.status().only_here, only, "known without the engine too");
    assert_eq!(b.s.cache_clear(true), None);
    b.s.resume_sync().unwrap();
    a.start();
    wait("the PC has all of it", 40, || b.status().only_here == nothing && a.s.store().has_blob(&y.id, BlobKind::Original));
    eprintln!("[c2] what is only here, until the archive has it: ok");

    // ---- originals it opened.
    for i in &x {
        b.s.ensure_original(&i.id, &|_| {}).unwrap();
        assert_eq!(b.status().only_here, nothing, "what came from the PC is on the PC");
    }
    wait("the PC said that it holds them", 30, || b.s.cache_clear(true).unwrap().0 == 5);
    let all: Vec<&String> = x.iter().map(|i| &i.id).chain([&y.id]).collect();
    let total: u64 = all.iter().map(|id| len(id)).sum();
    assert_eq!(b.s.cache_clear(true), Some((5, total)));
    {
        let _replacing = b.s.hold_files();
        assert_eq!(b.s.cache_clear(false), Some((0, 0)), "not while a file is being replaced");
    }
    // Opened hours ago: 0 before 2, 2 before 3, 3 before 1; the phone's own a moment ago.
    let opened = |id: &str, hours: u64| {
        let f = std::fs::OpenOptions::new().write(true).open(gleanash_store::original_path(&bd, id)).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(hours * 3600)).unwrap();
    };
    for (i, hours) in [(0, 5), (1, 1), (2, 3), (3, 2)] {
        opened(&x[i].id, hours);
    }
    let kept = || all.iter().map(|id| b.s.store().has_blob(id, BlobKind::Original)).collect::<Vec<_>>();
    let limit = |n: u64| {
        b.s.live.cache_limit.store(n, std::sync::atomic::Ordering::Relaxed);
        b.s.trim_cache();
    };
    limit(total);
    assert_eq!(kept(), [true; 5], "within the limit");
    limit(total - 1);
    assert_eq!(kept(), [false, true, true, true, true], "the one not opened for the longest time");
    assert!(b.s.read_file(&x[2].id, "original").is_ok());
    limit(1);
    assert_eq!(kept(), [false, false, true, false, true], "not what is being looked at");
    // By itself, a moment after an original came.
    opened(&x[2].id, 1);
    b.s.ensure_original(&x[0].id, &|_| {}).unwrap();
    assert_eq!(b.s.read_file(&x[0].id, "original").unwrap(), png(5, 200), "it came again");
    wait("the limit is kept without being asked", 30, || kept() == [true, false, false, false, true]);
    wait("all may go", 30, || b.s.cache_clear(true).unwrap().0 == 2);
    assert_eq!(b.s.cache_clear(false).unwrap().0, 2);
    assert_eq!((kept(), b.s.cache_usage().originals), (vec![false; 5], 0));
    assert!(all.iter().all(|id| a.s.verify_blob(id, BlobKind::Original) == Some(true)), "the archive has every one");
    assert_eq!(b.status().only_here, nothing);
    eprintln!("[c3] originals let go and fetched again: ok");

    // ---- an archive for a while: it keeps everything, and what it kept then stays.
    b.s.live.cache_limit.store(1, std::sync::atomic::Ordering::Relaxed);
    b.s.set_role(Role::Archive).unwrap();
    wait("every original on the phone", 60, || kept() == [true; 5] && b.s.store().missing_blobs(BlobKind::Thumb).len() == 1);
    b.s.trim_cache();
    assert_eq!((b.s.cache_clear(false), b.status().only_here), (Some((0, 0)), None));
    b.s.set_role(Role::Cache).unwrap();
    wait("a cache again", 20, || b.status().only_here == nothing);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!((b.s.cache_clear(false), kept()), (Some((0, 0)), vec![true; 5]), "others may have dropped theirs on its word");
    eprintln!("[c4] an archive lets go of nothing: ok");
    for x in [&a, &b] {
        x.stop();
    }
    drop((a, b));
    drop(relay);
    let _ = std::fs::remove_dir_all(&base);
}

/// U6: the official relay R1 dies, A puts R2 in its settings, and B (whose
/// main relay is the dead R1) is brought over by pasting A's relay link into its relay field.
#[test]
fn live_relay_link() {
    use crate::relaymove::RelayError;
    let base = std::env::temp_dir().join("gleanash-relay-link-tests").join(gleanash_store::new_id());
    std::fs::create_dir_all(&base).unwrap();
    let port: u16 = std::env::var("GLEANASH_TEST_RELAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8877) + 40;
    since_start();
    let Some(r1) = Relay::start(port, &base) else { return };
    let Some(r2) = Relay::start(port + 1, &base) else { return };
    let (w1, w2) = (r1.ws.clone(), r2.ws.clone());
    let pw = "password1";
    let d = |n: &str| (base.join(n).join("lib"), base.join(n).join("appdata"));
    let origin = "https://go.example";

    // ---- A and B on the official relay R1.
    let (ad, aa) = d("a");
    let a = Dev::new(Session::create(&ad, &aa, "Shared", pw).unwrap(), ad.clone(), aa.clone(), &w1);
    a.s.set_device("Alpha", None).unwrap();
    a.s.add_file(&png(10, 60), "one.png", None, "").unwrap();
    a.start();
    let (bd, ba) = d("b");
    let b = Dev::new(pair(&a, &bd, &ba, pw), bd.clone(), ba.clone(), &w1);
    b.s.set_device("Beta", None).unwrap();
    b.start();
    wait("A and B in sync on R1", 60, || in_sync(&[&a, &b]));
    eprintln!("[l1] A and B on R1: ok");

    // ---- R1 stops for good. B is off meanwhile (a direct link would let it follow by itself, §3.9.2 path 1).
    b.stop();
    a.stop();
    drop(r1);

    // ---- A puts R2 into its settings (the pre-check looks at R2 only), through the relay field's own link rule.
    a.start();
    let mut cfg_a = crate::config::Config::default();
    let typed = a.s.relay_from_field(&w2).unwrap();
    assert_eq!(typed, w2, "an address as typed stays as typed");
    crate::relaymove::precheck(&typed, origin, Duration::from_secs(10)).unwrap();
    crate::config::apply_sync_settings_in(&aa, &mut cfg_a, Some(&a.s), typed, origin.into(), 10, true).unwrap();
    assert_eq!(a.s.library_relay().as_deref(), Some(w2.as_str()));
    assert_eq!(a.s.library_relay_old()[0].url, w1);
    let link = a.s.relay_link(origin, &a.s.library_relay().unwrap()).expect("a relay link");
    assert!(link.starts_with(&format!("{origin}/#r=")), "{link}");
    eprintln!("[l2] R1 dead, A on R2, its link: {link}");

    // ---- B starts on the dead R1 and cannot meet A.
    b.start();
    assert_eq!(b.s.sync_opts().unwrap().relay, w1);
    std::thread::sleep(Duration::from_secs(3));
    assert!(b.status().peers.is_empty(), "B and A cannot meet: B is on a relay that is gone");
    assert_ne!(b.s.library_relay().as_deref(), Some(w2.as_str()), "B has not seen the new address");
    let before = b.s.store().with(|r| (r.vector().clone(), r.digest()));

    // ---- another library's link is refused, and nothing changes.
    let (cd, ca) = d("c");
    let other = Session::create(&cd, &ca, "Other", pw).unwrap();
    let other_link = other.relay_link(origin, &w2).unwrap();
    assert_ne!(other_link, link, "its key makes another tag");
    assert_eq!(b.s.relay_from_field(&other_link), Err(RelayError::NotLibraryLink), "another library's link");
    let mut wrong = link.clone();
    wrong.replace_range(wrong.len() - 1.., if link.ends_with('A') { "B" } else { "A" });
    assert_eq!(b.s.relay_from_field(&wrong), Err(RelayError::NotLibraryLink), "a wrong m");
    assert_eq!(b.s.relay_from_field(&format!("{origin}/#r=127.0.0.1")), Err(RelayError::NotLibraryLink), "no m");
    assert_eq!(b.s.sync_opts().unwrap().relay, w1, "still on R1");
    assert_eq!(b.s.store().with(|r| (r.vector().clone(), r.digest())), before, "the record is as it was");
    eprintln!("[l3] another library's link, a wrong m, no m: refused: ok");

    // ---- A's link in B's relay field: m is right, r goes the usual way (clean, pre-check, record), and B joins A on R2.
    let r = b.s.relay_from_field(&link).unwrap();
    assert_eq!(r, w2);
    crate::relaymove::precheck(&r, origin, Duration::from_secs(10)).unwrap();
    let mut cfg_b = crate::config::Config::default();
    crate::config::apply_sync_settings_in(&ba, &mut cfg_b, Some(&b.s), r, origin.into(), 10, true).unwrap();
    assert_eq!(b.s.library_relay().as_deref(), Some(w2.as_str()));
    wait("A and B in sync on R2, the same checksum", 60, || in_sync(&[&a, &b]) && a.status().relay == w2 && b.status().relay == w2);
    let x = a.s.add_file(&png(11, 50), "two.png", None, "").unwrap();
    wait("A's new item on B", 30, || b.win.item(&x.id).is_some());
    assert_eq!(a.s.store().with(|r| r.digest()), b.s.store().with(|r| r.digest()), "equal checksums");
    eprintln!("[l4] B followed A's link to R2: same checksum: ok");

    for x in [&a, &b] {
        assert!(!x.status().diverged);
        x.stop();
    }
    drop((a, b, other));
    drop(r2);
    let _ = std::fs::remove_dir_all(&base);
}
