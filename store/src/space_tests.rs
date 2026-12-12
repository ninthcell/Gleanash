//! Out of space (VERIFY OBLIGATIONS W1–W5):
//! the virtual disk of `space.rs` fills during each kind of write.

use super::*;

fn tmp(name: &str) -> PathBuf {
    super::tests::tmp(&format!("space-{name}"))
}

fn opts() -> Options {
    Options { background: false, sync: false, ..Options::default() }
}

fn keys() -> KeyBundle {
    KeyBundle { salt: "c2FsdA==".into(), iter: 600_000, wrapped_dk: "d3JhcHBlZA==".into(), ..Default::default() }
}

fn put(id: &str, v: &str) -> Op {
    Op::Put { id: id.into(), kind: ITEM.into(), v: v.into(), k: None }
}

/// Lifts the limit when dropped (tests run in parallel, budgets are by folder).
struct Limit(PathBuf);
impl Limit {
    fn new(d: &Path, n: u64) -> Limit {
        space::limit(d, n);
        Limit(d.to_path_buf())
    }
    fn set(&self, n: u64) {
        space::limit(&self.0, n);
    }
}
impl Drop for Limit {
    fn drop(&mut self) {
        space::limit(&self.0, u64::MAX);
    }
}

fn new_store(name: &str) -> (PathBuf, PathBuf, Store) {
    let d = tmp(name);
    let app = tmp(&format!("{name}-app"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    (d, app, s)
}

fn ids(s: &Store) -> Vec<String> {
    s.with(|r| r.records().filter(|x| x.is_live()).map(|x| x.id.clone()).collect())
}

fn dir_bytes(d: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    fn walk(base: &Path, d: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else if e.file_name() != "lock" {
                out.insert(p.strip_prefix(base).unwrap().to_string_lossy().to_string(), std::fs::read(&p).unwrap());
            }
        }
    }
    walk(d, d, &mut out);
    out
}

// Before the fixes a commit whose journal
// write failed returned Ok and every later commit too, all only in memory;
// now the failing one is kept (unsaved, not exposed) and later ones are
// refused before they touch the replica.
#[test]
fn journal_full_keeps_one_change_and_refuses_the_next() {
    let (d, app, s) = new_store("j1");
    s.commit(&[put("aaaa1", "one")]).unwrap();
    s.flush_now().unwrap();
    let shown = s.hello().v;
    let l = Limit::new(&d, 10);
    s.commit(&[put("aaaa2", "two")]).unwrap(); // applied here, waits to be written
    assert!(s.unsaved());
    let f = s.full().expect("full");
    assert_eq!(f.what, "journal");
    assert!(s.status().full.is_some());
    assert!(s.flush_now().is_err());
    assert_eq!(s.hello().v, shown, "an unsaved change is never shown to peers");
    let before = ids(&s);
    let e = s.commit(&[put("aaaa3", "three")]).unwrap_err();
    assert!(e.is_full(), "{e}");
    assert_eq!(ids(&s), before, "a refused change is not applied");
    let mut p2 = Replica::new("lib1", "peer1");
    p2.put("pppp1", ITEM, "x", None).unwrap();
    let dl = p2.delta_for(&s.hello().v).unwrap();
    assert!(s.apply_delta(&dl).unwrap_err().is_full(), "receiving is refused too");
    // Space comes back: the waiting change is written, the next one goes through.
    l.set(u64::MAX);
    s.flush_now().unwrap();
    assert!(!s.unsaved());
    assert!(s.full().is_none());
    s.commit(&[put("aaaa3", "three")]).unwrap();
    s.apply_delta(&dl).unwrap();
    s.flush_now().unwrap();
    let want = ids(&s);
    drop(s);
    let s = Store::open(&d, &app, opts()).unwrap();
    assert_eq!(ids(&s), want);
}

#[test]
fn journal_full_then_crash_loses_only_the_unsaved_change() {
    let (d, app, s) = new_store("j2");
    s.commit(&[put("aaaa1", "one")]).unwrap();
    s.flush_now().unwrap();
    let dev = s.device();
    let l = Limit::new(&d, 30); // the unit is cut in the middle
    s.commit(&[put("aaaa2", "two")]).unwrap();
    s.crash();
    l.set(u64::MAX);
    let s = Store::open(&d, &app, opts()).unwrap();
    assert_eq!(ids(&s), vec!["aaaa1".to_string()]);
    assert_ne!(s.device(), dev, "not closed cleanly: a new id");
}

/// W1: whatever the budget, the reopened state is the state after some
/// prefix of the commits, and every commit that was flushed is in it.
#[test]
fn recovered_state_is_a_prefix_under_any_budget() {
    for budget in (0..4000).step_by(53) {
        let (d, app, s) = new_store(&format!("w1-{budget}"));
        let l = Limit::new(&d, budget);
        let mut states = vec![ids(&s)];
        let mut flushed = 0;
        for i in 0..24 {
            match s.commit(&[put(&format!("rec{i:02}"), &"v".repeat(40 + i * 7))]) {
                Ok(_) => states.push(ids(&s)),
                Err(e) => assert!(e.is_full(), "{e}"),
            }
            if i % 5 == 4 {
                if s.flush_now().is_ok() && !s.unsaved() {
                    flushed = states.len() - 1;
                }
                let _ = s.compact();
            }
        }
        s.crash();
        l.set(u64::MAX);
        let s = Store::open(&d, &app, opts()).unwrap();
        let got = ids(&s);
        let k = states.iter().position(|x| *x == got).unwrap_or_else(|| panic!("budget {budget}: {got:?} is no prefix"));
        assert!(k >= flushed, "budget {budget}: flushed {flushed}, recovered {k}");
        assert!(!d.join("library.json.tmp").exists() && !d.join("journal.jsonl.tmp").exists(), "budget {budget}: temp files left");
        drop(s);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }
}

#[test]
fn snapshot_without_space_leaves_nothing_behind() {
    let (d, app, s) = new_store("snap");
    for i in 0..50 {
        s.commit(&[put(&format!("bbbb{i}"), &"x".repeat(200))]).unwrap();
    }
    s.compact().unwrap(); // a .bak exists from now on
    for i in 50..60 {
        s.commit(&[put(&format!("bbbb{i}"), &"x".repeat(200))]).unwrap();
    }
    s.flush_now().unwrap();
    for budget in [0, 1000, 12_000] {
        let bak = std::fs::read(d.join("library.json.bak")).unwrap();
        let l = Limit::new(&d, budget);
        assert!(s.compact().is_err());
        drop(l);
        for f in ["library.json.tmp", "journal.jsonl.tmp", "library.json.bak.tmp"] {
            assert!(!d.join(f).exists(), "{f} left (budget {budget})");
        }
        let now = std::fs::read(d.join("library.json.bak")).unwrap();
        assert!(now == bak || serde_json::from_slice::<serde_json::Value>(&now).is_ok(), "a half .bak (budget {budget})");
    }
    let want = ids(&s);
    drop(s);
    let s = Store::open(&d, &app, opts()).unwrap();
    assert_eq!(ids(&s), want);
}

// Before the fix the next index line continued the torn one: "dddd2" was
// lost on reopen.
#[test]
fn torn_preview_index_line_is_cut_off() {
    let (d, app, s) = new_store("idx");
    for extra in [0u64, 3, 6, 20] {
        let id = format!("cc{extra}cc");
        let l = Limit::new(&d, 100 + extra);
        assert!(s.put_preview(&id, &[1u8; 100]).is_err());
        assert!(!s.has_blob(&id, BlobKind::Thumb));
        assert!(!s.space_ok());
        drop(l);
        let ok = format!("dd{extra}dd");
        s.put_preview(&ok, &[2u8; 50]).unwrap();
        assert!(s.space_ok(), "a successful write clears it");
    }
    drop(s);
    let s = Store::open(&d, &app, opts()).unwrap();
    for extra in [0u64, 3, 6, 20] {
        assert!(s.has_blob(&format!("dd{extra}dd"), BlobKind::Thumb));
        assert_eq!(s.read_blob(&format!("dd{extra}dd"), BlobKind::Thumb, 0, 1000).unwrap(), vec![2u8; 50]);
        assert!(!s.has_blob(&format!("cc{extra}cc"), BlobKind::Thumb));
    }
}

#[test]
fn open_on_a_full_disk_falls_back_to_read_only() {
    let (d, app, s) = new_store("ro");
    s.commit(&[put("eeee1", "one")]).unwrap();
    s.put_preview("eeee1", b"thumb").unwrap();
    s.put_original("eeee1", &mut &b"orig"[..]).unwrap();
    s.flush_now().unwrap();
    let want = (ids(&s), s.with(|r| r.digest()));
    s.crash(); // the next open must write a new id
    let l = Limit::new(&d, 0);
    space::limit(&app, 0);
    let e = Store::open(&d, &app, opts()).err().expect("cannot open for writing");
    assert!(e.is_full(), "{e}");
    let before = dir_bytes(&d);
    let r = Store::open_read_only(&d, opts()).unwrap();
    assert!(r.is_read_only() && r.status().read_only);
    assert_eq!((ids(&r), r.with(|x| x.digest())), want);
    assert_eq!(r.read_blob("eeee1", BlobKind::Original, 0, 100).unwrap(), b"orig");
    assert_eq!(r.read_blob("eeee1", BlobKind::Thumb, 0, 100).unwrap(), b"thumb");
    assert!(matches!(r.commit(&[put("eeee2", "two")]), Err(Error::ReadOnly)));
    assert!(r.put_preview("eeee2", b"x").is_err());
    assert!(r.sweep().is_err() && r.compact().is_err());
    r.flush_now().unwrap();
    r.shut().unwrap();
    drop(r);
    assert_eq!(dir_bytes(&d), before, "the read-only open wrote nothing");
    space::limit(&app, u64::MAX);
    drop(l);
    let s = Store::open(&d, &app, opts()).unwrap();
    assert_eq!(ids(&s), want.0);
}

#[test]
fn a_download_without_space_keeps_its_offset_and_pauses() {
    let (d, _app, s) = new_store("in");
    let mut inc = s.incoming("ffff1", BlobKind::Original).unwrap();
    inc.write(&[7u8; 3000]).unwrap();
    inc.checkpoint().unwrap();
    let l = Limit::new(&d, 1000);
    assert!(inc.write(&[8u8; 5000]).is_err());
    assert_eq!(inc.offset(), 3000);
    assert!(!s.space_ok(), "receiving pauses");
    assert_eq!(s.full().unwrap().what, "download");
    drop(inc);
    drop(l);
    assert!(s.space_ok(), "the drive has room again (above the margin)");
    let mut inc = s.incoming("ffff1", BlobKind::Original).unwrap();
    assert_eq!(inc.offset(), 3000);
    inc.write(&[9u8; 100]).unwrap();
    inc.finish().unwrap();
    let b = s.read_blob("ffff1", BlobKind::Original, 0, 10_000).unwrap();
    assert_eq!(b.len(), 3100);
    assert!(b[..3000].iter().all(|x| *x == 7) && b[3000..].iter().all(|x| *x == 9), "no torn piece in the middle");
}

#[test]
fn an_original_without_space_leaves_no_temp_file() {
    let (d, _app, s) = new_store("orig");
    let l = Limit::new(&d, 1000);
    assert!(s.put_original("gggg1", &mut &[9u8; 5000][..]).is_err());
    assert!(!s.has_blob("gggg1", BlobKind::Original));
    assert_eq!(std::fs::read_dir(d.join("tmp")).unwrap().count(), 0);
    assert_eq!(s.full().unwrap().what, "original");
    drop(l);
}

/// W4: a full disk deletes nothing (the sweep stops before removing).
#[test]
fn a_full_disk_never_deletes_files() {
    let d = tmp("sweep");
    let app = tmp("sweep-app");
    let s = Store::create(&d, &app, "lib1", &keys(), Options { grace_ms: 0, ..opts() }).unwrap();
    s.put_original("hhhh1", &mut &b"orig"[..]).unwrap();
    s.commit(&[put("hhhh1", "one")]).unwrap();
    s.commit(&[Op::Delete { id: "hhhh1".into() }]).unwrap();
    s.flush_now().unwrap();
    let l = Limit::new(&d, 0);
    assert!(s.sweep().is_err());
    assert!(original_path(&d, "hhhh1").exists());
    drop(l);
    assert_eq!(s.sweep().unwrap().blobs, vec!["hhhh1".to_string()], "with space the grace rule applies as before");
}

#[test]
fn a_failing_fsync_exposes_nothing() {
    let (d, app, s) = new_store("fsync");
    drop(s);
    let s = Store::open(&d, &app, Options { sync: true, ..opts() }).unwrap();
    s.commit(&[put("iiii1", "one")]).unwrap();
    s.flush_now().unwrap();
    let shown = s.hello().v;
    let l = Limit::new(&d, u64::MAX - 1);
    space::fail_fsync(&d, true);
    s.commit(&[put("iiii2", "two")]).unwrap();
    assert!(s.flush_now().is_err());
    assert_eq!(s.hello().v, shown);
    drop(l);
    s.flush_now().unwrap();
    assert_ne!(s.hello().v, shown);
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn the_os_reports_free_space_of_an_existing_and_a_not_yet_existing_folder() {
    let d = tmp("osfree");
    std::fs::create_dir_all(&d).unwrap();
    assert!(space::free_bytes(&d).unwrap() > 0);
    // A library folder that is not made yet: the nearest existing parent answers.
    assert!(space::free_bytes(&d.join("not").join("yet")).unwrap() > 0);
    let _ = std::fs::remove_dir_all(&d);
}
