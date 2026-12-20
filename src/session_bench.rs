//! Scale bench of the desktop session (P5): a library of sealed items and
//! folders made with the real formats and keys, then the costs the window
//! sees. Not part of the normal test run:
//!
//!   cargo test --release --lib -p gleanash session_bench -- --ignored --nocapture --test-threads=1
//!
//! `BENCH_ITEMS` (default 50,000) and `BENCH_FOLDERS` (200) set the size.
//! `BENCH_DUPS` = p (percent): every item gets a content hash and p % of
//! them repeat another item's content (merged entries);
//! unset: no hashes (as libraries made before the back-fill).
//! Measured: building the merged view, open + unlock + first merge in a fresh
//! child process (time, working set, peak), the time from a one-item edit to
//! the window's `Update`, the time from applying a remote delta of 1 / 100 /
//! 5,000 changed records to the window's `Update`, the store lock held by
//! those re-merges (a commit from another thread waits that long), and the
//! window-thread cost of taking an `Update` into its model (`Library`).
//! `BENCH_TAKEN_ITEMS` (default 50,000) sizes the date-taken back-fill bench
//! (`taken_backfill_bench`): old items with real sealed originals and no date
//! recorded, read in batches and written back.

use crate::backend::Reply;
use crate::crypto::{self, Key};
use crate::pairing::JoinOffer;
use crate::session::{Locked, Session, Update};
use gleanash_core::merge::{kind, FileInfo, FolderDoc, ItemDoc};
use gleanash_core::{Clock, Op};
use gleanash_shared::{ItemPatch, Library};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CHILD: &str = "GLEANASH_SESSION_BENCH_CHILD";

fn env_n(k: &str, d: usize) -> usize {
    std::env::var(k).ok().and_then(|s| s.parse().ok()).unwrap_or(d)
}

fn human(b: u64) -> String {
    format!("{:.1} MB", b as f64 / (1 << 20) as f64)
}

/// (working set, peak working set) of a process.
pub(crate) fn mem(pid: u32) -> (u64, u64) {
    let out = Command::new("powershell").args(["-NoProfile", "-Command", &format!("$p=Get-Process -Id {pid}; \"$($p.WorkingSet64) $($p.PeakWorkingSet64)\"")]).output();
    let s = out.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let v: Vec<u64> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    (v.first().copied().unwrap_or(0), v.get(1).copied().unwrap_or(0))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Key {
    let mut o = [0u8; 32];
    for i in 0..32 {
        o[i] = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    o
}

fn item_id(k: usize) -> String {
    format!("it{k:08}")
}
fn folder_id(k: usize) -> String {
    format!("fo{k:06}")
}

/// Fill a fresh library: `n` items (2-4 tags, one folder, realistic file
/// fields) and `f` folders (a two-level tree), sealed with the library key,
/// committed 500 at a time.
pub(crate) fn fill(s: &Session, n: usize, f: usize) {
    let dups = std::env::var("BENCH_DUPS").ok().and_then(|x| x.parse::<usize>().ok());
    // Content k: items k and k + distinct share it for the first p % of items.
    let distinct = dups.map(|p| n - n * p.min(50) / 100).unwrap_or(n).max(1);
    let dk = s.data_key()[0];
    let mut c = Clock::new(s.store().device());
    let now = gleanash_store::now_ms();
    let mut ops = vec![];
    for k in 0..f {
        let parent = (k >= 20).then(|| folder_id(k % 20));
        let d = FolderDoc::new(&format!("Folder {k}"), parent.as_deref(), &mut c, now);
        let id = folder_id(k);
        ops.push(Op::Put { v: crypto::seal_record(&dk, kind::FOLDER, &id, &serde_json::to_vec(&d).unwrap()), id, kind: kind::FOLDER.into(), k: None });
    }
    s.store().commit(&ops).unwrap();
    for chunk in (0..n).collect::<Vec<_>>().chunks(500) {
        let ops: Vec<Op> = chunk
            .iter()
            .map(|&k| {
                let file = FileInfo {
                    ext: "jpg".into(),
                    mime: "image/jpeg".into(),
                    size: 100_000 + k as u64,
                    width: 1200,
                    height: 800,
                    palette: vec![[10, 20, 30], [40, 50, 60], [70, 80, 90]],
                    added: now as i64 - k as i64,
                    fk: crypto::b64e(&[k as u8; 32]),
                    has_thumb: true,
                    ch: if dups.is_some() { format!("content-{}", k % distinct) } else { String::new() },
                    ..Default::default()
                };
                let mut d = ItemDoc::new(&format!("picture {k}"), file, &mut c, now);
                for t in 0..(2 + k % 3) {
                    d.add_tag(&format!("tag{}", (k * 7 + t) % 300), &mut c, now);
                }
                if f > 0 {
                    d.add_folder(&folder_id(k % f), &mut c, now);
                }
                let id = item_id(k);
                Op::Put { v: crypto::seal_record(&dk, kind::ITEM, &id, &serde_json::to_vec(&d).unwrap()), id, kind: kind::ITEM.into(), k: None }
            })
            .collect();
        s.store().commit(&ops).unwrap();
    }
    s.store().flush_now().unwrap();
}

/// Updates the session sends, with their arrival time.
fn listen(s: &Session) -> Receiver<(Instant, Update)> {
    let (tx, rx) = channel();
    let tx = std::sync::Mutex::new(tx);
    s.attach(Box::new(move |r| {
        if let Reply::Update(u) = r {
            let _ = tx.lock().unwrap().send((Instant::now(), *u));
        }
    }));
    rx
}

/// Wait for an update that holds item `id`; drains older ones.
fn wait_item(rx: &Receiver<(Instant, Update)>, id: &str, limit: Duration) -> (Instant, Update) {
    let end = Instant::now() + limit;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let (t, u) = rx.recv_timeout(left).expect("no update in time");
        if u.full || u.items.iter().any(|x| x.id == id || x.members.iter().any(|m| m == id)) {
            return (t, u);
        }
    }
}

fn drain(rx: &Receiver<(Instant, Update)>) {
    std::thread::sleep(Duration::from_millis(100));
    while rx.try_recv().is_ok() {}
}

/// The window thread's part of an update (as `App::update` does), timed.
fn window_apply(lib: &mut Library, u: Update) -> f64 {
    let t = Instant::now();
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
    t.elapsed().as_secs_f64() * 1000.0
}

/// The longest a commit from another thread waits for the store lock while
/// `work` runs (sampled every 0.5 ms).
fn lock_wait_during(s: &Arc<Session>, work: impl FnOnce()) -> f64 {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (st, s2) = (stop.clone(), s.clone());
    let probe = std::thread::spawn(move || {
        let mut worst = 0f64;
        while !st.load(std::sync::atomic::Ordering::Relaxed) {
            let t = Instant::now();
            s2.store().with(|r| r.counter());
            worst = worst.max(t.elapsed().as_secs_f64() * 1000.0);
            std::thread::sleep(Duration::from_micros(500));
        }
        worst
    });
    work();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    probe.join().unwrap()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Child: open + unlock (first merge) + attach (first full update).
#[test]
#[ignore]
fn session_bench_open_child() {
    let Ok(dir) = std::env::var(CHILD) else { return };
    let app = PathBuf::from(std::env::var(format!("{CHILD}_APP")).unwrap());
    let dk = unhex(&std::env::var(format!("{CHILD}_DK")).unwrap());
    let t = Instant::now();
    let l = Locked::open(Path::new(&dir), &app).unwrap();
    let t_store = t.elapsed().as_secs_f64();
    let s = l.unlock(vec![dk]).unwrap();
    let t_unlock = t.elapsed().as_secs_f64();
    let rx = listen(&s);
    let (_, u) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    let t_attach = t.elapsed().as_secs_f64();
    let mut lib = Library::default();
    let win = window_apply(&mut lib, u);
    std::thread::sleep(Duration::from_millis(300));
    let (ws, peak) = mem(std::process::id());
    println!("
@@ {t_store} {t_unlock} {t_attach} {win} {} {ws} {peak}", lib.items.len());
    s.detach();
}

#[test]
#[ignore]
fn session_bench() {
    let n = env_n("BENCH_ITEMS", 50_000);
    let nf = env_n("BENCH_FOLDERS", 200);
    let base = std::env::temp_dir().join(format!("gleanash-session-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (dir, app) = (base.join("a"), base.join("app"));
    println!("session bench: {n} items, {nf} folders (one machine)");

    let s = Session::create(&dir, &app, "Bench", "pw").unwrap();
    let t = Instant::now();
    fill(&s, n, nf);
    println!("fill (seal + commit): {:.2} s", t.elapsed().as_secs_f64());
    s.refresh();
    let dk = s.data_key()[0];
    let none = std::collections::BTreeSet::new();
    let open = |r: &gleanash_core::Record, v: &gleanash_core::Version| crypto::open_record(&dk, &r.kind, &r.id, &v.v);
    s.store().with(|rep| {
        let t = Instant::now();
        let v = gleanash_core::merge::view(rep, &none, open);
        println!("core: merge::view of the whole library (decrypt + parse + merge): {:.0} ms, {} items, {} entries ({} merged)", t.elapsed().as_secs_f64() * 1000.0, v.items.len(), v.entries().count(), v.groups.len());
        let t = Instant::now(); // P5-only
        let mut m = gleanash_core::merge::Merger::new(); // P5-only
        m.update(rep, None, &none, open); // P5-only
        let t1 = t.elapsed().as_secs_f64() * 1000.0; // P5-only
        let t = Instant::now(); // P5-only
        m.update(rep, None, &none, open); // P5-only
        let t2 = t.elapsed().as_secs_f64() * 1000.0; // P5-only
        let ids = [item_id(1), item_id(2)]; // P5-only
        let t = Instant::now(); // P5-only
        m.update(rep, Some(&mut ids.iter().map(String::as_str)), &none, open); // P5-only
        let t3 = t.elapsed().as_secs_f64() * 1000.0; // P5-only
        println!("core: Merger built from scratch {t1:.0} ms; checked against every record with nothing changed {t2:.1} ms; updated for 2 named records {t3:.3} ms"); // P5-only
    });
    s.store().compact().unwrap();
    s.detach();
    drop(s);

    // Open in a fresh process.
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "session_bench::session_bench_open_child", "--nocapture", "--test-threads=1"])
        .env(CHILD, &dir)
        .env(format!("{CHILD}_APP"), &app)
        .env(format!("{CHILD}_DK"), hex(&dk))
        .output()
        .unwrap();
    let so = String::from_utf8_lossy(&out.stdout);
    let line = so.lines().find_map(|l| l.split_once("@@ ").map(|x| x.1)).unwrap_or_else(|| panic!("child failed: {so} {}", String::from_utf8_lossy(&out.stderr)));
    let v: Vec<f64> = line.split_whitespace().map(|x| x.parse().unwrap()).collect();
    println!(
        "open in a fresh process: store {:.2} s, + unlock and first merge {:.2} s, + first window update {:.2} s ({} items); window takes the full update in {:.0} ms; memory {} (peak {})",
        v[0], v[1], v[2], v[4], v[3], human(v[5] as u64), human(v[6] as u64)
    );

    // The window's view of the session from here on.
    let l = Locked::open(&dir, &app).unwrap();
    let a = l.unlock(vec![dk]).unwrap();
    let rx = listen(&a);
    let (_, u) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    let mut lib = Library::default();
    window_apply(&mut lib, u);
    drain(&rx);

    // One-item edits: from the call to the window's update.
    let mut lat = vec![];
    let mut win = vec![];
    for k in 0..20 {
        let id = item_id((k * 7919) % n);
        let t = Instant::now();
        a.patch(&id, &ItemPatch { star: Some((k % 5) as u8 + 1), ..Default::default() }).unwrap();
        let (at, u) = wait_item(&rx, &id, Duration::from_secs(30));
        lat.push((at - t).as_secs_f64() * 1000.0);
        win.push(window_apply(&mut lib, u));
    }
    let worst = lock_wait_during(&a, || {
        a.patch(&item_id(5), &ItemPatch { star: Some(3), ..Default::default() }).unwrap();
    });
    println!(
        "one-item edit -> window update: median {:.1} ms, max {:.1} ms; window applies it in {:.2} ms; store lock wait during an edit up to {worst:.1} ms",
        median(lat.clone()),
        lat.iter().cloned().fold(0.0, f64::max),
        median(win)
    );
    drain(&rx);

    // The window re-sorts its list after every update (`App::rebuild_list`):
    // by name, lower-casing in every comparison vs once per item.
    let items = &lib.items;
    let mut v: Vec<usize> = (0..items.len()).collect();
    let t = Instant::now();
    v.sort_by(|a, b| items[*a].name.to_lowercase().cmp(&items[*b].name.to_lowercase()));
    let t_cmp = t.elapsed().as_secs_f64() * 1000.0;
    let mut w: Vec<usize> = (0..items.len()).collect();
    let t = Instant::now();
    w.sort_by_cached_key(|i| items[*i].name.to_lowercase());
    let t_key = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(v, w);
    let mut w: Vec<usize> = (0..items.len()).collect();
    let t = Instant::now();
    w.sort_by_key(|i| items[*i].added);
    println!("window list of {} items sorted by name: lower-casing in each comparison {t_cmp:.0} ms, once per item {t_key:.0} ms (by date added {:.1} ms)", items.len(), t.elapsed().as_secs_f64() * 1000.0);

    // A second device with the whole library (first sync through the seam).
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined(&base.join("b"), &base.join("app-b"), &offer, "pw").unwrap();
    let d = a.store().delta_for(&b.store().hello().v).unwrap();
    let t = Instant::now();
    b.store().apply_delta(&d).unwrap();
    let t_apply = t.elapsed().as_secs_f64();
    b.refresh();
    println!("new device: apply a {}-record delta {:.2} s, then merge it {:.2} s", d.records.len(), t_apply, t.elapsed().as_secs_f64() - t_apply);
    drop(d);

    // Remote deltas of 1 / 100 / 5,000 changed records, applied to A.
    for (round, m) in [1usize, 100, 5000].into_iter().enumerate() {
        let ids: Vec<String> = (0..m).map(|k| item_id((k * 104_729 + round * 13) % n)).collect();
        b.edit_items(&ids, &|d, c, now| {
            d.set_star((d.star + 1) % 6, c, now);
            Ok(())
        })
        .unwrap();
        let d = b.store().delta_for(&a.store().hello().v).unwrap();
        drain(&rx);
        let last = ids.last().unwrap().clone();
        let a2 = a.clone();
        let mut at = None;
        let worst = lock_wait_during(&a, || {
            let t = Instant::now();
            a2.store().apply_delta(&d).unwrap();
            let t_apply = t.elapsed().as_secs_f64() * 1000.0;
            let (got, u) = wait_item(&rx, &last, Duration::from_secs(60));
            at = Some((t_apply, (got - t).as_secs_f64() * 1000.0, u.items.len(), window_apply(&mut lib, u)));
        });
        let (t_apply, t_win, got, w) = at.unwrap();
        println!(
            "remote delta of {m} records ({} in the message): store apply {t_apply:.1} ms, window update after {t_win:.1} ms (incl. the watcher's 25 ms burst wait; {got} items in it); window applies it in {w:.2} ms; store lock wait up to {worst:.1} ms",
            d.records.len()
        );
    }

    // A folder change (re-derives every item's folder / vault state).
    let f0 = folder_id(0);
    let t = Instant::now();
    a.update_folder(&f0, &gleanash_shared::FolderRequest { name: Some("Renamed".into()), ..Default::default() }).unwrap();
    println!("rename a folder -> merged: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);

    a.detach();
    b.detach();
    drop((a, b));
    std::thread::sleep(Duration::from_millis(300));
    let _ = std::fs::remove_dir_all(&base);
}

fn bench_exif_jpeg() -> Vec<u8> {
    let date = b"2024:05:01 23:30:00\0";
    let offset = b"+09:00\0";
    let ifd0_off = 8u32;
    let exif_off = ifd0_off + 2 + 12 + 4;
    let exif_len = 2 + 2 * 12 + 4;
    let mut data_off = exif_off + exif_len;
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II*\0");
    tiff.extend_from_slice(&ifd0_off.to_le_bytes());
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x8769u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&exif_off.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    let mut data = Vec::new();
    for (tag, bytes) in [(0x9003u16, &date[..]), (0x9011u16, &offset[..])] {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&data_off.to_le_bytes());
        data.extend_from_slice(bytes);
        data_off += bytes.len() as u32;
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(&data);
    let mut app1 = Vec::new();
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    let mut out = vec![0xff, 0xd8, 0xff, 0xe1];
    out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&app1);
    out.extend_from_slice(&[0xff, 0xda, 0x00, 0x02, 0xff, 0xd9]);
    out
}

#[test]
#[ignore]
fn taken_backfill_bench() {
    use sha2::Digest;
    let n = env_n("BENCH_TAKEN_ITEMS", 50_000);
    let base = std::env::temp_dir().join(format!("gleanash-taken-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (dir, app) = (base.join("a"), base.join("app"));
    let s = Session::create(&dir, &app, "Bench", "pw").unwrap();
    let dk = s.data_key()[0];
    let jpg = bench_exif_jpeg();
    let mut c = Clock::new(s.store().device());
    let now = gleanash_store::now_ms();
    let t = Instant::now();
    for chunk in (0..n).collect::<Vec<_>>().chunks(500) {
        let mut ops = Vec::with_capacity(chunk.len());
        for &k in chunk {
            let id = item_id(k);
            let fk: Key = crypto::random();
            s.seal_original_from(&id, &fk, &mut &jpg[..]).unwrap();
            let ch = crypto::b64e(&sha2::Sha256::digest(k.to_le_bytes()));
            let file = FileInfo {
                ext: "jpg".into(),
                mime: "image/jpeg".into(),
                size: jpg.len() as u64,
                added: now as i64 - k as i64,
                fk: crypto::b64e(&fk),
                ch,
                ..Default::default()
            };
            let d = ItemDoc::new(&format!("picture {k}"), file, &mut c, now);
            ops.push(Op::Put { v: crypto::seal_record(&dk, kind::ITEM, &id, &serde_json::to_vec(&d).unwrap()), id, kind: kind::ITEM.into(), k: None });
        }
        s.store().commit(&ops).unwrap();
    }
    s.store().flush_now().unwrap();
    s.refresh();
    println!("taken back-fill bench: {n} items with sealed originals, no date recorded; setup (seal + commit) {:.1} s", t.elapsed().as_secs_f64());
    let mut batches = 0usize;
    let mut written = 0usize;
    let mut paused = Duration::ZERO;
    let t = Instant::now();
    loop {
        let b = Instant::now();
        let Some(n) = s.backfill_taken(crate::session::TAKEN_BATCH) else { break };
        batches += 1;
        written += n;
        let took = b.elapsed();
        paused += (took * 2).max(Duration::from_millis(200));
    }
    let elapsed = t.elapsed();
    println!(
        "taken back-fill: {written} records written in {batches} batches of {}: {:.2} s ({:.1} ms/item, {:.1} records/s); with the background pause (twice each batch, at least 200 ms) about {:.1} s",
        crate::session::TAKEN_BATCH,
        elapsed.as_secs_f64(),
        elapsed.as_secs_f64() * 1000.0 / written.max(1) as f64,
        written as f64 / elapsed.as_secs_f64().max(0.001),
        (elapsed + paused).as_secs_f64()
    );
    s.detach();
    drop(s);
    std::thread::sleep(Duration::from_millis(300));
    let _ = std::fs::remove_dir_all(&base);
}
