//! The update check and download against a local HTTP server (started in the
//! test) with test keys, a moved clock and a temporary exe folder: what is
//! downloaded, kept, refused and remembered (docs/DESKTOP_UPDATE.md §4-1, §4-2,
//! §4-5, §5-4). Nothing here touches the real profile.

use super::*;
use crate::control::{Control, Event, Options};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use gleanash_pqc::sign::PrivateKey;
use gleanash_update::trust::{KeyEntry, TrustFile};
use gleanash_update::{rollout_bucket, sign, SignedFile};
use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::mpsc::Receiver;

const T0: u64 = 1_796_428_800; // 2026-12-05T00:00:00Z
const OWN_SEQ: u64 = 11;
const MANIFEST_URL: &str = "https://dl.example.com/windows/stable.json";

// ---------------------------------------------------------------- the server

#[derive(Clone)]
struct Route {
    status: u16,
    body: Vec<u8>,
    /// Send only this many bytes of the body, then hang up (the length header still says all).
    cut: Option<usize>,
}

struct Server {
    port: u16,
    routes: Arc<Mutex<HashMap<String, Route>>>,
    /// (path, the raw request) in arrival order.
    hits: Arc<Mutex<Vec<(String, String)>>>,
    stop: Arc<AtomicBool>,
    th: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start() -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let port = l.local_addr().unwrap().port();
        let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
        let hits: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (r2, h2, s2) = (routes.clone(), hits.clone(), stop.clone());
        let th = std::thread::spawn(move || {
            while !s2.load(Ordering::SeqCst) {
                match l.accept() {
                    Ok((c, _)) => {
                        let (r, h) = (r2.clone(), h2.clone());
                        std::thread::spawn(move || serve(c, r, h));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(3)),
                }
            }
        });
        Server { port, routes, hits, stop, th: Some(th) }
    }

    fn put(&self, path: &str, body: Vec<u8>) {
        lock(&self.routes).insert(path.into(), Route { status: 200, body, cut: None });
    }

    fn put_route(&self, path: &str, r: Route) {
        lock(&self.routes).insert(path.into(), r);
    }

    fn count(&self, path: &str) -> usize {
        lock(&self.hits).iter().filter(|(p, _)| p == path).count()
    }

    fn total(&self) -> usize {
        lock(&self.hits).len()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.th.take() {
            let _ = t.join();
        }
    }
}

fn serve(mut c: TcpStream, routes: Arc<Mutex<HashMap<String, Route>>>, hits: Arc<Mutex<Vec<(String, String)>>>) {
    let _ = c.set_nonblocking(false);
    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
    let mut req = Vec::new();
    let mut b = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
        match c.read(&mut b) {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&b[..n]),
        }
    }
    let req = String::from_utf8_lossy(&req).to_string();
    let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
    lock(&hits).push((path.clone(), req));
    let r = lock(&routes).get(&path).cloned().unwrap_or(Route { status: 404, body: b"no".to_vec(), cut: None });
    let head = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", r.status, r.body.len());
    let _ = c.write_all(head.as_bytes());
    let n = r.cut.unwrap_or(r.body.len()).min(r.body.len());
    let _ = c.write_all(&r.body[..n]);
    let _ = c.flush();
    let _ = c.shutdown(std::net::Shutdown::Both);
}

// ---------------------------------------------------------------- the fixture

fn key(n: u8) -> PrivateKey {
    PrivateKey::from_seed(&[n; 32])
}

fn trust() -> Trust {
    let f = TrustFile {
        format: 1,
        keys: [("K1", 1u8), ("K2", 2)].iter().map(|(n, i)| KeyEntry { name: n.to_string(), public: B64.encode(key(*i).public_key().to_bytes()), role: None }).collect(),
        hosts: vec!["dl.example.com".into()],
    };
    Trust::parse(&serde_json::to_string(&f).unwrap()).unwrap()
}

fn exe_bytes(seed: u8, n: usize) -> Vec<u8> {
    (0..n).map(|i| (i.wrapping_mul(31) as u8) ^ seed).collect()
}

fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

struct Fx {
    dir: PathBuf,
    app: PathBuf,
    exe: PathBuf,
    server: Server,
    now: Arc<AtomicU64>,
    /// The watcher starts asked for: (the file, the process id, background).
    spawned: Arc<Mutex<Vec<(PathBuf, u32, bool)>>>,
    /// The next watcher start fails.
    spawn_fails: Arc<AtomicBool>,
}

impl Fx {
    fn new(name: &str) -> Fx {
        let dir = std::env::temp_dir().join("gleanash-update-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        let (app, bin) = (dir.join("app"), dir.join("bin"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("gleanash.exe");
        std::fs::write(&exe, b"the running exe").unwrap();
        Fx { dir, app, exe, server: Server::start(), now: Arc::new(AtomicU64::new(T0)), spawned: Arc::default(), spawn_fails: Arc::default() }
    }

    fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    fn advance(&self, secs: u64) {
        self.now.fetch_add(secs, Ordering::SeqCst);
    }

    fn setup(&self, auto: bool) -> Setup {
        let now = self.now.clone();
        Setup {
            app_dir: self.app.clone(),
            exe: self.exe.clone(),
            trust: Some(trust()),
            own_seq: OWN_SEQ,
            version: "0.1.0".into(),
            url: MANIFEST_URL.into(),
            http: Arc::new(UreqHttp { https_only: true, rewrite: Some(("https://dl.example.com".into(), format!("http://127.0.0.1:{}", self.server.port))) }),
            clock: Arc::new(move || now.load(Ordering::SeqCst)),
            auto,
            start: Start::Normal,
            spawn: {
                let (log, fails) = (self.spawned.clone(), self.spawn_fails.clone());
                Arc::new(move |p: &Path, pid: u32, bg: bool| {
                    if fails.load(Ordering::SeqCst) {
                        return Err(std::io::Error::other("cannot start"));
                    }
                    lock(&log).push((p.to_path_buf(), pid, bg));
                    Ok(())
                })
            },
            test_swap: false,
        }
    }

    fn up(&self) -> Arc<Updater> {
        Updater::new(self.setup(true))
    }

    fn manifest(&self, seq: u64, rollout: u32, exe: &[u8]) -> Manifest {
        Manifest {
            format: 1,
            channel: "stable".into(),
            platform: platform(),
            seq,
            version: format!("0.{seq}.0"),
            issued: gleanash_update::timeutil::format_utc(self.now()),
            url: format!("https://dl.example.com/windows/{seq}/gleanash.exe"),
            size: exe.len() as u64,
            sha256: sha_hex(exe),
            rollout,
            min_seq: None,
            revoke: vec![],
            notes: [("en".to_string(), format!("notes of {seq}")), ("ko".to_string(), "노트".to_string())].into(),
        }
    }

    /// Put `m` on the server, signed by these keys, and `exe` as its file.
    fn publish_with(&self, m: &Manifest, signers: &[(&str, u8)], exe: &[u8]) {
        let payload = m.to_payload();
        let mut f = SignedFile::unsigned(&payload);
        for (name, i) in signers {
            f.set_sig(name, &sign(&key(*i), &payload, &[*i; 32]));
        }
        self.server.put("/windows/stable.json", f.to_json());
        self.server.put(&format!("/windows/{}/gleanash.exe", m.seq), exe.to_vec());
    }

    fn publish(&self, seq: u64, rollout: u32, exe: &[u8]) -> Manifest {
        let m = self.manifest(seq, rollout, exe);
        self.publish_with(&m, &[("K1", 1)], exe);
        m
    }

    fn state_file(&self) -> StateFile {
        StateFile::from_json(&std::fs::read_to_string(self.app.join(STATE_FILE)).unwrap()).unwrap()
    }

    fn new_file(&self) -> Option<Vec<u8>> {
        std::fs::read(suffixed(&self.exe, ".new")).ok()
    }

    fn part_exists(&self) -> bool {
        suffixed(&self.exe, ".new.part").exists()
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn state(up: &Updater) -> String {
    up.status()["state"].as_str().unwrap().to_string()
}

fn error(up: &Updater) -> Option<String> {
    up.status()["error"].as_str().map(String::from)
}

/// The states the updater announces, one after the other (repeats dropped).
fn record(up: &Updater) -> Arc<Mutex<Vec<String>>> {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = seen.clone();
    up.set_listener(move |v| {
        let st = v["state"].as_str().unwrap().to_string();
        let mut s = lock(&s2);
        if s.last() != Some(&st) {
            s.push(st);
        }
    });
    seen
}

// ---------------------------------------------------------------- tests

#[test]
fn downloads_and_keeps_a_newer_release() {
    let fx = Fx::new("download");
    let exe = exe_bytes(7, 300_000);
    fx.publish(12, 100, &exe);
    let up = fx.up();
    assert_eq!(state(&up), "idle");
    let seen = record(&up);
    assert!(up.check_blocking());

    let st = up.status();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["new"]["version"], "0.12.0");
    assert_eq!(st["new"]["seq"], 12);
    assert_eq!(st["new"]["notes"]["en"], "notes of 12");
    assert_eq!(st["new"]["notes"]["ko"], "노트");
    assert_eq!(st["new"]["urgent"], false);
    assert_eq!(st["current"], json!({"version": "0.1.0", "seq": OWN_SEQ}));
    assert_eq!(st["last_ok"], T0);
    assert_eq!(st["error"], Value::Null);
    assert_eq!(*lock(&seen), ["checking", "downloading", "ready"]);

    // The file is next to the exe, whole, and no partial one is left.
    assert_eq!(fx.new_file().unwrap(), exe);
    assert!(!fx.part_exists());
    // And it is remembered for the next run (U4 hashes it again).
    let sf = fx.state_file();
    let staged = sf.staged.unwrap();
    assert_eq!((staged.found.seq, staged.found.version.as_str(), staged.found.sha256.as_str()), (12, "0.12.0", sha_hex(&exe).as_str()));
    assert_eq!((staged.found.size, staged.prev_max_seq, staged.downloaded_at), (exe.len() as u64, 0, T0));
    assert_eq!(sf.core.max_seq, 12);
    assert_eq!(sf.core.profile_random.len(), 32);

    // One GET of the manifest and one of the exe; nothing that names this installation.
    let hits = lock(&fx.server.hits).clone();
    assert_eq!(hits.iter().map(|h| h.0.as_str()).collect::<Vec<_>>(), ["/windows/stable.json", "/windows/12/gleanash.exe"]);
    for (_, raw) in &hits {
        let low = raw.to_lowercase();
        assert!(raw.starts_with("GET "), "{raw}");
        assert!(!low.contains("cookie") && !low.contains("authorization"), "{raw}");
        assert!(!raw.contains(&sf.core.profile_random) && !raw.contains(fx.dir.to_str().unwrap()), "{raw}");
    }

    // The same manifest again: nothing is downloaded twice.
    assert!(up.check_blocking());
    assert_eq!(fx.server.count("/windows/12/gleanash.exe"), 1);
    assert_eq!(state(&up), "ready");

    // A new run knows it without asking.
    let again = fx.up();
    assert_eq!(again.status()["state"], "ready");
    assert_eq!(again.status()["new"]["seq"], 12);
    assert_eq!(fx.server.total(), 3);
}

#[test]
fn a_newer_release_replaces_the_kept_file() {
    let fx = Fx::new("replace");
    let (e12, e13) = (exe_bytes(1, 50_000), exe_bytes(2, 60_000));
    fx.publish(12, 100, &e12);
    let up = fx.up();
    up.check_blocking();
    assert_eq!(fx.new_file().unwrap(), e12);
    fx.publish(13, 100, &e13);
    up.check_blocking();
    assert_eq!(fx.new_file().unwrap(), e13);
    let sf = fx.state_file();
    assert_eq!(sf.staged.as_ref().unwrap().found.seq, 13);
    // The value before the first of them: giving the file up gives back the whole range.
    assert_eq!((sf.core.max_seq, sf.staged.unwrap().prev_max_seq), (13, 0));
    assert_eq!(up.status()["new"]["seq"], 13);
    // Only one file.
    let names: Vec<_> = std::fs::read_dir(fx.exe.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn refuses_a_manifest_that_does_not_verify() {
    let fx = Fx::new("badsig");
    let exe = exe_bytes(3, 10_000);
    let m = fx.manifest(12, 100, &exe);
    // Signed by a key nobody trusts, under a trusted name.
    fx.publish_with(&m, &[("K1", 3)], &exe);
    let up = fx.up();
    up.check_blocking();
    assert_eq!((state(&up).as_str(), error(&up).as_deref()), ("error", Some("bad_signature")));
    assert_eq!(fx.server.count("/windows/12/gleanash.exe"), 0);
    assert!(fx.new_file().is_none());
    assert!(fx.state_file().staged.is_none());

    // The wrong platform and channel are refused too.
    let mut other = fx.manifest(12, 100, &exe);
    other.platform = "linux-aarch64".into();
    fx.publish_with(&other, &[("K1", 1)], &exe);
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("wrong_platform"));

    // Not JSON, too large, a server error: nothing happens.
    fx.server.put("/windows/stable.json", b"<html>".to_vec());
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("malformed"));
    fx.server.put("/windows/stable.json", vec![b' '; MAX_FILE + 10]);
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("malformed"));
    fx.server.put_route("/windows/stable.json", Route { status: 500, body: vec![], cut: None });
    up.check_blocking();
    assert_eq!((state(&up).as_str(), error(&up).as_deref()), ("error", Some("network")));
    assert_eq!(fx.server.count("/windows/12/gleanash.exe"), 0);

    // A good manifest clears the error.
    fx.publish(12, 100, &exe);
    up.check_blocking();
    assert_eq!((state(&up).as_str(), error(&up)), ("ready", None));
}

#[test]
fn the_own_seq_is_up_to_date() {
    let fx = Fx::new("same");
    let exe = exe_bytes(4, 10_000);
    for seq in [OWN_SEQ, OWN_SEQ - 1] {
        fx.publish(seq, 100, &exe);
        let up = fx.up();
        up.check_blocking();
        assert_eq!(state(&up), "up_to_date");
        assert_eq!(up.status()["last_ok"], T0);
        assert_eq!(fx.server.count(&format!("/windows/{seq}/gleanash.exe")), 0);
        assert!(fx.new_file().is_none());
    }
}

#[test]
fn a_wrong_file_is_deleted_and_three_in_a_row_rest_the_release() {
    let fx = Fx::new("hash");
    let good = exe_bytes(5, 80_000);
    fx.publish(12, 100, &good);
    // The server serves other bytes of the same length (and then a different length).
    fx.server.put("/windows/12/gleanash.exe", exe_bytes(6, 80_000));
    let up = fx.up();
    for n in 1..=2 {
        up.check_blocking();
        assert_eq!((state(&up).as_str(), error(&up).as_deref()), ("error", Some("hash_mismatch")));
        assert!(fx.new_file().is_none() && !fx.part_exists());
        assert_eq!(fx.state_file().hash_fails, Some(HashFails { seq: 12, count: n }));
        assert_eq!(fx.state_file().core.max_seq, 0, "nothing accepted");
    }
    fx.server.put("/windows/12/gleanash.exe", exe_bytes(5, 79_000));
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("hash_mismatch"));
    assert!(!fx.part_exists());
    assert_eq!(fx.state_file().hash_fails, None);
    assert_eq!(fx.state_file().rest, Some(Rest { seq: 12, until: T0 + REST_SECS }));

    // Resting: no more requests for the file, and the screen says what was skipped.
    let n = fx.server.count("/windows/12/gleanash.exe");
    assert_eq!(n, 3);
    up.check_blocking();
    assert_eq!((state(&up).as_str(), up.status()["skipped_seq"].as_u64()), ("up_to_date", Some(12)));
    assert_eq!(fx.server.count("/windows/12/gleanash.exe"), n);

    // A day later, with the right file, it comes.
    fx.advance(REST_SECS + 1);
    fx.server.put("/windows/12/gleanash.exe", good.clone());
    fx.publish(12, 100, &good);
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    assert_eq!(fx.new_file().unwrap(), good);
    assert_eq!(fx.state_file().rest, None);
}

#[test]
fn a_broken_download_leaves_nothing_and_is_tried_again() {
    let fx = Fx::new("cut");
    let exe = exe_bytes(8, 400_000);
    fx.publish(12, 100, &exe);
    fx.server.put_route("/windows/12/gleanash.exe", Route { status: 200, body: exe.clone(), cut: Some(123_456) });
    let up = fx.up();
    up.check_blocking();
    assert_eq!((state(&up).as_str(), error(&up).as_deref()), ("error", Some("download_failed")));
    assert!(fx.new_file().is_none() && !fx.part_exists());
    let sf = fx.state_file();
    assert!(sf.staged.is_none());
    assert_eq!((sf.core.max_seq, sf.hash_fails), (0, None));

    // The file is missing on the server.
    fx.server.put_route("/windows/12/gleanash.exe", Route { status: 404, body: vec![], cut: None });
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("download_failed"));

    // Next time the whole file again (no resuming).
    fx.server.put("/windows/12/gleanash.exe", exe.clone());
    up.check_blocking();
    assert_eq!((state(&up).as_str(), error(&up)), ("ready", None));
    assert_eq!(fx.new_file().unwrap(), exe);
}

#[test]
fn a_folder_that_cannot_be_written_goes_to_the_download_page() {
    let fx = Fx::new("nowrite");
    let exe = exe_bytes(9, 100_000);
    fx.publish(12, 100, &exe);
    let up = fx.up();
    // A folder where the partial file would go: creating the file fails.
    std::fs::create_dir(suffixed(&fx.exe, ".new.part")).unwrap();
    up.check_blocking();
    let st = up.status();
    assert_eq!((st["state"].as_str(), st["error"].clone()), (Some("download_page"), Value::Null));
    assert_eq!((st["new"]["version"].as_str(), st["new"]["seq"].as_u64()), (Some("0.12.0"), Some(12)));
    assert_eq!(fx.server.count("/windows/12/gleanash.exe"), 0, "nothing was downloaded");
    assert!(fx.new_file().is_none());
    assert_eq!(fx.state_file().core.max_seq, 0);

    // Not enough free space is the same.
    std::fs::remove_dir(suffixed(&fx.exe, ".new.part")).unwrap();
    gleanash_store::space::limit(fx.exe.parent().unwrap(), 1000);
    up.check_blocking();
    gleanash_store::space::limit(fx.exe.parent().unwrap(), u64::MAX);
    assert_eq!(state(&up), "download_page");
    assert_eq!(fx.server.count("/windows/12/gleanash.exe"), 0);

    // Once it can be written, it is downloaded.
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    assert_eq!(fx.new_file().unwrap(), exe);
}

#[test]
fn rollout_decides_who_downloads_and_zero_takes_the_file_back() {
    let fx = Fx::new("rollout");
    let exe = exe_bytes(10, 70_000);
    fx.publish(12, 100, &exe);
    let up = fx.up();
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    let max_before = fx.state_file().core.max_seq;
    assert_eq!(max_before, 12);

    // Stopped: the file waiting for the person is deleted and the number given back.
    fx.publish(12, 0, &exe);
    up.check_blocking();
    assert_eq!(state(&up), "up_to_date");
    assert!(fx.new_file().is_none());
    let sf = fx.state_file();
    assert!(sf.staged.is_none());
    assert_eq!(sf.core.max_seq, 0);

    // Not in the bucket: nothing is downloaded. In it: downloaded (the same release again).
    let random: [u8; 16] = std::array::from_fn(|i| u8::from_str_radix(&sf.core.profile_random[2 * i..2 * i + 2], 16).unwrap());
    let bucket = rollout_bucket(&random, 12);
    let n = fx.server.count("/windows/12/gleanash.exe");
    if bucket > 0 {
        fx.publish(12, bucket, &exe);
        up.check_blocking();
        assert_eq!(state(&up), "up_to_date");
        assert_eq!(fx.server.count("/windows/12/gleanash.exe"), n);
    }
    fx.publish(12, bucket + 1, &exe);
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    assert_eq!(fx.new_file().unwrap(), exe);

    // Zero of another release leaves this file alone.
    let e13 = exe_bytes(11, 1000);
    fx.publish(13, 0, &e13);
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    assert_eq!(up.status()["new"]["seq"], 12);
    assert!(fx.new_file().is_some());
}

#[test]
fn the_setting_stops_the_automatic_check_but_not_check_now() {
    let fx = Fx::new("auto");
    let exe = exe_bytes(12, 20_000);
    fx.publish(12, 100, &exe);
    let up = Updater::new(fx.setup(false));
    assert_eq!(up.status()["auto"], false);
    fx.advance(10 * CHECK_EVERY);
    up.tick();
    assert!(!up.wants_check_on_show());
    up.window_shown();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(fx.server.total(), 0);
    assert_eq!(state(&up), "idle");

    // Check now works, and downloads.
    assert_eq!(up.check_now()["state"], "checking");
    let end = Instant::now() + Duration::from_secs(20);
    while state(&up) != "ready" {
        assert!(Instant::now() < end, "never ready: {}", up.status());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fx.new_file().unwrap(), exe);

    // Turning it on with an old last check checks soon.
    fx.advance(2 * SHOW_STALE);
    up.set_auto(true);
    let n = fx.server.count("/windows/stable.json");
    up.tick();
    assert_eq!(fx.server.count("/windows/stable.json"), n + 1);
}

#[test]
fn the_checks_come_at_start_every_six_hours_and_when_the_window_is_shown() {
    let fx = Fx::new("schedule");
    fx.publish(OWN_SEQ, 100, &exe_bytes(13, 1000));
    let up = fx.up();
    let manifest = || fx.server.count("/windows/stable.json");
    up.tick();
    fx.advance(FIRST_CHECK_MIN - 1);
    up.tick();
    assert_eq!(manifest(), 0, "not before a minute");
    fx.advance(FIRST_CHECK_MIN + FIRST_CHECK_SPAN);
    up.tick();
    assert_eq!(manifest(), 1, "within three minutes");
    let t1 = fx.now();
    assert_eq!(up.status()["last_check"], t1);

    fx.advance(CHECK_EVERY - 1);
    up.tick();
    assert_eq!(manifest(), 1);
    fx.advance(1);
    up.tick();
    assert_eq!(manifest(), 2);

    // A window shown again: only when the last check is older than an hour.
    assert!(!up.wants_check_on_show());
    fx.advance(SHOW_STALE);
    assert!(!up.wants_check_on_show());
    fx.advance(1);
    assert!(up.wants_check_on_show());
    up.window_shown();
    let end = Instant::now() + Duration::from_secs(20);
    while manifest() < 3 {
        assert!(Instant::now() < end, "no check after the window was shown");
        std::thread::sleep(Duration::from_millis(10));
    }
    while up.status()["last_check"] != fx.now() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!up.wants_check_on_show());
}

#[test]
fn an_old_manifest_is_marked_frozen_but_still_works() {
    let fx = Fx::new("frozen");
    let exe = exe_bytes(14, 5000);
    let mut m = fx.manifest(12, 100, &exe);
    m.issued = gleanash_update::timeutil::format_utc(T0 - 200 * 86_400);
    fx.publish_with(&m, &[("K1", 1)], &exe);
    let up = fx.up();
    up.check_blocking();
    assert_eq!((state(&up).as_str(), up.status()["frozen"].as_bool()), ("ready", Some(true)));
    // A fresh signature clears it.
    fx.publish(12, 100, &exe);
    up.check_blocking();
    assert_eq!(up.status()["frozen"], false);
    assert_eq!(fx.state_file().frozen, false);
}

#[test]
fn a_revoked_key_is_remembered_and_refused() {
    let fx = Fx::new("revoke");
    let exe = exe_bytes(15, 5000);
    let mut m = fx.manifest(12, 100, &exe);
    m.revoke = vec!["K1".into()];
    fx.publish_with(&m, &[("K2", 2)], &exe);
    let up = fx.up();
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    assert!(fx.state_file().core.revoked.contains("K1"));
    // Later a manifest signed by K1 alone does not count (a new run reads it from the file).
    let up = fx.up();
    fx.publish(13, 100, &exe);
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("key_revoked"));
    assert_eq!(fx.server.count("/windows/13/gleanash.exe"), 0);
}

#[test]
fn at_start_a_missing_or_applied_file_is_forgotten() {
    let fx = Fx::new("restart");
    let exe = exe_bytes(16, 30_000);
    fx.publish(12, 100, &exe);
    fx.up().check_blocking();
    assert!(fx.new_file().is_some());

    // The file was deleted: forgotten, and the release can be downloaded again.
    std::fs::remove_file(suffixed(&fx.exe, ".new")).unwrap();
    let up = fx.up();
    assert_eq!(state(&up), "idle");
    let sf = fx.state_file();
    assert!(sf.staged.is_none());
    assert_eq!(sf.core.max_seq, 0);
    up.check_blocking();
    assert_eq!(state(&up), "ready");

    // A file of the wrong size is not trusted either.
    std::fs::write(suffixed(&fx.exe, ".new"), b"short").unwrap();
    assert_eq!(state(&fx.up()), "idle");
    assert!(fx.new_file().is_none());

    // The running exe is that release (or newer): nothing waits any more.
    let up = fx.up();
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    let mut s = fx.setup(true);
    s.own_seq = 12;
    let applied = Updater::new(s);
    assert_eq!(state(&applied), "idle");
    assert!(fx.new_file().is_none());
    assert!(fx.state_file().staged.is_none());
}

#[test]
fn a_build_without_update_values_is_off_and_writes_nothing() {
    let fx = Fx::new("off");
    let mutations: [fn(&mut Setup); 4] = [|s| s.trust = None, |s| s.own_seq = 0, |s| s.url = String::new(), |s| s.trust = Some(Trust::default())];
    for mutate in mutations {
        let mut s = fx.setup(true);
        mutate(&mut s);
        let up = Updater::new(s);
        assert!(!up.enabled());
        assert_eq!(up.status()["state"], "off");
        assert!(!up.check_blocking());
        up.check_now();
        up.tick();
        up.window_shown();
        up.set_auto(false);
        assert_eq!(up.status()["state"], "off");
    }
    assert_eq!(fx.server.total(), 0);
    assert!(std::fs::read_dir(&fx.app).unwrap().next().is_none(), "no file in the profile");
    // The committed build values: no keys yet, so off (docs/DESKTOP_UPDATE.md §5-2).
    assert!(!build_enabled());
}

#[test]
fn the_state_file_keeps_what_it_does_not_know() {
    let json = r#"{"format":1,"max_seq":4,"revoked":["K1"],"failed_seqs":[3],"profile_random":"","last_check":5,"u4_ok":{"seq":4,"at":9}}"#;
    let f = StateFile::from_json(json).unwrap();
    assert_eq!((f.core.max_seq, f.last_check), (4, Some(5)));
    assert!(f.core.revoked.contains("K1") && f.core.has_failed(3));
    assert_eq!(f.other["u4_ok"]["seq"], 4);
    let back = StateFile::from_json(&f.to_json()).unwrap();
    assert_eq!(back, f);
    assert!(f.to_json().contains("u4_ok"));
    // The crate's own reader takes the same file.
    assert_eq!(State::from_json(&f.to_json()).unwrap().max_seq, 4);
    assert!(StateFile::from_json("{\"format\":9}").is_none());
    assert!(StateFile::from_json("not json").is_none());
    // A damaged file is kept aside and a new state starts.
    let fx = Fx::new("badstate");
    let p = fx.app.join(STATE_FILE);
    std::fs::write(&p, "not json").unwrap();
    assert_eq!(StateFile::load(&p).unwrap(), StateFile::new());
    assert_eq!(std::fs::read_to_string(p.with_extension("json.bad")).unwrap(), "not json");
    // What can still be read of the revocations stays (another format, a wrong field).
    std::fs::write(&p, r#"{"format":2,"revoked":["K1"]}"#).unwrap();
    assert!(StateFile::load(&p).unwrap().core.revoked.contains("K1"));
    std::fs::write(&p, r#"{"format":1,"max_seq":"x","revoked":["K1",7]}"#).unwrap();
    assert!(StateFile::load(&p).unwrap().core.revoked.contains("K1"));
    // Missing: a new state. There but unreadable: an error, never a new state.
    std::fs::remove_file(&p).unwrap();
    assert_eq!(StateFile::load(&p).unwrap(), StateFile::new());
    std::fs::create_dir(&p).unwrap();
    assert!(StateFile::load(&p).is_err());
}

/// A key revoked before is not trusted again because the state file could not be read at start.
#[test]
fn an_unreadable_state_file_holds_the_checks_and_is_not_written_over() {
    let fx = Fx::new("unreadable");
    let exe = exe_bytes(16, 5000);
    let mut m = fx.manifest(12, 100, &exe);
    m.revoke = vec!["K1".into()];
    fx.publish_with(&m, &[("K2", 2)], &exe);
    fx.up().check_blocking();
    assert!(fx.state_file().core.revoked.contains("K1"));
    let p = fx.app.join(STATE_FILE);
    let good = std::fs::read(&p).unwrap();
    // The file cannot be read at this start (a directory stands in for a locked file).
    std::fs::remove_file(&p).unwrap();
    std::fs::create_dir(&p).unwrap();
    let up = fx.up();
    assert_eq!(error(&up).as_deref(), Some("state_io"));
    fx.publish(13, 100, &exe_bytes(17, 5000));
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("state_io"));
    assert_eq!(fx.server.count("/windows/stable.json"), 1, "not even asked: only the first run's check");
    assert!(p.is_dir(), "nothing written over it");
    // Readable again: the next check reads it, and K1 stays revoked.
    std::fs::remove_dir(&p).unwrap();
    std::fs::write(&p, &good).unwrap();
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("key_revoked"));
    assert_eq!(fx.server.count("/windows/13/gleanash.exe"), 0);
}

/// A revocation that cannot be written down is not followed by a download (the next start would not know it).
#[test]
fn a_revocation_that_cannot_be_saved_downloads_nothing() {
    let fx = Fx::new("unsaved");
    let exe = exe_bytes(18, 5000);
    let up = fx.up();
    let p = fx.app.join(STATE_FILE);
    let _ = std::fs::remove_file(&p);
    std::fs::create_dir(&p).unwrap();
    let mut m = fx.manifest(12, 100, &exe);
    m.revoke = vec!["K1".into()];
    fx.publish_with(&m, &[("K2", 2)], &exe);
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("state_io"));
    assert_eq!(fx.server.count("/windows/12/gleanash.exe"), 0);
    assert!(fx.new_file().is_none());
    // Writable again: the next check saves it and downloads.
    std::fs::remove_dir(&p).unwrap();
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    assert!(fx.state_file().core.revoked.contains("K1"));
}

// ---------------------------------------------------------------- the commands

fn opts(fx: &Fx) -> Options {
    Options { app: fx.app.clone(), sync: false, dpapi: false, relay: None, roles: false }
}

fn next_update(rx: &Receiver<Event>, secs: u64, mut f: impl FnMut(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Event::Update { status }) if f(&status) => return status,
            Ok(_) => {}
            Err(_) => panic!("no such update event within {secs} s"),
        }
    }
}

#[test]
fn the_commands_and_the_event() {
    let fx = Fx::new("commands");
    let exe = exe_bytes(17, 90_000);
    fx.publish(12, 100, &exe);
    let c = Control::owned_with_updater(opts(&fx), fx.up());
    let rx = c.subscribe();
    let call = |v: Value| c.handle_value(v).unwrap();

    let st = call(json!({"cmd": "update_status"}));
    assert_eq!((st["state"].as_str(), st["auto"].as_bool()), (Some("idle"), Some(true)));
    assert_eq!(call(json!({"cmd": "settings"}))["update_auto"], true);

    // Check now: the answer says "checking"; the events follow to "ready".
    let st = call(json!({"cmd": "update_check"}));
    assert_eq!(st["state"], "checking");
    let ready = next_update(&rx, 20, |s| s["state"] == "ready");
    assert_eq!(ready["new"]["seq"], 12);
    assert_eq!(call(json!({"cmd": "update_status"})), ready);
    let sf = fx.state_file();
    assert_eq!(sf.staged.unwrap().found.seq, 12);

    // The switch: kept in config.json, answered by `settings`, seen by the updater.
    let st = call(json!({"cmd": "update_set_auto", "auto": false}));
    assert_eq!(st["auto"], false);
    assert_eq!(call(json!({"cmd": "settings"}))["update_auto"], false);
    next_update(&rx, 5, |s| s["auto"] == false);
    let cfg: Value = serde_json::from_slice(&std::fs::read(fx.app.join("config.json")).unwrap()).unwrap();
    assert_eq!(cfg["update_auto"], false);
    let st = call(json!({"cmd": "set_settings", "update_auto": true}));
    assert_eq!(st["update_auto"], true);
    assert_eq!(call(json!({"cmd": "update_status"}))["auto"], true);
    assert!(c.handle_value(json!({"cmd": "update_set_auto"})).is_err(), "auto is required");
    c.shutdown();
}

#[test]
fn the_apply_command_waits_for_an_import_and_ends_the_program() {
    let fx = Fx::new("apply-cmd");
    let exe = exe_bytes(18, 50_000);
    fx.publish(12, 100, &exe);
    let c = Control::owned_with_updater(opts(&fx), fx.up());
    let call = |v: Value| c.handle_value(v);
    let exited = Arc::new(AtomicBool::new(false));
    let (hidden, e2) = (Arc::new(AtomicBool::new(true)), exited.clone());
    let h2 = hidden.clone();
    c.set_update_shell(move || h2.load(Ordering::SeqCst), move || e2.store(true, Ordering::SeqCst));

    // Nothing downloaded yet: refused, with its own code.
    let e = call(json!({"cmd": "update_apply"})).unwrap_err();
    assert_eq!(e.code, "not_ready");
    let rx = c.subscribe();
    call(json!({"cmd": "update_check"})).unwrap();
    next_update(&rx, 20, |s| s["state"] == "ready");

    // An import runs: waiting, and `force` cancels it (the job sees its switch and ends).
    let flag = c.test_hold_import();
    let st = call(json!({"cmd": "update_apply"})).unwrap();
    assert_eq!((st["state"].as_str(), &st["waiting"]), (Some("waiting"), &json!({"cancellable": true})));
    assert!(!flag.load(Ordering::SeqCst));
    assert_eq!(call(json!({"cmd": "update_status"})).unwrap()["state"], "waiting");
    let st = call(json!({"cmd": "update_apply", "force": true})).unwrap();
    assert_eq!(st["state"], "waiting");
    assert!(until(10, || flag.load(Ordering::SeqCst)), "the import was told to stop");
    assert_eq!(std::fs::read(&fx.exe).unwrap(), b"the running exe");
    c.test_release_import();
    assert!(until(10, || exited.load(Ordering::SeqCst)), "the program is asked to end");
    assert_eq!(std::fs::read(&fx.exe).unwrap(), exe);
    // The window was hidden: the watcher starts the new program in the tray.
    assert_eq!(lock(&fx.spawned).first().map(|s| s.2), Some(true));
    // The page acknowledges notices; nothing is pending, so the status is as it was.
    assert_eq!(call(json!({"cmd": "update_ack"})).unwrap()["state"], "applying");
    c.shutdown();
}

#[test]
fn this_build_answers_off_and_keeps_the_setting() {
    // Built without update values (the committed keys file is empty): off, but the switch is still kept.
    let fx = Fx::new("commands-off");
    let c = Control::owned(opts(&fx));
    let call = |v: Value| c.handle_value(v).unwrap();
    let st = call(json!({"cmd": "update_status"}));
    assert_eq!(st["state"], "off");
    assert_eq!(st["current"]["seq"], 0);
    assert_eq!(call(json!({"cmd": "update_check"}))["state"], "off");
    assert_eq!(call(json!({"cmd": "update_set_auto", "auto": false}))["auto"], false);
    drop(c);
    let c = Control::owned(opts(&fx));
    assert_eq!(c.handle_value(json!({"cmd": "settings"})).unwrap()["update_auto"], false);
    assert!(!fx.app.join(STATE_FILE).exists());
}

// ---------------------------------------------------------------- the owner's check

fn http_of(fx: &Fx) -> UreqHttp {
    UreqHttp { https_only: true, rewrite: Some(("https://dl.example.com".into(), format!("http://127.0.0.1:{}", fx.server.port))) }
}

fn cli(fx: &Fx) -> (i32, String) {
    let mut out = Vec::new();
    let code = check_url_with(&http_of(fx), &trust(), OWN_SEQ, MANIFEST_URL, &mut out);
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn the_owners_check_reads_the_public_address_and_the_exe() {
    let fx = Fx::new("cli");
    let exe = exe_bytes(18, 120_000);
    fx.publish(12, 10, &exe);
    let (code, out) = cli(&fx);
    assert_eq!(code, 0, "{out}");
    for want in ["signature valid (key K1)", "version 0.12.0, seq 12, rollout 10%", "newer than this build", "exe sha256", "All checks passed."] {
        assert!(out.contains(want), "{want}\n{out}");
    }
    // The same seq as this build is reported, and still checked to the exe.
    fx.publish(OWN_SEQ, 100, &exe);
    let (code, out) = cli(&fx);
    assert!(code == 0 && out.contains("the same as this build"), "{out}");

    // A wrong exe, a missing exe, a bad signature.
    fx.publish(12, 100, &exe);
    fx.server.put("/windows/12/gleanash.exe", exe_bytes(19, 120_000));
    let (code, out) = cli(&fx);
    assert!(code == 1 && out.contains("FAIL exe sha256") && out.contains("Some checks FAILED."), "{out}");
    fx.server.put_route("/windows/12/gleanash.exe", Route { status: 404, body: vec![], cut: None });
    assert_eq!(cli(&fx).0, 1);
    let m = fx.manifest(12, 100, &exe);
    fx.publish_with(&m, &[("K1", 3)], &exe);
    let (code, out) = cli(&fx);
    assert!(code == 1 && out.contains("manifest rejected: bad_signature"), "{out}");
    // An exe address on a host the app does not trust.
    let mut m = fx.manifest(12, 100, &exe);
    m.url = "https://evil.example.net/gleanash.exe".into();
    fx.publish_with(&m, &[("K1", 1)], &exe);
    let (code, out) = cli(&fx);
    assert!(code == 1 && out.contains("not https on an allowed host"), "{out}");
    // Nothing was written anywhere for it.
    assert!(!fx.app.join(STATE_FILE).exists() && fx.new_file().is_none());
}

// ---------------------------------------------------------------- the replay guard

#[test]
fn an_older_manifest_of_the_same_release_is_a_replay_and_changes_nothing() {
    let fx = Fx::new("replay");
    let exe = exe_bytes(40, 30_000);
    let at = |m: &mut Manifest, secs: u64| m.issued = gleanash_update::timeutil::format_utc(T0 + secs);

    // The owner stopped release 12 (`rollout: 0`, issued an hour in): nothing is downloaded, the manifest is remembered.
    let mut halt = fx.manifest(12, 0, &exe);
    at(&mut halt, 3600);
    fx.publish_with(&halt, &[("K1", 1)], &exe);
    let up = fx.up();
    up.check_blocking();
    assert_eq!((state(&up), error(&up)), ("up_to_date".to_string(), None));
    let sf = fx.state_file();
    assert_eq!((sf.core.seen_seq, sf.core.seen_issued), (12, T0 + 3600));

    // A host hands back the file from before the halt (`rollout: 100`, issued earlier): refused, nothing downloaded.
    let mut before = fx.manifest(12, 100, &exe);
    at(&mut before, 0);
    fx.publish_with(&before, &[("K1", 1)], &exe);
    up.check_blocking();
    assert_eq!(error(&up).as_deref(), Some("stale_replay"));
    assert_eq!(fx.server.count("/windows/12/gleanash.exe"), 0);
    assert!(fx.new_file().is_none());
    let sf = fx.state_file();
    assert_eq!((sf.core.seen_seq, sf.core.seen_issued, sf.core.max_seq), (12, T0 + 3600, 0));

    // The owner's real fix: the same release issued later is taken.
    let mut fixed = fx.manifest(12, 100, &exe);
    at(&mut fixed, 7200);
    fx.publish_with(&fixed, &[("K1", 1)], &exe);
    up.check_blocking();
    assert_eq!((state(&up), error(&up)), ("ready".to_string(), None));
    assert_eq!(fx.state_file().core.seen_issued, T0 + 7200);

    // And a replayed `rollout: 0` from before does not take the waiting file away.
    let mut stop = fx.manifest(12, 0, &exe);
    at(&mut stop, 3600);
    fx.publish_with(&stop, &[("K1", 1)], &exe);
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    assert!(fx.new_file().is_some() && fx.state_file().staged.is_some());
    assert_eq!(fx.state_file().core.seen_issued, T0 + 7200);
}

// ---------------------------------------------------------------- a leaked primary key

/// As the release's key list: K2 is the reserve key.
fn reserve_up(fx: &Fx) -> Arc<Updater> {
    let mut t = trust();
    t.keys.iter_mut().find(|k| k.name == "K2").unwrap().role = gleanash_update::Role::Reserve;
    let mut s = fx.setup(true);
    s.trust = Some(t);
    Updater::new(s)
}

#[test]
fn the_reserve_keys_release_replaces_what_a_leaked_key_left_waiting() {
    let (good, evil) = (exe_bytes(60, 30_000), exe_bytes(61, 31_000));
    // K1 signs a huge number from the far future: the app downloads it. Then K2 brings the ordinary next release.
    for (seq, revoke) in [(u64::MAX, true), (900, false), (12, false), (12, true)] {
        let fx = Fx::new("leaked");
        let mut bad = fx.manifest(seq, 100, &evil);
        bad.issued = "9999-01-01T00:00:00Z".into();
        fx.publish_with(&bad, &[("K1", 1)], &evil);
        let up = reserve_up(&fx);
        up.check_blocking();
        assert_eq!((state(&up), fx.state_file().core.max_seq), ("ready".to_string(), seq));

        let mut fix = fx.manifest(12, 100, &good);
        if revoke {
            fix.revoke = vec!["K1".into()];
        }
        fx.publish_with(&fix, &[("K2", 2)], &good);
        up.check_blocking();
        assert_eq!((state(&up), error(&up)), ("ready".to_string(), None), "{seq} {revoke}");
        assert_eq!(fx.new_file().unwrap(), good);
        let sf = fx.state_file();
        assert_eq!((sf.core.max_seq, sf.core.seen_seq, sf.staged.unwrap().found.seq), (12, 12, 12));
    }
}

#[test]
fn a_new_revocation_drops_the_waiting_file() {
    let fx = Fx::new("revokedrop");
    let exe = exe_bytes(62, 30_000);
    fx.publish(12, 100, &exe);
    let up = reserve_up(&fx);
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    // The reserve key revokes K1 and offers nothing new to this profile: what K1 vouched for does not stay.
    let mut stop = fx.manifest(OWN_SEQ, 100, &exe);
    stop.revoke = vec!["K1".into()];
    fx.publish_with(&stop, &[("K2", 2)], &exe);
    up.check_blocking();
    assert_eq!(state(&up), "up_to_date");
    assert!(fx.new_file().is_none() && fx.state_file().staged.is_none());
}

// ---------------------------------------------------------------- applying: the swap (U4)

/// The program as `Control` is for the update: what runs, what ends, and whether the window is hidden.
#[derive(Default)]
struct Host {
    can: AtomicBool,
    other: AtomicBool,
    cancelled: AtomicUsize,
    /// Cancelling ends the cancellable job.
    cancel_frees: AtomicBool,
    background: AtomicBool,
    exited: AtomicBool,
}

impl ApplyHost for Host {
    fn busy(&self) -> (bool, bool) {
        (self.can.load(Ordering::SeqCst), self.other.load(Ordering::SeqCst))
    }
    fn cancel(&self) {
        self.cancelled.fetch_add(1, Ordering::SeqCst);
        if self.cancel_frees.load(Ordering::SeqCst) {
            self.can.store(false, Ordering::SeqCst);
        }
    }
    fn background(&self) -> bool {
        self.background.load(Ordering::SeqCst)
    }
    fn exit(&self) {
        self.exited.store(true, Ordering::SeqCst);
    }
}

fn until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

/// A release 12 downloaded and waiting (`ready`), its exe bytes, and the updater.
fn ready_fx(name: &str) -> (Fx, Vec<u8>, Arc<Updater>) {
    let fx = Fx::new(name);
    let exe = exe_bytes(50, 40_000);
    fx.publish(12, 100, &exe);
    let up = fx.up();
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    (fx, exe, up)
}

#[test]
fn apply_swaps_the_names_records_it_and_starts_the_watcher() {
    let (fx, exe, up) = ready_fx("apply");
    let host = Arc::new(Host::default());
    host.background.store(true, Ordering::SeqCst);
    let st = up.apply(host.clone(), false).unwrap();
    assert_eq!(st["state"], "applying");
    assert_eq!(st["new"]["seq"], 12);
    assert!(until(10, || host.exited.load(Ordering::SeqCst)), "the program is asked to end");

    // The names: the new file is the exe, the old one is `.old`, nothing is left of `.new`.
    assert_eq!(std::fs::read(&fx.exe).unwrap(), exe);
    assert_eq!(std::fs::read(suffixed(&fx.exe, ".old")).unwrap(), b"the running exe");
    assert!(fx.new_file().is_none());
    // The watcher: `.old --update-watch <this process>`, in the tray because the window was hidden.
    assert_eq!(*lock(&fx.spawned), vec![(suffixed(&fx.exe, ".old"), std::process::id(), true)]);
    // The record: swapped, with what the next start needs; the file that waited is no longer waiting.
    let sf = fx.state_file();
    assert!(sf.staged.is_none());
    let sw = sf.swap.unwrap();
    assert_eq!((sw.seq, sw.from_seq, sw.phase), (12, OWN_SEQ, SwapPhase::Swapped));
    assert_eq!((sw.to_version.as_str(), sw.from_version.as_str()), ("0.12.0", "0.1.0"));
    assert_eq!(sw.notes["en"], "notes of 12");
    assert_eq!(sf.core.max_seq, 12);
    // The status keeps naming the release while it is applied.
    assert_eq!(up.status()["state"], "applying");
    assert_eq!(up.status()["new"]["version"], "0.12.0");
}

#[test]
fn apply_waits_for_what_the_person_started_and_force_cancels_what_it_can() {
    let (fx, exe, up) = ready_fx("waiting");
    let host = Arc::new(Host::default());
    host.can.store(true, Ordering::SeqCst);
    host.cancel_frees.store(true, Ordering::SeqCst);
    let seen = record(&up);
    let st = up.apply(host.clone(), false).unwrap();
    assert_eq!(st["state"], "waiting");
    assert_eq!(st["waiting"], json!({"cancellable": true}));
    assert_eq!(st["new"]["seq"], 12);
    // Nothing happens while the job runs, and without `force` nothing is cancelled.
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(std::fs::read(&fx.exe).unwrap(), b"the running exe");
    assert_eq!(host.cancelled.load(Ordering::SeqCst), 0);
    assert!(!host.exited.load(Ordering::SeqCst));
    // A second ask while waiting is the same apply, now forcing.
    let again = up.apply(host.clone(), true).unwrap();
    assert_eq!(again["state"], "waiting");
    assert!(until(10, || host.exited.load(Ordering::SeqCst)));
    assert!(host.cancelled.load(Ordering::SeqCst) >= 1);
    assert_eq!(std::fs::read(&fx.exe).unwrap(), exe);
    assert_eq!(lock(&seen).iter().map(String::as_str).collect::<Vec<_>>(), ["waiting", "applying"]);

    // A job that cannot be cancelled keeps even a forcing apply waiting, until it ends.
    let (fx, exe, up) = ready_fx("waiting2");
    let host = Arc::new(Host::default());
    host.other.store(true, Ordering::SeqCst);
    let st = up.apply(host.clone(), true).unwrap();
    assert_eq!((st["state"].as_str(), &st["waiting"]), (Some("waiting"), &json!({"cancellable": false})));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(std::fs::read(&fx.exe).unwrap(), b"the running exe");
    assert_eq!(host.cancelled.load(Ordering::SeqCst), 0);
    host.other.store(false, Ordering::SeqCst);
    assert!(until(10, || host.exited.load(Ordering::SeqCst)));
    assert_eq!(std::fs::read(&fx.exe).unwrap(), exe);
}

#[test]
fn apply_needs_a_downloaded_file() {
    let fx = Fx::new("notready");
    let host = Arc::new(Host::default());
    let up = fx.up();
    assert_eq!(up.apply(host.clone(), false), Err(NotReady("no downloaded update waits")));
    assert_eq!(state(&up), "idle");
    // A build without update values.
    let mut s = fx.setup(true);
    s.trust = None;
    let off = Updater::new(s);
    assert_eq!(off.apply(host.clone(), true), Err(NotReady("updates are off in this build")));
    // A refused ask leaves nothing behind: the real one works afterwards.
    let exe = exe_bytes(51, 5000);
    fx.publish(12, 100, &exe);
    up.check_blocking();
    assert!(up.apply(host.clone(), false).is_ok());
    assert!(until(10, || host.exited.load(Ordering::SeqCst)));
}

#[test]
fn a_file_that_changed_since_the_download_is_refused_and_dropped() {
    let (fx, exe, up) = ready_fx("tampered");
    let mut bad = exe.clone();
    bad[100] ^= 1;
    std::fs::write(suffixed(&fx.exe, ".new"), &bad).unwrap();
    let host = Arc::new(Host::default());
    up.apply(host.clone(), false).unwrap();
    assert!(until(10, || state(&up) == "error"));
    assert_eq!(error(&up).as_deref(), Some("hash_mismatch"));
    assert!(!host.exited.load(Ordering::SeqCst));
    assert_eq!(std::fs::read(&fx.exe).unwrap(), b"the running exe");
    assert!(fx.new_file().is_none() && !suffixed(&fx.exe, ".old").exists());
    let sf = fx.state_file();
    assert!(sf.staged.is_none() && sf.swap.is_none());
    // The number is given back: the next check downloads the release again.
    assert_eq!(sf.core.max_seq, 0);
    up.check_blocking();
    assert_eq!(state(&up), "ready");
    assert_eq!(fx.new_file().unwrap(), exe);
}

#[cfg(windows)]
#[test]
fn a_swap_that_cannot_rename_changes_nothing_and_can_be_tried_again() {
    use std::os::windows::fs::OpenOptionsExt;
    let (fx, exe, up) = ready_fx("swapfail");
    let host = Arc::new(Host::default());
    // Another program holds the new file open for reading only (share read): it can be read but not renamed.
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(suffixed(&fx.exe, ".new")).unwrap();
    up.apply(host.clone(), false).unwrap();
    assert!(until(20, || state(&up) == "error"));
    assert_eq!(error(&up).as_deref(), Some("swap_failed"));
    // Nothing changed: the old exe still has its name, no `.old`, the file waits, no record, no watcher.
    assert!(!host.exited.load(Ordering::SeqCst));
    assert_eq!(std::fs::read(&fx.exe).unwrap(), b"the running exe");
    assert!(!suffixed(&fx.exe, ".old").exists());
    let sf = fx.state_file();
    assert!(sf.swap.is_none());
    assert_eq!(sf.staged.as_ref().map(|s| s.found.seq), Some(12));
    assert!(lock(&fx.spawned).is_empty());
    // The status says what failed and still names the release (the page offers "try again").
    let st = up.status();
    assert_eq!((st["state"].as_str(), st["error"].as_str(), st["new"]["seq"].as_u64()), (Some("error"), Some("swap_failed"), Some(12)));

    drop(held);
    up.apply(host.clone(), false).unwrap();
    assert!(until(10, || host.exited.load(Ordering::SeqCst)));
    assert_eq!(std::fs::read(&fx.exe).unwrap(), exe);
}

#[test]
fn a_watcher_that_cannot_start_undoes_the_swap() {
    let (fx, exe, up) = ready_fx("nowatch");
    fx.spawn_fails.store(true, Ordering::SeqCst);
    let host = Arc::new(Host::default());
    up.apply(host.clone(), false).unwrap();
    assert!(until(10, || state(&up) == "error"));
    assert_eq!(error(&up).as_deref(), Some("swap_failed"));
    assert!(!host.exited.load(Ordering::SeqCst));
    assert_eq!(std::fs::read(&fx.exe).unwrap(), b"the running exe");
    assert_eq!(fx.new_file().unwrap(), exe);
    assert!(!suffixed(&fx.exe, ".old").exists());
    let sf = fx.state_file();
    assert!(sf.swap.is_none() && sf.staged.is_some());
    // The next try works.
    fx.spawn_fails.store(false, Ordering::SeqCst);
    up.apply(host.clone(), false).unwrap();
    assert!(until(10, || host.exited.load(Ordering::SeqCst)));
}

// ---------------------------------------------------------------- after the swap

/// What the folder looks like when the watcher has started the new exe: `.old` is the previous exe.
fn swapped_fx(name: &str) -> Fx {
    let (fx, _exe, up) = ready_fx(name);
    let host = Arc::new(Host::default());
    up.apply(host.clone(), false).unwrap();
    assert!(until(10, || host.exited.load(Ordering::SeqCst)));
    fx
}

/// The person's page showed the notice: the status after it.
fn ack(up: &Updater) -> Value {
    up.ack();
    up.status()
}

fn started(fx: &Fx, start: Start, own_seq: u64) -> Arc<Updater> {
    let mut s = fx.setup(true);
    s.start = start;
    s.own_seq = own_seq;
    s.version = if own_seq == 12 { "0.12.0".into() } else { "0.1.0".into() };
    Updater::new(s)
}

#[test]
fn the_new_exe_says_it_is_well_once_and_the_next_start_cleans_up() {
    let fx = swapped_fx("well");
    // The start the watcher made: nothing is cleaned, nothing is said yet.
    let up = started(&fx, Start::AfterUpdate, 12);
    assert!(suffixed(&fx.exe, ".old").exists());
    assert_eq!(fx.state_file().swap.unwrap().phase, SwapPhase::Swapped);
    assert_eq!(up.status()["updated"], Value::Null);
    up.mark_healthy();
    assert_eq!(fx.state_file().swap.unwrap().phase, SwapPhase::Healthy);
    let st = up.status();
    assert_eq!(st["updated"], json!({"from": "0.1.0", "to": "0.12.0", "notes": {"en": "notes of 12", "ko": "노트"}}));
    assert_eq!(st["rolled_back"], Value::Null);
    // The state changed, so the page hears of it; the staged file is gone.
    assert_eq!(state(&up), "idle");
    assert!(fx.state_file().staged.is_none());
    // Saying it twice changes nothing.
    up.mark_healthy();
    assert_eq!(fx.state_file().swap.unwrap().phase, SwapPhase::Healthy);

    // The next start deletes `.old` and `.bad` and the record; the notice stays until the page acknowledges it.
    std::fs::write(suffixed(&fx.exe, ".bad"), b"x").unwrap();
    let next = started(&fx, Start::Normal, 12);
    assert!(!suffixed(&fx.exe, ".old").exists() && !suffixed(&fx.exe, ".bad").exists());
    assert!(fx.state_file().swap.is_none());
    assert_eq!(next.status()["updated"]["to"], "0.12.0");
    let acked = ack(&next);
    assert_eq!(acked["updated"], Value::Null);
    assert!(fx.state_file().updated.is_none());
    // The release 12 is not offered again (it is the running one).
    assert!(StateFile::read(&fx.app.join(STATE_FILE)).unwrap().core.max_seq >= 12);
}

#[test]
fn a_new_exe_started_by_hand_after_the_watcher_died_still_says_it_is_well() {
    let fx = swapped_fx("diedwatch");
    // Not `--after-update`, but this exe is the release that was swapped in.
    let up = started(&fx, Start::Normal, 12);
    assert!(suffixed(&fx.exe, ".old").exists(), "waits for its own well");
    up.mark_healthy();
    assert_eq!(fx.state_file().swap.unwrap().phase, SwapPhase::Healthy);
    assert_eq!(up.status()["updated"]["to"], "0.12.0");
}

#[test]
fn an_old_exe_that_runs_although_the_record_says_swapped_was_put_back() {
    let fx = swapped_fx("restored");
    std::fs::write(suffixed(&fx.exe, ".bad"), b"the new one").unwrap();
    let up = started(&fx, Start::Normal, OWN_SEQ);
    assert!(!suffixed(&fx.exe, ".bad").exists());
    let sf = fx.state_file();
    assert!(sf.swap.is_none() && sf.core.has_failed(12));
    assert_eq!(up.status()["rolled_back"], json!({"version": "0.12.0", "seq": 12, "reason": "restored"}));
    // Saying "well" does nothing for it.
    up.mark_healthy();
    assert_eq!(up.status()["updated"], Value::Null);
}

#[test]
fn after_a_rollback_the_failed_file_goes_and_the_page_hears_of_it_once() {
    let fx = swapped_fx("rolledback");
    // What the watcher leaves: `.bad` is the failed exe, the record says so, the release is marked failed.
    let p = fx.app.join(STATE_FILE);
    let mut sf = StateFile::read(&p).unwrap();
    sf.core.mark_failed(12);
    sf.rolled_back = Some(RolledBack { version: "0.12.0".into(), seq: 12, reason: "timeout".into() });
    sf.swap.as_mut().unwrap().phase = SwapPhase::RolledBack;
    sf.save(&p).unwrap();
    std::fs::write(suffixed(&fx.exe, ".bad"), b"the failed one").unwrap();

    let up = started(&fx, Start::Normal, OWN_SEQ);
    assert!(!suffixed(&fx.exe, ".bad").exists());
    assert!(fx.state_file().swap.is_none());
    let st = up.status();
    assert_eq!(st["rolled_back"], json!({"version": "0.12.0", "seq": 12, "reason": "timeout"}));
    assert_eq!(st["updated"], Value::Null);
    // It stays in the status until the page acknowledges it, also across a restart.
    assert_eq!(started(&fx, Start::Normal, OWN_SEQ).status()["rolled_back"]["seq"], 12);
    assert_eq!(ack(&up)["rolled_back"], Value::Null);
    assert_eq!(started(&fx, Start::Normal, OWN_SEQ).status()["rolled_back"], Value::Null);

    // The failed release is not downloaded again; a newer one is.
    let exe = exe_bytes(60, 9000);
    fx.publish(12, 100, &exe);
    up.check_blocking();
    assert_eq!(state(&up), "up_to_date");
    assert_eq!(up.status()["skipped_seq"], 12);
    assert!(fx.new_file().is_none());
    let e13 = exe_bytes(61, 9000);
    fx.publish(13, 100, &e13);
    up.check_blocking();
    assert_eq!(state(&up), "ready");
}

#[test]
fn leftovers_without_a_record_go_only_when_they_are_old() {
    let fx = Fx::new("stray");
    let (part, old, bad) = (suffixed(&fx.exe, ".new.part"), suffixed(&fx.exe, ".old"), suffixed(&fx.exe, ".bad"));
    for f in [&part, &old, &bad] {
        std::fs::write(f, b"x").unwrap();
    }
    // Fresh files may belong to another copy of the program that is just downloading or swapping.
    fx.up();
    assert!(part.exists() && old.exists() && bad.exists());
    // Old ones are nobody's.
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(2 * 86_400);
    for f in [&part, &old, &bad] {
        std::fs::OpenOptions::new().write(true).open(f).unwrap().set_modified(long_ago).unwrap();
    }
    fx.up();
    assert!(!part.exists() && !old.exists() && !bad.exists());
}

// ---------------------------------------------------------------- measurement (not a test of the product)

/// docs/DESKTOP_UPDATE.md §3-1: does a file the app downloads with `ureq` carry a Mark-of-the-Web
/// (`Zone.Identifier`)? Downloads `GL_MOTW_URL` (default: rustup-init.exe, a real exe) through the same
/// `UreqHttp` and the same file steps as `Updater::download` (`.new.part`, write, sync, rename to `.new`),
/// then lists the file's streams. Run by hand: `cargo test -p gleanash --lib measure_motw -- --ignored --nocapture`
/// (or `desktop-tauri/tools/update-measure.ps1`, which also does the other measurements).
#[test]
#[ignore = "needs the internet; a measurement, run by hand"]
fn measure_motw_of_a_file_ureq_downloads() {
    let url = std::env::var("GL_MOTW_URL").unwrap_or_else(|_| "https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe".into());
    let dir = std::env::temp_dir().join("gleanash-motw").join(gleanash_store::new_id());
    std::fs::create_dir_all(&dir).unwrap();
    let (part, new) = (dir.join("gleanash.exe.new.part"), dir.join("gleanash.exe.new"));
    let mut body = UreqHttp::new().open(&url, true).expect("download starts");
    let mut f = std::fs::File::create(&part).unwrap();
    let n = std::io::copy(&mut body, &mut f).unwrap();
    f.sync_all().unwrap();
    drop(f);
    std::fs::rename(&part, &new).unwrap();
    let streams = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &format!("(Get-Item -LiteralPath '{}' -Stream *).Stream -join ','", new.display())])
        .output()
        .unwrap();
    let streams = String::from_utf8_lossy(&streams.stdout).trim().to_string();
    println!("MOTW-MEASURE url={url} bytes={n} file={} streams=[{streams}] zone_identifier={}", new.display(), streams.split(',').any(|s| s.eq_ignore_ascii_case("Zone.Identifier")));
    let _ = std::fs::remove_dir_all(&dir);
}
