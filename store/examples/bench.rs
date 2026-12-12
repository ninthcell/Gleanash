//! Scale test of the desktop local store (like the old server's bench):
//! records are opaque sealed strings of realistic size.
//!
//!   cargo run --release -p gleanash-store --example bench -- [items] [ops]
//!
//! Open time and memory are measured in a fresh child process (this program
//! run with `--open`), so nothing the bench built is counted.

use gleanash_store::core::{Op, VClock};
use gleanash_store::{BlobKind, KeyBundle, Options, Store, ITEM};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A sealed record of realistic size (an encrypted item is ~300-600 bytes).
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

fn id(k: usize) -> String {
    format!("it{k:08}")
}

fn human(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MB", b as f64 / (1 << 20) as f64)
    } else {
        format!("{:.1} KB", b as f64 / 1024.0)
    }
}

/// (working set, peak working set) of a process.
fn mem(pid: u32) -> (u64, u64) {
    if cfg!(windows) {
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!("$p=Get-Process -Id {pid}; \"$($p.WorkingSet64) $($p.PeakWorkingSet64)\"")])
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&out.stdout);
        let v: Vec<u64> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        (v.first().copied().unwrap_or(0), v.get(1).copied().unwrap_or(0))
    } else {
        let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        let kb = |k: &str| s.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) * 1024;
        (kb("VmRSS:"), kb("VmHWM:"))
    }
}

fn opts() -> Options {
    Options { snapshot_min: u64::MAX, ..Options::default() }
}

/// Child: open, report time and memory.
fn open_child(dir: &Path, app: &Path) {
    let t = Instant::now();
    let s = Store::open(dir, app, opts()).unwrap();
    let open = t.elapsed().as_secs_f64();
    let n = s.with(|r| r.records().filter(|x| x.is_live()).count());
    std::thread::sleep(Duration::from_millis(300));
    let (ws, peak) = mem(std::process::id());
    println!("{open} {n} {ws} {peak}");
    drop(s);
}

fn measure_open(dir: &Path, app: &Path) -> (f64, usize, u64, u64) {
    let out = Command::new(std::env::current_exe().unwrap()).args(["--open", dir.to_str().unwrap(), app.to_str().unwrap()]).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let v: Vec<&str> = s.split_whitespace().collect();
    assert!(v.len() >= 4, "child failed: {s} {}", String::from_utf8_lossy(&out.stderr));
    (v[0].parse().unwrap(), v[1].parse().unwrap(), v[2].parse().unwrap(), v[3].parse().unwrap())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--open") {
        open_child(Path::new(&args[2]), Path::new(&args[3]));
        return;
    }
    let n: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(50_000);
    let ops: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3000);
    let base: PathBuf = std::env::temp_dir().join(format!("gleanash-store-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (dir, app) = (base.join("lib"), base.join("app"));
    let keys = KeyBundle { salt: "c2FsdA==".into(), iter: 600_000, wrapped_dk: sealed(1, 80), ..Default::default() };
    println!("gleanash-store bench: {n} sealed items, {ops} single commits");

    // 1. Fill.
    let s = Store::create(&dir, &app, "benchlib", &keys, opts()).unwrap();
    let t = Instant::now();
    for chunk in (0..n).collect::<Vec<_>>().chunks(500) {
        let batch: Vec<Op> = chunk.iter().map(|&k| Op::Put { id: id(k), kind: ITEM.into(), v: sealed(k as u64 + 7, 300 + k % 300), k: None }).collect();
        s.commit(&batch).unwrap();
    }
    for f in 0..200 {
        s.commit(&[Op::Put { id: format!("fo{f:06}"), kind: "f".into(), v: sealed(f + 1_000_000, 120), k: None }]).unwrap();
    }
    s.flush_now().unwrap();
    println!("1. fill in commits of 500: {:.2}s, journal {}", t.elapsed().as_secs_f64(), human(s.status().journal_bytes));

    // 2. Snapshot, while another thread commits: how long a commit waits.
    let s = std::sync::Arc::new(s);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (s2, st2) = (s.clone(), stop.clone());
    let probe = std::thread::spawn(move || {
        let (mut worst, mut k) = (0f64, 0u64);
        while !st2.load(std::sync::atomic::Ordering::Relaxed) {
            let t = Instant::now();
            s2.commit(&[Op::Put { id: id((k as usize * 31) % n), kind: ITEM.into(), v: sealed(k + 31337, 400), k: None }]).unwrap();
            worst = worst.max(t.elapsed().as_secs_f64() * 1000.0);
            k += 1;
            std::thread::sleep(Duration::from_micros(300));
        }
        (worst, k)
    });
    std::thread::sleep(Duration::from_millis(50));
    let t = Instant::now();
    s.compact().unwrap();
    let dt = t.elapsed().as_secs_f64() * 1000.0;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let (worst, k) = probe.join().unwrap();
    let s = std::sync::Arc::try_unwrap(s).ok().unwrap();
    let snap = s.status().snapshot_bytes;
    println!("2. snapshot: {} written in {dt:.0} ms; a commit from another thread waited up to {worst:.1} ms meanwhile ({k} commits)", human(snap));
    drop(s);

    // 3. Open from the snapshot (fresh process).
    let (t_open, live, ws, peak) = measure_open(&dir, &app);
    println!("3. open (snapshot only): {t_open:.2}s, {live} live records, memory {} (peak {})", human(ws), human(peak));

    // 4. Single commits with the background writer (fsync every 0.4 s).
    let s = Store::open(&dir, &app, opts()).unwrap();
    let dev = s.device();
    let t = Instant::now();
    for k in 0..ops {
        let i = (k * 7919) % n;
        s.commit(&[Op::Put { id: id(i), kind: ITEM.into(), v: sealed(k as u64 + 99, 400), k: None }]).unwrap();
    }
    let dt = t.elapsed().as_secs_f64();
    println!("4. {ops} single commits: {dt:.2}s ({:.0} commits/s), journal {}", ops as f64 / dt, human(s.status().journal_bytes));

    // 5. Commit + flush_now (fsync + device marker, then exposed).
    let t = Instant::now();
    let m = 50;
    for k in 0..m {
        s.commit(&[Op::Put { id: id(k), kind: ITEM.into(), v: sealed(k as u64 + 5555, 400), k: None }]).unwrap();
        s.flush_now().unwrap();
    }
    println!("5. commit + flush_now (exposed to peers): {:.1} ms each", t.elapsed().as_secs_f64() * 1000.0 / m as f64);
    assert_eq!(s.hello().v.get(&dev), s.with(|r| r.counter()));

    // 6. Delta for 100 edits.
    let peer: VClock = s.hello().v;
    for k in 0..100 {
        let i = (k * 499) % n;
        s.commit(&[Op::Put { id: id(i), kind: ITEM.into(), v: sealed(k as u64 + 777, 400), k: None }]).unwrap();
    }
    let t = Instant::now();
    let d = s.delta_for(&peer).unwrap();
    let dt = t.elapsed().as_secs_f64() * 1000.0;
    let bytes = serde_json::to_vec(&d).unwrap().len() as u64;
    println!("6. delta for 100 edits: {} records, {} ({:.2} % of the snapshot), made in {dt:.1} ms incl. flush", d.records.len(), human(bytes), bytes as f64 * 100.0 / snap as f64);
    let t = Instant::now();
    let l = s.listing().unwrap();
    let lb = serde_json::to_vec(&l).unwrap().len() as u64;
    println!("   full-reconcile listing: {} in {:.0} ms", human(lb), t.elapsed().as_secs_f64() * 1000.0);

    // 7. Blobs: original + preview, fsynced, then the commit, exposed.
    let orig: Vec<u8> = sealed(42, 300 * 1024).into_bytes();
    let prev: Vec<u8> = sealed(43, 20 * 1024).into_bytes();
    let t = Instant::now();
    for k in 0..20 {
        let bid = format!("up{k:06}");
        s.put_original(&bid, &mut &orig[..]).unwrap();
        s.put_preview(&bid, &prev).unwrap();
        s.commit(&[Op::Put { id: bid, kind: ITEM.into(), v: sealed(k + 4242, 400), k: None }]).unwrap();
        s.flush_now().unwrap();
    }
    println!("7. add a 300 KB original + 20 KB preview, commit, flush: {:.1} ms each", t.elapsed().as_secs_f64() * 1000.0 / 20.0);
    let t = Instant::now();
    for k in 0..1000 {
        s.read_blob(&format!("up{:06}", k % 20), BlobKind::Thumb, 0, 1 << 20).unwrap();
    }
    println!("   preview read from the pack: {:.3} ms", t.elapsed().as_secs_f64());
    let journal = s.status().journal_bytes;
    drop(s);

    // 8. Open with a long journal (no snapshot since the fill).
    let (t_open, _, ws, peak) = measure_open(&dir, &app);
    println!("8. open with {} of journal to replay: {t_open:.2}s, memory {} (peak {})", human(journal), human(ws), human(peak));

    // 9. Snapshot again and open.
    let s = Store::open(&dir, &app, opts()).unwrap();
    let t = Instant::now();
    s.compact().unwrap();
    println!("9. snapshot after the edits: {} in {:.0} ms", human(s.status().snapshot_bytes), t.elapsed().as_secs_f64() * 1000.0);
    drop(s);
    let (t_open, _, ws, peak) = measure_open(&dir, &app);
    println!("   open: {t_open:.2}s, memory {} (peak {})", human(ws), human(peak));
    let _ = std::fs::remove_dir_all(&base);
}
