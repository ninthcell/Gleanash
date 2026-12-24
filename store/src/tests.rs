//! Durability tests, carried over from the server and extended to the P2P
//! store: recreate the disk states a crash or power failure can leave and
//! check that the store comes back with a state it really had, never a mix,
//! that the durable mark (what peers may have seen) is never ahead of what
//! survives, and that the device marker rotates the id exactly when needed.
//! Records are opaque sealed strings to the store, so the tests use any text.

use super::*;
use gleanash_core::store::VAULT;
use std::io::Write as _;
use std::sync::atomic::AtomicU64;

pub(crate) fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gleanash-store-{name}-{}-{}", std::process::id(), new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Crash tests model the disk by file contents; no fsync needed.
fn fast() -> Options {
    Options { background: false, sync: false, ..Options::default() }
}

fn keys() -> KeyBundle {
    KeyBundle { salt: "c2FsdA==".into(), iter: 600_000, wrapped_dk: "d3JhcHBlZA==".into(), ..Default::default() }
}

fn put(id: &str, v: &str) -> Op {
    Op::Put { id: id.into(), kind: ITEM.into(), v: v.into(), k: None }
}

/// What must come back: vector, checksum, horizon.
type State3 = (VClock, String, VClock);

fn state(s: &Store) -> State3 {
    s.with(|r| (r.vector().clone(), r.digest(), r.horizon().clone()))
}

fn reset_dir(d: &Path, snapshot: &[u8], journal: &[u8]) {
    for f in ["journal.jsonl.tmp", "library.json.tmp", "library.json.bak"] {
        let _ = std::fs::remove_file(d.join(f));
    }
    std::fs::create_dir_all(d).unwrap();
    std::fs::write(d.join("library.json"), snapshot).unwrap();
    std::fs::write(d.join("journal.jsonl"), journal).unwrap();
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &p);
        } else {
            std::fs::copy(e.path(), p).unwrap();
        }
    }
}

/// A peer that has seen everything the store has shown.
fn peer_of(s: &Store, dev: &str) -> Replica {
    let mut p = Replica::new(s.lib_id(), dev);
    p.apply_delta(&s.delta_for(p.vector()).unwrap()).unwrap();
    p
}

/// A store with every kind of journal unit. Returns the states after each
/// unit (index = number of units applied).
fn build(dir: &Path, app: &Path) -> Vec<State3> {
    let s = Store::create(dir, app, "lib1", &keys(), fast()).unwrap();
    let mut states = vec![state(&s)];
    for k in 0..6 {
        s.commit(&[put(&format!("it{k:02}"), &format!("Y2lwaGVy{k}=="))]).unwrap();
        states.push(state(&s));
    }
    // A commit that touches six records: whole or not at all.
    let six: Vec<Op> = (0..6).map(|k| put(&format!("it{k:02}"), "c2l4IGF0IG9uY2U=")).collect();
    s.commit(&six).unwrap();
    states.push(state(&s));
    s.commit(&[Op::Put { id: "vault1".into(), kind: VAULT.into(), v: "cGFyYW1z".into(), k: None }, Op::Put { id: "it07".into(), kind: ITEM.into(), v: "bG9ja2Vk".into(), k: Some("vault1".into()) }]).unwrap();
    states.push(state(&s));
    // A remote delta: new records and a concurrent edit (siblings).
    let mut b = peer_of(&s, "peerb");
    b.put("it01", ITEM, "YiBlZGl0", None).unwrap();
    b.put("fromb1", "f", "Zm9sZGVy", None).unwrap();
    s.commit(&[put("it01", "YSBlZGl0")]).unwrap();
    states.push(state(&s));
    s.apply_delta(&b.delta_for(&s.with(|r| r.vector().clone())).unwrap()).unwrap();
    states.push(state(&s));
    s.commit(&[Op::Delete { id: "it04".into() }, Op::Delete { id: "it05".into() }]).unwrap();
    states.push(state(&s));
    s.rotate().unwrap();
    states.push(state(&s));
    s.commit(&[put("after-rotation", "eA==")]).unwrap();
    states.push(state(&s));
    // A full reconcile from a peer that deleted something and pruned its tomb.
    let mut c = peer_of(&s, "peerc");
    c.set_tomb_cap(0);
    c.delete("it02").unwrap();
    c.put("fromc1", ITEM, "Yw==", None).unwrap();
    let l = c.listing().unwrap();
    let f = c.fetch(&s.full_wants(&l)).unwrap();
    s.apply_full(&l, &f).unwrap();
    states.push(state(&s));
    assert!(s.with(|r| r.record("it02").map_or(true, |x| !x.is_live())));
    s.close().unwrap();
    states
}

/// Where the power-cut tests cut a journal (the four that try every byte of one). Every byte, unless `GLEANASH_CUT_STEP=N` is set
/// (only `tools/sweep fast` sets it): then both ends of the file, every line end (where a
/// unit can end) one byte before, at and after, and every N bytes. `cargo test` and `sweep full` leave it unset and see every byte.
fn cuts_to_try(journal: &[u8]) -> Vec<usize> {
    let n = journal.len();
    let step = match std::env::var("GLEANASH_CUT_STEP").ok().and_then(|v| v.parse::<usize>().ok()) {
        Some(s) if s > 0 => s,
        _ => return (0..=n).collect(),
    };
    let mut cuts: std::collections::BTreeSet<usize> = (0..=n).step_by(step).collect();
    cuts.extend([0, 1, n.saturating_sub(1), n]);
    for (i, b) in journal.iter().enumerate() {
        if *b == b'\n' {
            let end = i + 1;
            cuts.extend([end.saturating_sub(2), end - 1, end, end + 1]);
        }
    }
    cuts.into_iter().filter(|c| *c <= n).collect()
}

#[test]
fn power_cut_at_every_byte_of_the_journal() {
    let (src, app) = (tmp("src"), tmp("app"));
    let states = build(&src, &app);
    let snapshot = std::fs::read(src.join("library.json")).unwrap();
    let journal = std::fs::read(src.join("journal.jsonl")).unwrap();
    assert_eq!(disk::parse(&journal).units.len(), states.len() - 1);
    let d = tmp("cut");
    for cut in cuts_to_try(&journal) {
        reset_dir(&d, &snapshot, &journal[..cut]);
        let s = Store::open(&d, &app, fast()).unwrap();
        let got = state(&s);
        let k = disk::parse(&journal[..cut]).units.len();
        assert_eq!(got, states[k], "cut at byte {cut}: not the state after the last complete unit ({k})");
        assert!(s.rotated_on_open().is_some(), "a folder at another path takes a new device id");
        // A change after the restart must survive the next restart too.
        s.commit(&[put("later", "YWZ0ZXI=")]).unwrap();
        let want = state(&s);
        s.close().unwrap();
        let s2 = Store::open(&d, &app, fast()).unwrap();
        assert_eq!(state(&s2), want, "cut at byte {cut}: a later change was lost");
        assert!(s2.rotated_on_open().is_none(), "cut at byte {cut}: a normal restart must keep the device id");
    }
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

#[test]
fn power_cut_while_journaling_a_remote_delta_is_all_or_nothing() {
    let (src, app) = (tmp("delta"), tmp("delta-app"));
    let s = Store::create(&src, &app, "lib1", &keys(), fast()).unwrap();
    for k in 0..5 {
        s.commit(&[put(&format!("own{k:02}"), "b3du")]).unwrap();
    }
    let mut b = peer_of(&s, "peerb");
    for k in 0..20 {
        b.put(&format!("rem{k:02}"), ITEM, &"cmVtb3Rl".repeat(4), None).unwrap();
    }
    b.delete("own01").unwrap();
    b.put("own02", ITEM, "ZWRpdGVk", None).unwrap();
    s.flush_now().unwrap();
    let before = state(&s);
    let start = std::fs::metadata(src.join("journal.jsonl")).unwrap().len() as usize;
    let ap = s.apply_delta(&b.delta_for(&s.with(|r| r.vector().clone())).unwrap()).unwrap();
    assert_eq!(ap.changed.len(), 22);
    let after = state(&s);
    assert_ne!(before.0, after.0);
    let snapshot = std::fs::read(src.join("library.json")).unwrap();
    let journal = std::fs::read(src.join("journal.jsonl")).unwrap();
    s.close().unwrap();
    let d = tmp("delta-cut");
    for cut in cuts_to_try(&journal).into_iter().filter(|c| *c >= start) {
        reset_dir(&d, &snapshot, &journal[..cut]);
        let got = state(&Store::open(&d, &app, fast()).unwrap());
        let want = if cut == journal.len() { &after } else { &before };
        assert_eq!(&got, want, "cut at byte {cut} of {}: neither before nor after the delta (vector included)", journal.len());
    }
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

#[test]
fn process_killed_right_after_a_commit_loses_nothing() {
    let (d, app) = (tmp("kill"), tmp("kill-app"));
    let s = Store::create(&d, &app, "lib1", &keys(), Options::default()).unwrap();
    for k in 0..50 {
        s.commit(&[put(&format!("kill{k:02}"), "a2lsbA==")]).unwrap();
        let want = state(&s);
        // What a restart would read right now (the OS has every written byte).
        let c = tmp("kill-copy");
        for f in ["library.json", "journal.jsonl"] {
            std::fs::copy(d.join(f), c.join(f)).unwrap();
        }
        assert_eq!(state(&Store::open(&c, &app, fast()).unwrap()), want, "commit {k} not on disk the moment it returned");
        let _ = std::fs::remove_dir_all(&c);
    }
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

#[test]
fn crash_at_every_step_of_compaction() {
    let (src, app) = (tmp("compact"), tmp("compact-app"));
    let s = Store::create(&src, &app, "lib1", &keys(), fast()).unwrap();
    for k in 0..20 {
        s.commit(&[put(&format!("comp{k:02}"), "Y29tcGFjdA==")]).unwrap();
    }
    let old_snapshot = std::fs::read(src.join("library.json")).unwrap();
    let (snap, jlen) = s.inner.snapshot_parts().unwrap();
    for k in 0..5 {
        s.commit(&[put(&format!("comp{k:02}"), "ZWRpdGVk")]).unwrap();
    }
    s.commit(&[Op::Delete { id: "comp09".into() }]).unwrap();
    let full_journal = std::fs::read(src.join("journal.jsonl")).unwrap();
    let want = state(&s);
    let d = tmp("compact-cut");
    let check = |what: &str| {
        let got = state(&Store::open(&d, &app, fast()).unwrap());
        assert_eq!(got, want, "crash {what}");
    };
    reset_dir(&d, &old_snapshot, &full_journal);
    std::fs::write(d.join("library.json.tmp"), &snap[..snap.len() / 2]).unwrap();
    check("while writing the new snapshot");
    reset_dir(&d, &snap, &full_journal);
    check("after the snapshot rename, before the journal swap");
    s.inner.swap_journal(jlen, snap.len() as u64).unwrap();
    let new_journal = std::fs::read(src.join("journal.jsonl")).unwrap();
    reset_dir(&d, &snap, &full_journal);
    std::fs::write(d.join("journal.jsonl.tmp"), &new_journal[..new_journal.len() / 2]).unwrap();
    check("while writing the new journal");
    reset_dir(&d, &snap, &new_journal);
    check("after the journal swap");
    assert!(new_journal.len() < full_journal.len(), "the new journal only holds changes after the snapshot");
    // The real thing, and changes after it.
    s.compact().unwrap();
    s.commit(&[put("post", "cG9zdA==")]).unwrap();
    let want2 = state(&s);
    s.close().unwrap();
    assert_eq!(state(&Store::open(&src, &app, fast()).unwrap()), want2);
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// What peers may have seen of my dots (the durable mark) is never ahead of
/// what survives a power cut, wherever the journal is cut after the last
/// fsync; so a restart never needs a new device id.
#[test]
fn durable_mark_never_ahead_of_what_survives_a_cut() {
    let (d, app) = (tmp("mark"), tmp("mark-app"));
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    let dev = s.device();
    s.commit(&[put("aaaa", "YQ==")]).unwrap();
    s.commit(&[put("bbbb", "Yg==")]).unwrap();
    assert_eq!(s.hello().v.get(&dev), 0, "nothing shown before the flush");
    assert_eq!(s.hello().digest, None);
    s.flush_now().unwrap();
    let mark = s.with(|r| r.durable());
    assert_eq!(mark, 2);
    let synced = std::fs::metadata(d.join("journal.jsonl")).unwrap().len() as usize;
    s.commit(&[put("cccc", "Yw==")]).unwrap();
    s.commit(&[put("dddd", "ZA==")]).unwrap();
    assert_eq!(s.hello().v.get(&dev), mark);
    assert!(s.with(|r| r.delta_for(&VClock::new())).is_err(), "the core refuses to expose");
    let snapshot = std::fs::read(d.join("library.json")).unwrap();
    let journal = std::fs::read(d.join("journal.jsonl")).unwrap();
    let marker = disk::read_marker(&app, &disk::path_key(&d), "lib1").unwrap();
    assert_eq!((marker.device.as_str(), marker.counter), (dev.as_str(), mark));
    s.crash();
    for cut in synced..=journal.len() {
        reset_dir(&d, &snapshot, &journal[..cut]);
        disk::write_marker(&app, &marker, false).unwrap();
        let s = Store::open(&d, &app, fast()).unwrap();
        // Not closed cleanly: a new id (A9), but every dot peers may have seen is there.
        assert_eq!(s.rotated_on_open(), Some(dev.as_str()), "cut at {cut}: kept the id after an unclean stop");
        assert!(s.with(|r| r.vector().get(&dev)) >= mark, "cut at {cut}: lost a dot that peers may have seen");
        s.crash();
    }
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// iOS: an update of the app moves its container; the library in it keeps its name (and so its marker and device id).
#[test]
fn a_folder_in_the_apps_container_keeps_its_name_when_the_container_moves() {
    let base = tmp("container");
    let name = |home: &str| {
        let lib = base.join(home).join("Library").join("Gleanash").join("scrapbook");
        std::fs::create_dir_all(&lib).unwrap();
        disk::in_container(&std::fs::canonicalize(&lib).unwrap(), &base.join(home))
    };
    let first = name("AAAA-1111").expect("in the container");
    assert_eq!(first, Path::new("~").join("Library").join("Gleanash").join("scrapbook"));
    assert_eq!(name("BBBB-2222"), Some(first));
    // Elsewhere: no name of this kind, the whole path is used.
    assert_eq!(disk::in_container(&std::fs::canonicalize(&base).unwrap(), &base.join("AAAA-1111")), None);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn device_marker_rotates_copies_and_restores_only() {
    let (d, app) = (tmp("marker"), tmp("marker-app"));
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    let dev = s.device();
    s.commit(&[put("aaaa", "YQ==")]).unwrap();
    s.close().unwrap();
    // Normal restart: same id.
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (dev.clone(), None));
    s.commit(&[put("bbbb", "Yg==")]).unwrap();
    s.close().unwrap();
    let backup = tmp("marker-backup");
    copy_dir(&d, &backup);
    // Process killed after commits that were never fsynced: a new id (A9:
    // the folder may have been copied with that tail), nothing lost.
    let s = Store::open(&d, &app, fast()).unwrap();
    s.commit(&[put("cccc", "Yw==")]).unwrap();
    s.crash();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!(s.rotated_on_open(), Some(dev.as_str()), "kill without fsync");
    assert_eq!(s.with(|r| r.vector().get(&dev)), 3);
    let dev0 = dev;
    let dev = s.device();
    s.commit(&[put("dddd", "ZA==")]).unwrap();
    s.close().unwrap();
    // The folder copied elsewhere (other path, or another computer): new id;
    // the original keeps its id.
    let elsewhere = tmp("marker-copy");
    copy_dir(&d, &elsewhere);
    let c = Store::open(&elsewhere, &app, fast()).unwrap();
    assert_eq!(c.rotated_on_open(), Some(dev.as_str()));
    assert_ne!(c.device(), dev);
    drop(c);
    let elsewhere2 = tmp("marker-copy2");
    copy_dir(&d, &elsewhere2);
    let c2 = Store::open(&elsewhere2, &tmp("other-pc"), fast()).unwrap();
    assert!(c2.rotated_on_open().is_some(), "another computer has no marker");
    drop(c2);
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (dev.clone(), None));
    s.close().unwrap();
    // An older copy restored in place: new id.
    std::fs::remove_dir_all(&d).unwrap();
    copy_dir(&backup, &d);
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!(s.rotated_on_open(), Some(dev0.as_str()), "restored backup must rotate");
    let restored = s.device();
    s.close().unwrap();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (restored, None), "the rotation is remembered");
    drop(s);
    for x in [&d, &app, &backup, &elsewhere, &elsewhere2] {
        let _ = std::fs::remove_dir_all(x);
    }
}

/// Crash after the journal fsync, before the marker write: the new dots are
/// on disk but were never shown, and the restart keeps the id.
#[test]
fn crash_between_journal_fsync_and_marker_write() {
    let (d, app) = (tmp("between"), tmp("between-app"));
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    let dev = s.device();
    s.commit(&[put("aaaa", "YQ==")]).unwrap();
    s.flush_now().unwrap();
    s.commit(&[put("bbbb", "Yg==")]).unwrap();
    s.commit(&[put("cccc", "Yw==")]).unwrap();
    let (sdev, n, _) = s.inner.sync_journal().unwrap();
    assert_eq!((sdev.as_str(), n), (dev.as_str(), 3));
    assert_eq!(s.hello().v.get(&dev), 1, "not exposed before the marker");
    assert_eq!(disk::read_marker(&app, &disk::path_key(&d), "lib1").unwrap().counter, 1);
    s.crash();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.rotated_on_open(), s.with(|r| r.vector().get(&dev))), (Some(dev.as_str()), 3));
    assert_eq!(s.hello().v.get(&dev), 3, "durable after the restart");
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

#[test]
fn sync_between_two_stores_with_events_and_rotation() {
    let app = tmp("pair-app");
    let (da, db) = (tmp("pair-a"), tmp("pair-b"));
    let a = Store::create(&da, &app, "lib1", &keys(), fast()).unwrap();
    let b = Store::create(&db, &app, "lib1", &keys(), fast()).unwrap();
    let ev = b.subscribe();
    a.commit(&[put("aaaa", "YQ=="), put("bbbb", "Yg==")]).unwrap();
    // delta_for flushes by itself (peers waiting).
    let d = a.delta_for(&b.hello().v).unwrap();
    assert_eq!(a.hello().v.get(&a.device()), 2);
    b.apply_delta(&d).unwrap();
    assert_eq!(ev.try_recv().unwrap(), Event::Applied { ids: vec!["aaaa".into(), "bbbb".into()] });
    b.commit(&[Op::Delete { id: "aaaa".into() }]).unwrap();
    assert_eq!(ev.try_recv().unwrap(), Event::Committed { ids: vec!["aaaa".into()] });
    a.apply_delta(&b.delta_for(&a.hello().v).unwrap()).unwrap();
    assert!(matches!(ev.try_recv().unwrap(), Event::Durable { .. }));
    // A1: what a applied is not on its disk yet: its hello does not show it,
    // and no checksum (it would cover what is not shown).
    let bdev = b.device();
    assert_eq!((a.hello().v.get(&bdev), a.hello().digest), (0, None), "advertised before the flush");
    assert_eq!(a.with(|r| r.vector().get(&bdev)), 1);
    let aev = a.subscribe();
    a.flush_now().unwrap();
    assert!(matches!(aev.try_recv(), Ok(Event::Durable { .. })), "the flush reports the remote dots durable");
    let (ha, hb) = (a.hello(), b.hello());
    assert_eq!((&ha.v, &ha.digest), (&hb.v, &hb.digest));
    assert!(ha.digest.is_some());
    // Somebody wrote under b's id beyond its counter (a copy that escaped
    // the marker, e.g. app data restored too): b rotates on seeing it.
    let mut twin = b.with(|r| Replica::restore(&r.snapshot(), 100).unwrap());
    twin.put("twin", ITEM, "dHdpbg==", None).unwrap();
    let old = b.device();
    let ap = b.apply_delta(&twin.delta_for(&b.with(|r| r.vector().clone())).unwrap()).unwrap();
    assert!(ap.rotate);
    assert_ne!(b.device(), old);
    assert!(matches!(ev.try_iter().last(), Some(Event::Rotated { .. }) | Some(Event::Durable { .. })));
    b.commit(&[put("cccc", "Yw==")]).unwrap();
    a.apply_delta(&b.delta_for(&a.hello().v).unwrap()).unwrap();
    b.apply_delta(&a.delta_for(&b.hello().v).unwrap()).unwrap();
    a.flush_now().unwrap();
    b.flush_now().unwrap();
    assert_eq!(a.hello().digest, b.hello().digest);
    drop((a, b));
    for x in [&da, &db, &app] {
        let _ = std::fs::remove_dir_all(x);
    }
}

#[test]
fn blobs_offsets_resume_missing_and_deferred_deletion() {
    let (d, app) = (tmp("blobs"), tmp("blobs-app"));
    let clock = Arc::new(AtomicU64::new(now_ms()));
    let c2 = clock.clone();
    let grace = 30 * 24 * 3600 * 1000u64;
    let opts = Options { clock: Arc::new(move || c2.load(Ordering::SeqCst)), ..fast() };
    let s = Store::create(&d, &app, "lib1", &keys(), opts.clone()).unwrap();
    let data: Vec<u8> = (0..100_000u32).map(|i| (i * 31) as u8).collect();
    // Blobs first, then the record.
    assert_eq!(s.put_original("item0001", &mut &data[..]).unwrap(), data.len() as u64);
    s.put_preview("item0001", &data[..500]).unwrap();
    s.commit(&[put("item0001", "c2VhbGVk")]).unwrap();
    assert!(s.has_blob("item0001", BlobKind::Original) && s.has_blob("item0001", BlobKind::Thumb));
    assert_eq!(s.blob_len("item0001", BlobKind::Original), Some(data.len() as u64));
    assert_eq!(s.read_blob("item0001", BlobKind::Original, 0, 10).unwrap(), &data[..10]);
    assert_eq!(s.read_blob("item0001", BlobKind::Original, 99_995, 64).unwrap(), &data[99_995..]);
    assert!(s.read_blob("item0001", BlobKind::Original, 200_000, 64).unwrap().is_empty());
    assert_eq!(s.read_blob("item0001", BlobKind::Thumb, 100, 50).unwrap(), &data[100..150]);
    assert!(s.put_original("../etc", &mut &data[..1]).is_err());
    // Resumable receive, across a restart.
    let mut inc = s.incoming("item0002", BlobKind::Original).unwrap();
    inc.write(&data[..30_000]).unwrap();
    drop(inc);
    s.close().unwrap();
    let s = Store::open(&d, &app, opts.clone()).unwrap();
    let mut inc = s.incoming("item0002", BlobKind::Original).unwrap();
    assert_eq!(inc.offset(), 30_000);
    inc.write(&data[30_000..]).unwrap();
    inc.finish().unwrap();
    assert_eq!(s.read_blob("item0002", BlobKind::Original, 0, 1 << 20).unwrap(), data);
    let mut inc = s.incoming("item0002", BlobKind::Thumb).unwrap();
    inc.write(&data[..77]).unwrap();
    inc.finish().unwrap();
    assert_eq!(s.blob_len("item0002", BlobKind::Thumb), Some(77));
    s.commit(&[put("item0002", "c2VhbGVk"), put("item0003", "bm8gZmlsZXMgeWV0")]).unwrap();
    assert_eq!(s.missing_blobs(BlobKind::Original), ["item0003"]);
    // A blob uploaded for a record never committed, and two deletions, one
    // undone by a later edit within the grace period.
    s.put_original("orphan01", &mut &data[..10]).unwrap();
    s.commit(&[Op::Delete { id: "item0001".into() }, Op::Delete { id: "item0002".into() }]).unwrap();
    assert!(s.sweep().unwrap().blobs.is_empty(), "nothing goes at once");
    clock.fetch_add(grace / 2, Ordering::SeqCst);
    s.commit(&[put("item0002", "YmFjaw==")]).unwrap();
    assert!(s.sweep().unwrap().blobs.is_empty());
    s.close().unwrap();
    // Graves survive a restart; the pack keeps previews within the grace period.
    let s = Store::open(&d, &app, opts.clone()).unwrap();
    assert!(s.has_blob("item0001", BlobKind::Thumb));
    clock.fetch_add(grace / 2 + 1, Ordering::SeqCst);
    let mut gone = s.sweep().unwrap().blobs;
    gone.sort();
    assert_eq!(gone, ["item0001", "orphan01"]);
    assert!(!s.has_blob("item0001", BlobKind::Original) && !s.has_blob("item0001", BlobKind::Thumb));
    assert!(!original_path(&d, "item0001").exists());
    assert!(s.has_blob("item0002", BlobKind::Original), "revived within the grace period");
    // Abandoned downloads in tmp/ go after their own time limit.
    clock.store(now_ms(), Ordering::SeqCst);
    let mut inc = s.incoming("item0009", BlobKind::Original).unwrap();
    inc.write(b"part").unwrap();
    drop(inc);
    assert_eq!(s.sweep().unwrap().tmp_files, 0);
    clock.store(now_ms() + opts.tmp_ttl_ms + 60_000, Ordering::SeqCst);
    assert_eq!(s.sweep().unwrap().tmp_files, 2, "the part and its recorded length");
    s.close().unwrap();
    let s = Store::open(&d, &app, opts).unwrap();
    assert!(!s.has_blob("item0001", BlobKind::Thumb), "removal is durable");
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// What a cache lets go of first: the original not opened for the longest time. Storing one is its first use, and the order
/// is on the disk.
#[test]
fn originals_come_in_the_order_of_their_last_use() {
    let (d, app) = (tmp("used"), tmp("used-app"));
    let clock = Arc::new(AtomicU64::new(now_ms() + 60_000));
    let c2 = clock.clone();
    let opts = Options { clock: Arc::new(move || c2.load(Ordering::SeqCst)), ..fast() };
    let s = Store::create(&d, &app, "lib1", &keys(), opts.clone()).unwrap();
    assert!(s.originals_by_use().is_empty() && s.previews_len() == 0);
    for (id, n) in [("item0001", 10), ("item0002", 200), ("item0003", 3000)] {
        s.put_original(id, &mut &vec![7u8; n][..]).unwrap();
        s.put_preview(id, &vec![1u8; n / 10]).unwrap();
    }
    assert_eq!(s.previews_len(), 1 + 20 + 300);
    s.put_preview("item0001", &[1u8; 5]).unwrap();
    assert_eq!(s.previews_len(), 5 + 20 + 300, "a replaced preview counts once");

    let order = |s: &Store| s.originals_by_use().into_iter().map(|x| (x.id, x.len)).collect::<Vec<_>>();
    let of = |ids: &[(&str, u64)]| ids.iter().map(|(id, n)| (id.to_string(), *n)).collect::<Vec<_>>();
    for id in ["item0003", "item0001", "item0002"] {
        s.touch_original(id);
        clock.fetch_add(5_000, Ordering::SeqCst);
    }
    assert_eq!(order(&s), of(&[("item0003", 3000), ("item0001", 10), ("item0002", 200)]));
    let used: Vec<u64> = s.originals_by_use().iter().map(|x| x.used).collect();
    assert_eq!((used[1] - used[0], used[2] - used[1]), (5_000, 5_000));
    s.touch_original("item0003");
    s.touch_original("item0009");
    s.touch_original("../item0001");
    assert_eq!(order(&s), of(&[("item0001", 10), ("item0002", 200), ("item0003", 3000)]));
    s.drop_blob("item0002", BlobKind::Original).unwrap();
    s.close().unwrap();
    let s = Store::open(&d, &app, opts).unwrap();
    assert_eq!(order(&s), of(&[("item0001", 10), ("item0003", 3000)]));
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

#[test]
fn key_bundle_and_refusals() {
    let (d, app) = (tmp("keys"), tmp("keys-app"));
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    assert_eq!(s.keys().unwrap(), keys());
    let k2 = KeyBundle { wrapped_dk: "bmV3".into(), ..keys() };
    s.replace_keys(&k2).unwrap();
    assert_eq!(s.keys().unwrap(), k2);
    let bak: KeyBundle = serde_json::from_slice(&std::fs::read(d.join("keys.json.bak")).unwrap()).unwrap();
    assert_eq!(bak, keys());
    // Core refusals pass through and change nothing on disk.
    let len = std::fs::metadata(d.join("journal.jsonl")).unwrap().len();
    assert!(matches!(s.commit(&[Op::Put { id: "x".into(), kind: ITEM.into(), v: "v".into(), k: Some("nokey".into()) }]), Err(Error::Core(gleanash_core::Error::UnknownKey(_)))));
    assert_eq!(std::fs::metadata(d.join("journal.jsonl")).unwrap().len(), len);
    s.close().unwrap();
    assert!(Store::create(&d, &app, "lib1", &keys(), fast()).is_err(), "never over an existing library");
    assert!(matches!(Store::open(&tmp("empty"), &app, fast()), Err(Error::Io(_))));
    // A journal whose units do not follow the snapshot is refused, not guessed at.
    let mut j = std::fs::read(d.join("journal.jsonl")).unwrap();
    j.extend_from_slice(&disk::encode(99, &UnitRef::Rotate { dev: "zz" }));
    std::fs::write(d.join("journal.jsonl"), j).unwrap();
    assert!(matches!(Store::open(&d, &app, fast()), Err(Error::Damaged(_))));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// The by-value apply (P5, used by the sync engine) journals the same unit:
/// a power cut at any byte gives the state before or after, as above.
#[test]
fn power_cut_while_journaling_an_owned_remote_delta_is_all_or_nothing() {
    let (src, app) = (tmp("odelta"), tmp("odelta-app"));
    let s = Store::create(&src, &app, "lib1", &keys(), fast()).unwrap();
    for k in 0..5 {
        s.commit(&[put(&format!("own{k:02}"), "b3du")]).unwrap();
    }
    let mut b = peer_of(&s, "peerb");
    for k in 0..20 {
        b.put(&format!("rem{k:02}"), ITEM, &"cmVtb3Rl".repeat(4), None).unwrap();
    }
    b.delete("own01").unwrap();
    b.put("own02", ITEM, "ZWRpdGVk", None).unwrap();
    s.flush_now().unwrap();
    let before = state(&s);
    let start = std::fs::metadata(src.join("journal.jsonl")).unwrap().len() as usize;
    let d = b.delta_for(&s.with(|r| r.vector().clone())).unwrap();
    let mut twin = s.with(|r| r.clone());
    let want = twin.apply_delta(&d).unwrap();
    let ap = s.apply_delta_owned(d).unwrap();
    assert_eq!(ap, want);
    assert_eq!(ap.changed.len(), 22);
    let after = state(&s);
    assert_eq!(s.with(|r| (r.digest(), r.vector().clone())), (twin.digest(), twin.vector().clone()));
    let snapshot = std::fs::read(src.join("library.json")).unwrap();
    let journal = std::fs::read(src.join("journal.jsonl")).unwrap();
    s.close().unwrap();
    let d = tmp("odelta-cut");
    for cut in cuts_to_try(&journal).into_iter().filter(|c| *c >= start) {
        reset_dir(&d, &snapshot, &journal[..cut]);
        let got = state(&Store::open(&d, &app, fast()).unwrap());
        let want = if cut == journal.len() { &after } else { &before };
        assert_eq!(&got, want, "cut at byte {cut} of {}: neither before nor after the delta (vector included)", journal.len());
    }
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// The segment rule (docs/FILE_FORMAT.md §5): with segments checked as they
/// arrive, a power cut at any byte resumes from whole verified segments only
/// (0 or 33 + j·(S+16)), never from bytes that did not authenticate, also
/// when the part's tail was damaged after its fsync; a resumed part is
/// checked again and cut back to its verified prefix.
#[test]
fn power_cut_at_every_byte_resumes_only_from_verified_segments() {
    use gleanash_fileseal::{Header, PrefixVerifier, HEADER_LEN, TAG_LEN};
    let (d, app) = (tmp("seg"), tmp("seg-app"));
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    let fk = [9u8; 32];
    let aad = "gleanash:original:item0009";
    let seg = 1024usize;
    let t = seg + TAG_LEN;
    let plain: Vec<u8> = (0..2 * seg + 50).map(|i| (i * 7 + 1) as u8).collect();
    let sealed = gleanash_fileseal::seal_bytes_with(&fk, aad, Header::random(10), &plain);
    let part = d.join("tmp").join("in-original-item0009.part");
    // The verified prefix after `c` bytes: segments followed by one more byte.
    let verified_after = |c: usize| match c.saturating_sub(HEADER_LEN + 1) / t {
        _ if c <= HEADER_LEN => 0,
        0 => 0,
        j => (HEADER_LEN + j * t) as u64,
    };
    // What a host does when a download (re)starts with the key known.
    let resume = |inc: &mut Incoming| -> PrefixVerifier {
        let mut v = PrefixVerifier::new(&fk, aad);
        let mut good = 0;
        let n = inc.offset();
        let mut at = 0;
        let mut broke = false;
        while at < n {
            let mut b = vec![0u8; (n - at).min(700) as usize];
            inc.read_at(&mut b, at).unwrap();
            match v.feed(&b) {
                Ok(x) => good = x.unwrap(),
                Err(_) => {
                    broke = true;
                    break;
                }
            }
            at += b.len() as u64;
        }
        if !broke && n > 0 {
            if let Ok(x) = v.more_follows() {
                good = x.unwrap();
            }
        }
        if good < n {
            inc.truncate(good).unwrap();
            v = PrefixVerifier::new(&fk, aad);
            let mut b = vec![0u8; good as usize];
            inc.read_at(&mut b, 0).unwrap();
            v.feed(&b).unwrap();
            v.more_follows().unwrap();
        }
        inc.set_verified(v.durable());
        v
    };
    for cut in 0..sealed.len() {
        let mut inc = s.incoming("item0009", BlobKind::Original).unwrap();
        assert_eq!(inc.offset(), 0);
        let mut v = resume(&mut inc);
        for c in sealed[..cut].chunks(300) {
            inc.write(c).unwrap();
            inc.set_verified(v.feed(c).unwrap());
        }
        inc.checkpoint().unwrap(); // the last checkpoint before the cut
        std::mem::forget(inc);
        // Garbage after the cut, and the last byte on disk damaged too.
        let mut f = OpenOptions::new().write(true).open(&part).unwrap();
        if cut > 0 {
            f.seek(SeekFrom::Start(cut as u64 - 1)).unwrap();
            f.write_all(&[sealed[cut - 1] ^ 0x80]).unwrap();
        }
        f.write_all(&[0u8; 333]).unwrap();
        drop(f);
        let mut inc = s.incoming("item0009", BlobKind::Original).unwrap();
        let at = inc.offset();
        assert_eq!(at, verified_after(cut), "cut {cut}: resumes at whole verified segments");
        assert!(at == 0 || (at as usize - HEADER_LEN) % t == 0);
        assert_eq!(&std::fs::read(&part).unwrap()[..], &sealed[..at as usize], "cut {cut}: nothing unverified kept");
        let mut v = resume(&mut inc);
        assert_eq!(inc.offset(), at);
        inc.write(&sealed[at as usize..]).unwrap();
        inc.set_verified(v.feed(&sealed[at as usize..]).unwrap());
        let ok = inc.finish_if(|f, n| gleanash_fileseal::verify(f, &fk, aad).map(|p| p == plain.len() as u64 && n == sealed.len() as u64).unwrap_or(false)).unwrap();
        assert!(ok, "cut {cut}: complete and opens");
        assert_eq!(s.read_blob("item0009", BlobKind::Original, 0, sealed.len()).unwrap(), sealed);
        s.drop_blob("item0009", BlobKind::Original).unwrap();
    }
    // Damage at rest inside the verified prefix of a part: the resume check
    // cuts back to the segment before it.
    let mut inc = s.incoming("item0009", BlobKind::Original).unwrap();
    let mut v = resume(&mut inc);
    inc.write(&sealed[..HEADER_LEN + 2 * t + 1]).unwrap();
    inc.set_verified(v.feed(&sealed[..HEADER_LEN + 2 * t + 1]).unwrap());
    drop(inc);
    let mut f = OpenOptions::new().write(true).open(&part).unwrap();
    f.seek(SeekFrom::Start((HEADER_LEN + t + 10) as u64)).unwrap();
    f.write_all(&[0xff]).unwrap();
    drop(f);
    let mut inc = s.incoming("item0009", BlobKind::Original).unwrap();
    assert_eq!(inc.offset(), (HEADER_LEN + 2 * t) as u64);
    resume(&mut inc);
    assert_eq!(inc.offset(), (HEADER_LEN + t) as u64, "cut back to the last segment that opens");
    inc.abort();
    s.close().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// A download interrupted by a power cut resumes only from bytes known to be
/// on disk. A cut can leave the part file longer than what was fsynced, with
/// a damaged tail (zeros, stale data); the recorded length (written after an
/// fsync) is the resume offset, the tail is cut off at open, and a torn or
/// missing record means starting over. Every cut point of a 3.5 MiB download.
#[test]
fn power_cut_during_a_download_resumes_only_from_durable_bytes() {
    let (d, app) = (tmp("part"), tmp("part-app"));
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    let data: Vec<u8> = (0..(3 * PART_CHECKPOINT + PART_CHECKPOINT / 2) as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let part = d.join("tmp").join("in-original-item0007.part");
    let lenf = d.join("tmp").join("in-original-item0007.len");
    for cut in (0..data.len()).step_by(64 * 1024 + 4099).chain([data.len() - 1]) {
        // A process killed mid-download: no drop, nothing after the last
        // checkpoint was fsynced.
        let mut inc = s.incoming("item0007", BlobKind::Original).unwrap();
        assert_eq!(inc.offset(), 0, "cut {cut}: a fresh download");
        for c in data[..cut].chunks(64 * 1024) {
            inc.write(c).unwrap();
        }
        std::mem::forget(inc);
        let durable = read_part_len(&lenf).unwrap();
        assert!(durable <= cut as u64 && cut as u64 - durable < PART_CHECKPOINT, "cut {cut}: recorded {durable}");
        assert_eq!(durable % PART_CHECKPOINT, 0);
        // The power cut: what was not fsynced comes back as garbage, and the
        // file may even be longer than what was written.
        let mut f = OpenOptions::new().write(true).open(&part).unwrap();
        f.seek(SeekFrom::Start(durable)).unwrap();
        f.write_all(&vec![0u8; cut - durable as usize + 777]).unwrap();
        drop(f);
        let mut inc = s.incoming("item0007", BlobKind::Original).unwrap();
        assert_eq!(inc.offset(), durable, "cut {cut}: resumes at the durable length");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), durable, "cut {cut}: the damaged tail is cut off");
        inc.write(&data[durable as usize..]).unwrap();
        assert!(inc.finish_if(|f, n| { let mut b = vec![0u8; n as usize]; crate::pack::read_at(f, &mut b, 0).unwrap(); b == data }).unwrap(), "cut {cut}: complete and intact");
        assert_eq!(s.read_blob("item0007", BlobKind::Original, 0, data.len()).unwrap(), data);
        assert!(!part.exists() && !lenf.exists());
        s.drop_blob("item0007", BlobKind::Original).unwrap();
    }
    // A torn length record, a record beyond the file, a part from before
    // records existed: start over.
    for bad in ["12", "1048576 0", "999999999 3b9ac9ff9e3779b9", ""] {
        let mut inc = s.incoming("item0008", BlobKind::Original).unwrap();
        inc.write(&data[..300_000]).unwrap();
        std::mem::forget(inc);
        std::fs::write(d.join("tmp").join("in-original-item0008.len"), bad).unwrap();
        let inc = s.incoming("item0008", BlobKind::Original).unwrap();
        assert_eq!(inc.offset(), 0, "record {bad:?}");
        inc.abort();
    }
    let mut inc = s.incoming("item0008", BlobKind::Original).unwrap();
    inc.write(&data[..300_000]).unwrap();
    drop(inc); // put down cleanly: everything written is the offset
    assert_eq!(s.incoming("item0008", BlobKind::Original).unwrap().offset(), 300_000);
    // A complete download that does not pass its check is not kept.
    let mut inc = s.incoming("item0008", BlobKind::Original).unwrap();
    inc.write(&data[300_000..400_000]).unwrap();
    assert!(!inc.finish_if(|_, _| false).unwrap());
    assert!(!s.has_blob("item0008", BlobKind::Original));
    assert_eq!(s.incoming("item0008", BlobKind::Original).unwrap().offset(), 0, "dropped, not resumable");
    s.close().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// Own-edit log (§13.4) and key epochs: a logged commit's entries are in the
/// log after a restart iff the commit is, at every byte of the journal, and
/// across a compaction; an epoch move survives with its cuts and its ids.
#[test]
fn own_edit_log_and_epoch_survive_a_cut_at_every_byte() {
    use gleanash_core::member::carry::EditOp;
    let (src, app) = (tmp("log"), tmp("log-app"));
    let s = Store::create(&src, &app, "lib1", &keys(), fast()).unwrap();
    let doc = |name: &str, stamp: &str| format!(r#"{{"name":"{name}","ext":"jpg","_h":{{"name":"{stamp}"}}}}"#);
    let logged = |s: &Store, id: &str, name: &str, stamp: &str| {
        let before = s.with(|r| r.record(id).filter(|r| r.is_live()).map(|_| doc("old", "0000000000000000a")));
        s.commit_logged(|_| Ok::<_, ()>(vec![(put(id, &format!("sealed {name}")), Plain { before: before.clone(), after: Some(doc(name, stamp)), instead: None })])).unwrap().unwrap();
    };
    logged(&s, "it01", "one", "1000000000000000a");
    s.commit(&[put("plain", "eA==")]).unwrap(); // not logged (a re-seal, say)
    logged(&s, "it01", "two", "2000000000000000a");
    logged(&s, "it02", "three", "3000000000000000a");
    s.commit_logged(|_| Ok::<_, ()>(vec![(Op::Delete { id: "it02".into() }, Plain::default())])).unwrap().unwrap();
    let cut0 = s.with(|r| r.vector().clone());
    let f1 = gleanash_core::epoch_fp("e1");
    let dev = s.set_epoch(1, [(1, f1.clone())].into_iter().collect(), [(0, cut0.clone())].into_iter().collect()).unwrap();
    assert_eq!(gleanash_core::id_label(&dev), (1, f1.as_str()), "an id of the new epoch");
    logged(&s, "it03", "four", "4000000000000000a");
    let full = s.log();
    assert!(full.iter().any(|e| matches!(&e.op, EditOp::Delete { seen, .. } if !seen.is_empty())));
    s.close().unwrap();
    let snapshot = std::fs::read(src.join("library.json")).unwrap();
    let journal = std::fs::read(src.join("journal.jsonl")).unwrap();
    let d = tmp("log-cut");
    for cut in cuts_to_try(&journal) {
        reset_dir(&d, &snapshot, &journal[..cut]);
        let s = Store::open(&d, &app, fast()).unwrap();
        let (e, cuts) = s.epoch();
        let log = s.log();
        // Every logged entry's dot was committed here, and every logged
        // commit that survived has its entries.
        let v = s.with(|r| r.vector().clone());
        assert!(log.iter().all(|x| v.covers(&x.dot)), "cut at byte {cut}: an entry whose commit is gone");
        let want: Vec<_> = full.iter().filter(|x| v.covers(&x.dot)).cloned().collect();
        assert_eq!(log, want, "cut at byte {cut}: entries of a surviving commit are missing");
        if e == 1 {
            assert_eq!(cuts.get(&0), Some(&cut0));
            assert_eq!(gleanash_core::id_label(&s.device()), (1, f1.as_str()), "cut at byte {cut}: the device id is of epoch 1");
            assert_eq!(s.label(), (1, f1.clone()));
            s.commit(&[put("later", "eA==")]).unwrap();
            assert_eq!(s.with(|r| (r.record("later").unwrap().vers[0].e, r.record("later").unwrap().vers[0].ef.clone())), (1, f1.clone()));
        }
        s.close().unwrap();
    }
    // Compaction keeps the log and the epoch.
    reset_dir(&d, &snapshot, &journal);
    let s = Store::open(&d, &app, fast()).unwrap();
    s.compact().unwrap();
    s.close().unwrap();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!(s.log(), full);
    assert_eq!(s.epoch().0, 1);
    s.close().unwrap();
    // A store started in an epoch (a follower) carries the log over.
    let f = tmp("log-follow");
    let s = Store::create_in(&f, &app, "lib1", &keys(), fast(), Start { epoch: 2, cuts: [(0, cut0.clone()), (1, VClock::new())].into_iter().collect(), fps: [(1, f1.clone()), (2, gleanash_core::epoch_fp("e2"))].into_iter().collect(), log: full.clone() }).unwrap();
    assert_eq!((gleanash_core::id_label(&s.device()), s.epoch().0, s.log()), ((2, gleanash_core::epoch_fp("e2").as_str()), 2, full.clone()));
    s.close().unwrap();
    for p in [&src, &d, &f, &app] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// VERIFY_FINDINGS G4: a store of epoch 1 written before labels carried
/// fingerprints (number-only `e`, ids `<base>01`) is upgraded once by
/// `set_epoch` with its path's fingerprints: versions relabelled (checksum
/// recomputed), deletes under ids without a fingerprint dropped, a new id
/// with one; the journal unit gives the same state on every open, at every
/// cut of it, and after a compaction.
#[test]
fn a_store_from_before_fingerprints_is_upgraded_once() {
    let (src, app) = (tmp("fp-up"), tmp("fp-up-app"));
    let s = Store::create(&src, &app, "lib1", &keys(), fast()).unwrap();
    s.commit(&[put("a", "eA==")]).unwrap();
    let cut0 = s.with(|r| r.vector().clone());
    let cuts: BTreeMap<u32, VClock> = [(0, cut0.clone())].into_iter().collect();
    // The old way: epoch 1 without fingerprints.
    s.set_epoch(1, BTreeMap::new(), cuts.clone()).unwrap();
    assert_eq!(gleanash_core::id_label(&s.device()), (1, ""));
    s.commit(&[put("b", "eQ=="), put("c", "eg==")]).unwrap();
    s.commit(&[Op::Delete { id: "c".into() }]).unwrap();
    s.close().unwrap();
    let s = Store::open(&src, &app, fast()).unwrap();
    assert!(s.needs_fps());
    let f1 = gleanash_core::epoch_fp("e1");
    let fps: BTreeMap<u32, String> = [(1, f1.clone())].into_iter().collect();
    let dev = s.set_epoch(1, fps.clone(), cuts.clone()).unwrap();
    assert!(!s.needs_fps());
    assert_eq!(gleanash_core::id_label(&dev), (1, f1.as_str()));
    let state = |s: &Store| s.with(|r| (r.digest(), r.recompute_digest().hex(), r.record("b").map(|x| x.vers[0].ef.clone()), r.record("a").map(|x| x.vers[0].ef.clone()), r.tomb_count()));
    let up = state(&s);
    assert_eq!(up.0, up.1, "checksum follows the relabelling");
    assert_eq!((up.2.as_deref(), up.3.as_deref(), up.4), (Some(f1.as_str()), Some(""), 0), "epoch 1 relabelled, epoch 0 as it was, the old-id tomb dropped");
    s.commit(&[put("d", "ew==")]).unwrap();
    s.close().unwrap();
    let snapshot = std::fs::read(src.join("library.json")).unwrap();
    let journal = std::fs::read(src.join("journal.jsonl")).unwrap();
    let d = tmp("fp-up-cut");
    for cut in cuts_to_try(&journal) {
        reset_dir(&d, &snapshot, &journal[..cut]);
        let s = Store::open(&d, &app, fast()).unwrap();
        if s.label() == (1, f1.clone()) {
            let now = state(&s);
            assert_eq!((now.0 == now.1, now.2, now.3, now.4), (true, Some(f1.clone()), Some(String::new()), 0), "cut at byte {cut}");
            assert_eq!(s.label(), (1, f1.clone()), "cut at byte {cut}");
            s.commit(&[put("e", "eA==")]).unwrap();
        }
        s.close().unwrap();
    }
    reset_dir(&d, &snapshot, &journal);
    let s = Store::open(&d, &app, fast()).unwrap();
    s.compact().unwrap();
    s.close().unwrap();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.label(), s.with(|r| r.record("d").map(|x| x.vers[0].ef.clone()))), ((1, f1.clone()), Some(f1.clone())));
    s.close().unwrap();
    for p in [&src, &d, &app] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// A9 (Identity.lean `cleanRule`): the marker says "closed cleanly" only after
/// a clean close; the open that keeps the id clears it durably before
/// anything is written; a kill, or a shared store shut while other threads
/// hold it, follows the same rule.
#[test]
fn clean_marker_rule() {
    let (d, app) = (tmp("clean"), tmp("clean-app"));
    let mk = || disk::read_marker(&app, &disk::path_key(&d), "lib1").unwrap();
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    let dev = s.device();
    assert!(!mk().clean, "open: cleared at once");
    s.commit(&[put("aaaa", "YQ==")]).unwrap();
    s.close().unwrap();
    assert_eq!((mk().device.as_str(), mk().counter, mk().clean), (dev.as_str(), 1, true));
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (dev.clone(), None), "clean close: same id");
    assert!(!mk().clean, "the open that keeps the id clears the mark");
    s.flush_now().unwrap();
    assert!(!mk().clean, "flushes never write a clean mark");
    s.crash();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!(s.rotated_on_open(), Some(dev.as_str()), "a kill: a new id");
    let dev2 = s.device();
    assert_ne!(dev2, dev);
    // A shared store (the app's exit): shut refuses later writes.
    let s = Arc::new(s);
    s.commit(&[put("bbbb", "Yg==")]).unwrap();
    s.shut().unwrap();
    assert!(s.is_shut() && mk().clean && mk().counter == 1);
    assert!(s.commit(&[put("cccc", "Yw==")]).is_err(), "no write after the clean mark");
    let mut b = Replica::new("lib1", "peerb");
    b.put("rem1", ITEM, "cg==", None).unwrap();
    assert!(s.apply_delta(&b.delta_for(&VClock::new()).unwrap()).is_err());
    drop(s);
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (dev2, None));
    // A marker from before the field (no `clean`) reads as not clean.
    s.close().unwrap();
    let path = disk::marker_dir(&app).join(std::fs::read_dir(disk::marker_dir(&app)).unwrap().flatten().next().unwrap().file_name());
    let mut old: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(old.as_object_mut().unwrap().remove("clean"), Some(true.into()));
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert!(s.rotated_on_open().is_some(), "an old marker: one rotation");
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// A store put down without being closed (an app in the background): the marker says "closed cleanly" while
/// nothing changes, so an end the system gives it keeps the id. The first change, its own or received,
/// takes the mark back durably before it is written, and is refused when that cannot be done.
#[test]
fn a_resting_store_keeps_its_id_until_something_changes() {
    let (d, app) = (tmp("rest"), tmp("rest-app"));
    let mk = || disk::read_marker(&app, &disk::path_key(&d), "lib1").unwrap();
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    let dev = s.device();
    s.commit(&[put("aaaa", "YQ==")]).unwrap();
    assert!(!s.is_resting());
    s.rest().unwrap();
    assert_eq!((mk().device.as_str(), mk().counter, mk().clean), (dev.as_str(), 1, true), "what was committed is durable and marked");
    assert!(s.is_resting());
    // Reading, showing, flushing and compacting change nothing.
    assert_eq!(s.hello().v.get(&dev), 1);
    s.delta_for(&VClock::new()).unwrap();
    s.flush_now().unwrap();
    s.compact().unwrap();
    s.rest().unwrap();
    assert!(s.is_resting() && mk().clean);
    s.crash();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (dev.clone(), None), "ended while it rested: same id");
    assert!(!mk().clean);
    // A commit after it: a kill leads to a new id again.
    s.rest().unwrap();
    s.commit(&[put("bbbb", "Yg==")]).unwrap();
    assert!(!s.is_resting() && !mk().clean, "taken back with the change");
    s.crash();
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!(s.rotated_on_open(), Some(dev.as_str()));
    let dev2 = s.device();
    // The same for what a peer sends.
    s.rest().unwrap();
    let mut b = Replica::new("lib1", "peerb");
    b.put("rem1", ITEM, "cg==", None).unwrap();
    s.apply_delta(&b.delta_for(&VClock::new()).unwrap()).unwrap();
    assert!(!s.is_resting() && !mk().clean);
    // Put down once more, then closed as the app ends: still clean.
    s.rest().unwrap();
    assert!(mk().clean);
    s.shut().unwrap();
    assert!(s.commit(&[put("cccc", "Yw==")]).is_err());
    assert!(mk().clean, "a refused write takes nothing back");
    s.rest().unwrap();
    drop(s);
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (dev2.clone(), None));
    // The mark cannot be taken back (here: its folder is gone and a file is in its place): no change.
    s.rest().unwrap();
    let (devices, aside) = (disk::marker_dir(&app), app.join("aside"));
    std::fs::rename(&devices, &aside).unwrap();
    std::fs::write(&devices, b"in the way").unwrap();
    assert!(s.commit(&[put("dddd", "ZA==")]).is_err(), "refused");
    assert!(s.with(|r| r.record("dddd").is_none()) && s.is_resting(), "nothing of it was applied");
    std::fs::remove_file(&devices).unwrap();
    std::fs::rename(&aside, &devices).unwrap();
    assert!(mk().clean);
    s.commit(&[put("dddd", "ZA==")]).unwrap();
    assert!(!mk().clean);
    s.close().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// A store at rest while other threads go on changing it: each change took the mark back first, so what
/// is on the disk with a clean mark is always everything that was written.
#[test]
fn a_store_put_down_among_changes_is_marked_clean_only_when_whole() {
    let (d, app) = (tmp("rest-race"), tmp("rest-race-app"));
    let s = Arc::new(Store::create(&d, &app, "lib1", &keys(), fast()).unwrap());
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let calm = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let threads: Vec<_> = (0..3)
        .map(|t| {
            let (s, stop, calm) = (s.clone(), stop.clone(), calm.clone());
            std::thread::spawn(move || {
                let mut n = 0;
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    if !calm.load(std::sync::atomic::Ordering::SeqCst) {
                        s.commit(&[put(&format!("t{t}x{n:04}"), "YQ==")]).unwrap();
                        n += 1;
                    }
                    std::thread::sleep(std::time::Duration::from_micros(300));
                }
            })
        })
        .collect();
    let mut rested = 0;
    for i in 0..200 {
        // Every fourth time the changes pause (the one being made still comes in): where they are quick enough, a rest
        // among them finds no gap.
        calm.store(i % 4 == 0, std::sync::atomic::Ordering::SeqCst);
        if s.rest().is_ok() {
            rested += 1;
        }
        // Read under the store's lock, so no change is half way.
        s.with(|r| {
            let m = disk::read_marker(&app, &disk::path_key(&d), "lib1").unwrap();
            if m.clean {
                assert_eq!((m.device.as_str(), m.counter), (r.device(), r.counter()), "clean, but not whole");
            }
        });
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    for t in threads {
        t.join().unwrap();
    }
    assert!(rested > 0);
    s.shut().unwrap();
    drop(s);
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!(s.rotated_on_open(), None);
    s.close().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// Where the platform keeps a computer value in the marker, a marker of
/// another computer (a migrated user folder) is no marker: the id changes. The same value keeps it; a
/// value that cannot be read counts as different; where the platform keeps none (`host: None`, Windows)
/// the marker carries no field and nothing is checked.
#[test]
fn marker_host_value_rule() {
    let (d, app) = (tmp("host"), tmp("host-app"));
    let on = |v: Option<&'static str>| Options { host: Some(Arc::new(move |lib: &str| v.map(|v| format!("{v}/{lib}")))), ..fast() };
    let mk = || disk::read_marker(&app, &disk::path_key(&d), "lib1").unwrap();
    let s = Store::create(&d, &app, "lib1", &keys(), on(Some("mac-a"))).unwrap();
    let dev = s.device();
    assert_eq!(s.rotated_on_open(), None, "create then open on the same computer: same id");
    assert_eq!(mk().host, "mac-a/lib1");
    s.commit(&[put("aaaa", "YQ==")]).unwrap();
    s.flush_now().unwrap();
    assert_eq!(mk().host, "mac-a/lib1", "flushes keep the value");
    s.close().unwrap();
    assert_eq!(mk().host, "mac-a/lib1", "a clean close keeps it");
    // Same computer: kept.
    let s = Store::open(&d, &app, on(Some("mac-a"))).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (dev.clone(), None));
    s.close().unwrap();
    // Another computer: the marker is clean, the counter fits, only the value differs.
    let s = Store::open(&d, &app, on(Some("mac-b"))).unwrap();
    assert_eq!(s.rotated_on_open(), Some(dev.as_str()), "another computer: a new id");
    let dev2 = s.device();
    assert_ne!(dev2, dev);
    assert_eq!(mk().host, "mac-b/lib1", "the marker is now this computer's");
    s.close().unwrap();
    // Not readable: different, every time (the safe side), and nothing is written for it.
    let s = Store::open(&d, &app, on(None)).unwrap();
    assert_eq!(s.rotated_on_open(), Some(dev2.as_str()), "unreadable: a new id");
    let dev3 = s.device();
    assert_eq!(mk().host, "");
    s.close().unwrap();
    let s = Store::open(&d, &app, on(None)).unwrap();
    assert!(s.rotated_on_open().is_some(), "unreadable again: again");
    s.close().unwrap();
    // A marker without the value (written before this existed) under a platform that keeps one: one rotation.
    let s = Store::open(&d, &app, on(Some("mac-b"))).unwrap();
    assert!(s.rotated_on_open().is_some());
    let dev4 = s.device();
    s.close().unwrap();
    let s = Store::open(&d, &app, on(Some("mac-b"))).unwrap();
    assert_eq!((s.device(), s.rotated_on_open()), (dev4, None));
    s.close().unwrap();
    // No value kept on this platform: nothing is checked and the file gets no field (Windows's format).
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!(s.rotated_on_open(), None, "a marker with a value, opened where none is kept: ignored");
    s.close().unwrap();
    assert_eq!(mk().host, "");
    let raw = std::fs::read_to_string(disk::marker_dir(&app).join(std::fs::read_dir(disk::marker_dir(&app)).unwrap().flatten().next().unwrap().file_name())).unwrap();
    assert!(!raw.contains("\"host\""), "{raw}");
    let s = Store::open(&d, &app, fast()).unwrap();
    assert_eq!(s.rotated_on_open(), None);
    s.close().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// D7: a garbled (not just torn) unfsynced tail, with whole units after the
/// damage, is cut off at the first break like a torn one; the folder opens
/// with the units before it, and later writes survive a restart.
#[test]
fn garbled_journal_tail_is_cut_off() {
    let (src, app) = (tmp("garble"), tmp("garble-app"));
    let states = build(&src, &app);
    let snapshot = std::fs::read(src.join("library.json")).unwrap();
    let journal = std::fs::read(src.join("journal.jsonl")).unwrap();
    let ends: Vec<usize> = journal.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1).collect();
    let d = tmp("garble-cut");
    // Zero out a line (or a run of lines) in turn, keeping what follows.
    for (k, w) in [(0usize, 1usize), (3, 1), (6, 3), (9, 1), (12, 2)] {
        let a = if k == 0 { 0 } else { ends[k - 1] };
        let b = ends[(k + w - 1).min(ends.len() - 1)] - 1;
        let mut j = journal.clone();
        for x in &mut j[a..b] {
            *x = 0;
        }
        reset_dir(&d, &snapshot, &j);
        let s = Store::open(&d, &app, fast()).unwrap_or_else(|e| panic!("line {k}: refused to open: {e}"));
        let units = k / 2; // two lines per unit: the units before the damage
        assert_eq!(state(&s), states[units], "line {k}: not the state before the damaged unit");
        let kept = if units == 0 { 0 } else { ends[units * 2 - 1] };
        let now = std::fs::read(d.join("journal.jsonl")).unwrap();
        assert_eq!(&now[..kept], &journal[..kept]);
        let p = disk::parse(&now[kept..]);
        assert!(p.valid_end == now.len() - kept && p.units.iter().all(|u| matches!(u.1, disk::Unit::Rotate { .. })), "line {k}: the damaged tail is cut (only the rotation follows)");
        s.commit(&[put("after", "YWZ0ZXI=")]).unwrap();
        let want = state(&s);
        s.close().unwrap();
        assert_eq!(state(&Store::open(&d, &app, fast()).unwrap()), want, "line {k}: a later change was lost");
    }
    for p in [&src, &d, &app] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// D8: one process per library folder; the second opener gets `InUse`, and
/// the folder opens again once the first has let go (killed or closed).
#[test]
fn second_opener_is_refused() {
    let (d, app, app2) = (tmp("busy"), tmp("busy-app"), tmp("busy-app2"));
    let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
    assert!(matches!(Store::open(&d, &app2, fast()), Err(Error::InUse)), "another profile");
    assert!(matches!(Store::open(&d, &app, fast()), Err(Error::InUse)), "the same profile");
    assert!(Error::InUse.to_string().contains("already open"));
    s.crash();
    let s = Store::open(&d, &app2, fast()).unwrap();
    s.close().unwrap();
    drop(Store::open(&d, &app, fast()).unwrap());
    for p in [&d, &app, &app2] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// A10 (Durable.lean `file_before_record`): the sweep judges deadness on the
/// durable state: a file is removed only when the journal was fsynced first
/// and nothing was written since.
#[test]
fn sweep_flushes_before_it_removes() {
    let (d, app) = (tmp("sweepd"), tmp("sweepd-app"));
    let clock = Arc::new(AtomicU64::new(now_ms()));
    let c2 = clock.clone();
    let log: Arc<Mutex<Vec<u64>>> = Arc::default();
    let (l2, jp) = (log.clone(), d.join("journal.jsonl"));
    let opts = Options {
        clock: Arc::new(move || c2.load(Ordering::SeqCst)),
        on_fsync: Some(Arc::new(move |p: &Path| {
            if p == jp {
                l2.lock().unwrap().push(std::fs::metadata(p).map_or(0, |m| m.len()));
            }
        })),
        ..fast()
    };
    let s = Store::create(&d, &app, "lib1", &keys(), opts).unwrap();
    s.put_original("gone0001", &mut &b"x"[..]).unwrap();
    s.commit(&[put("gone0001", "eA==")]).unwrap();
    s.commit(&[Op::Delete { id: "gone0001".into() }]).unwrap();
    s.flush_now().unwrap();
    assert!(s.sweep().unwrap().blobs.is_empty());
    clock.fetch_add(31 * 24 * 3600 * 1000, Ordering::SeqCst);
    s.commit(&[put("other001", "eQ==")]).unwrap(); // written, not fsynced
    let len = std::fs::metadata(d.join("journal.jsonl")).unwrap().len();
    assert_eq!(s.sweep().unwrap().blobs, ["gone0001"]);
    assert_eq!(log.lock().unwrap().last().copied(), Some(len), "removed without the journal fsynced first");
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

/// A14 (BlobsGrace.lean `f7_continuous`, `f7_between_kept`): the grace runs from the last
/// time the record was alive. Revived between two sweeps and deleted again,
/// its blobs stay for the full grace from then; and the pack does not drop
/// the preview of a live record whose stale grave was left behind.
#[test]
fn grace_restarts_when_a_record_comes_back() {
    let (d, app) = (tmp("grace"), tmp("grace-app"));
    let clock = Arc::new(AtomicU64::new(now_ms()));
    let c2 = clock.clone();
    let day = 24 * 3600 * 1000u64;
    let opts = Options { clock: Arc::new(move || c2.load(Ordering::SeqCst)), ..fast() };
    let s = Store::create(&d, &app, "lib1", &keys(), opts.clone()).unwrap();
    s.put_original("back0001", &mut &b"x"[..]).unwrap();
    s.put_preview("back0001", b"p").unwrap();
    s.commit(&[put("back0001", "eA==")]).unwrap();
    s.commit(&[Op::Delete { id: "back0001".into() }]).unwrap();
    assert!(s.sweep().unwrap().blobs.is_empty()); // grave at day 0
    clock.fetch_add(20 * day, Ordering::SeqCst);
    // Revived by a peer's concurrent edit, deleted again, between two sweeps.
    let mut b = Replica::new("lib1", "peerb");
    b.put("back0001", ITEM, "ZWRpdA==", None).unwrap();
    s.apply_delta(&b.delta_for(&VClock::new()).unwrap()).unwrap();
    assert!(s.with(|r| r.record("back0001").unwrap().is_live()));
    s.commit(&[Op::Delete { id: "back0001".into() }]).unwrap();
    clock.fetch_add(15 * day, Ordering::SeqCst);
    assert!(s.sweep().unwrap().blobs.is_empty(), "alive 15 days ago: within the grace");
    assert!(s.has_blob("back0001", BlobKind::Original) && s.has_blob("back0001", BlobKind::Thumb));
    clock.fetch_add(16 * day, Ordering::SeqCst);
    assert!(s.sweep().unwrap().blobs.is_empty(), "the grave restarted at the sweep that saw it dead again");
    clock.fetch_add(15 * day, Ordering::SeqCst);
    assert_eq!(s.sweep().unwrap().blobs, ["back0001"], "30 days after the first sweep that saw it dead again");
    // A live record with a stale grave (its clearing never written): the
    // pack keeps its preview at open.
    s.put_preview("live0001", b"q").unwrap();
    s.commit(&[put("live0001", "eg==")]).unwrap();
    s.close().unwrap();
    std::fs::write(d.join("graves.json"), format!("{{\"live0001\":{}}}", now_ms())).unwrap();
    clock.fetch_add(40 * day, Ordering::SeqCst);
    let s = Store::open(&d, &app, opts).unwrap();
    assert!(s.has_blob("live0001", BlobKind::Thumb), "the preview of a live record dropped at open");
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&app);
}

// ---------------------------------------------------------------- reading a part

mod part_reading {
    use super::*;
    use gleanash_fileseal::{Header, Opener, PrefixVerifier, ReadAt, HEADER_LEN, TAG_LEN};

    const FK: [u8; 32] = [4u8; 32];
    const SEG: usize = 1024;
    const T: usize = SEG + TAG_LEN;

    struct Src(Arc<PartReader>);
    impl ReadAt for Src {
        fn size(&self) -> std::io::Result<u64> {
            Ok(self.0.size())
        }
        fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
            self.0.read_exact_at(buf, off)
        }
    }

    fn plain() -> Vec<u8> {
        (0..4 * SEG + 300).map(|i| (i * 13 + 5) as u8).collect()
    }

    fn sealed(id: &str) -> Vec<u8> {
        gleanash_fileseal::seal_bytes_with(&FK, &format!("gleanash:original:{id}"), Header::random(10), &plain())
    }

    /// What the downloader does with a chunk (`StoreHost::write`).
    struct Host {
        inc: Incoming,
        v: PrefixVerifier,
        share: Arc<PartPub>,
        total: u64,
    }

    impl Host {
        fn new(s: &Store, id: &str, total: u64) -> Host {
            Host { inc: s.incoming(id, BlobKind::Original).unwrap(), v: PrefixVerifier::new(&FK, &format!("gleanash:original:{id}")), share: s.publish_part(id), total }
        }
        fn write(&mut self, data: &[u8]) {
            if let Ok(v) = self.v.feed(data) {
                self.inc.set_verified(v);
            }
            self.inc.write(data).unwrap();
            self.share.set_total(self.total);
            self.share.set_readable(self.inc.verified().unwrap_or(0).min(self.inc.offset()));
        }
    }

    fn open(s: &Store, id: &str) -> Result<(Arc<PartReader>, Opener<Src>), gleanash_fileseal::Error> {
        let r = Arc::new(s.part_reader(id).unwrap());
        Opener::new(Src(r.clone()), &FK, &format!("gleanash:original:{id}")).map(|o| (r, o))
    }

    fn kind(e: &gleanash_fileseal::Error) -> Option<PartError> {
        match e {
            gleanash_fileseal::Error::Io(io) => part_error(io),
            _ => None,
        }
    }

    #[test]
    fn reads_only_the_verified_prefix_and_never_a_cut_tail() {
        let (d, app) = (tmp("part1"), tmp("part1-app"));
        let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
        let id = "item0010";
        let (sealed, plain) = (sealed(id), plain());
        // Not published, or the total not known yet: nothing to read.
        assert_eq!(s.part_reader(id).err().unwrap().kind(), std::io::ErrorKind::NotFound);
        let mut h = Host::new(&s, id, sealed.len() as u64);
        assert_eq!(s.part_reader(id).err().unwrap().kind(), std::io::ErrorKind::NotFound, "total unknown");
        // The header alone (and a first segment without a byte after it): the
        // file does not open yet.
        h.write(&sealed[..HEADER_LEN + T]);
        let e = open(&s, id).err().unwrap();
        assert!(matches!(kind(&e), Some(PartError::NotYet { readable: 0, .. })), "{e:?}");
        // One byte more: segment 0 is checked and readable, and nothing past it.
        h.write(&sealed[HEADER_LEN + T..HEADER_LEN + T + 1]);
        let (r, o) = open(&s, id).unwrap();
        assert_eq!(r.size(), sealed.len() as u64);
        assert_eq!(o.len(), plain.len() as u64, "the opener sees the finished file's length");
        assert_eq!(r.readable().unwrap(), (HEADER_LEN + T) as u64);
        assert_eq!(o.read_range(10, 500).unwrap(), plain[10..510]);
        assert_eq!(o.read_range(0, SEG as u64).unwrap(), plain[..SEG]);
        // A range reaching past the readable prefix gets nothing of it.
        let e = o.read_range(SEG as u64 - 5, 10).unwrap_err();
        assert!(matches!(kind(&e), Some(PartError::NotYet { .. })), "{e:?}");
        // The received tail of the next segment (cut: not all of it here) is not readable.
        h.write(&sealed[HEADER_LEN + T + 1..HEADER_LEN + T + 400]);
        let e = o.read_range(SEG as u64, 10).unwrap_err();
        assert!(matches!(kind(&e), Some(PartError::NotYet { .. })), "{e:?}");
        let mut one = [0u8; 1];
        assert!(r.read_exact_at(&mut one, (HEADER_LEN + T) as u64).is_err());
        // The rest arrives in odd pieces: the readable prefix grows by segments.
        let mut at = HEADER_LEN + T + 400;
        let mut seen = r.share().state().version;
        while at < sealed.len() {
            let to = (at + 333).min(sealed.len());
            h.write(&sealed[at..to]);
            at = to;
            let st = r.share().state();
            assert!(st.version >= seen);
            seen = st.version;
            let ready = r.readable().unwrap();
            assert!(ready == 0 || (ready as usize - HEADER_LEN) % T == 0 && ready as usize <= at.saturating_sub(1));
            // Everything readable equals the plaintext (never the last segment).
            let plain_ready = (ready as usize - HEADER_LEN) / T * SEG;
            assert_eq!(o.read_range(0, plain_ready as u64).unwrap(), plain[..plain_ready]);
        }
        assert_eq!(r.readable().unwrap(), (HEADER_LEN + 4 * T) as u64, "the final segment is never readable before it is placed");
        let e = o.read_range(4 * SEG as u64, 10).unwrap_err();
        assert!(matches!(kind(&e), Some(PartError::NotYet { .. })), "{e:?}");
        drop(h);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn a_damaged_segment_stops_the_readable_prefix() {
        let (d, app) = (tmp("part2"), tmp("part2-app"));
        let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
        let id = "item0011";
        let mut sealed = sealed(id);
        let plain = plain();
        sealed[HEADER_LEN + T + 77] ^= 1; // inside segment 1
        let mut h = Host::new(&s, id, sealed.len() as u64);
        for c in sealed.chunks(500) {
            h.write(c);
        }
        let (r, o) = open(&s, id).unwrap();
        assert_eq!(r.readable().unwrap(), (HEADER_LEN + T) as u64, "segment 0 opened, segment 1 did not");
        assert_eq!(o.read_range(0, SEG as u64).unwrap(), plain[..SEG]);
        let e = o.read_range(SEG as u64, 10).unwrap_err();
        assert!(matches!(kind(&e), Some(PartError::NotYet { .. })), "no byte of the damaged segment: {e:?}");
        drop(h);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn a_restart_or_abort_changes_the_generation_and_finishing_leaves_a_reader_failing_not_stuck() {
        let (d, app) = (tmp("part3"), tmp("part3-app"));
        let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
        let id = "item0012";
        let (sealed, plain) = (sealed(id), plain());
        let mut h = Host::new(&s, id, sealed.len() as u64);
        h.write(&sealed[..HEADER_LEN + 2 * T + 1]);
        let (r, o) = open(&s, id).unwrap();
        let g0 = r.generation();
        assert_eq!(o.read_range(0, 100).unwrap(), plain[..100]);
        // The download starts over (what `AbortBlob` then a new `WriteBlob` do).
        h.inc.abort();
        s.retire_part(id);
        // (another segment than the one the opener cached)
        let e = o.read_range(SEG as u64, 100).unwrap_err();
        assert!(matches!(kind(&e), Some(PartError::Changed { generation }) if generation != g0), "{e:?}");
        assert!(s.part_reader(id).is_err(), "nothing publishes any more");
        let mut h = Host::new(&s, id, sealed.len() as u64);
        h.write(&sealed[..HEADER_LEN + 2 * T + 1]);
        let (r2, _) = open(&s, id).unwrap();
        assert_ne!(r2.generation(), g0, "a number never used before");
        assert!(r.readable().is_err(), "the old reader stays dead");
        // A reader open while the file is finished and placed (the rename
        // goes through on Windows too) fails with `Changed`; the placed file reads.
        let (r3, o3) = open(&s, id).unwrap();
        let mut at = HEADER_LEN + 2 * T + 1;
        while at < sealed.len() {
            let to = (at + 700).min(sealed.len());
            h.write(&sealed[at..to]);
            at = to;
        }
        assert!(o3.read_range(0, 10).is_ok());
        let ok = h.inc.finish_if(|f, n| gleanash_fileseal::verify(f, &FK, &format!("gleanash:original:{id}")).map(|p| p == plain.len() as u64 && n == sealed.len() as u64).unwrap_or(false)).unwrap();
        assert!(ok);
        s.retire_part(id);
        assert!(s.has_blob(id, BlobKind::Original));
        let e = o3.read_range(SEG as u64, 10).unwrap_err();
        assert!(matches!(kind(&e), Some(PartError::Changed { .. })), "{e:?}");
        assert!(r3.readable().is_err());
        assert!(s.part_reader(id).is_err());
        assert_eq!(s.read_blob(id, BlobKind::Original, 0, sealed.len()).unwrap(), sealed);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn waiting_for_more_wakes_on_progress_and_on_the_end() {
        let (d, app) = (tmp("part4"), tmp("part4-app"));
        let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
        let id = "item0013";
        let sealed = sealed(id);
        let mut h = Host::new(&s, id, sealed.len() as u64);
        let share = s.part_pub(id).unwrap();
        // Nothing changed: the wait times out with the same version.
        let v0 = share.state().version;
        assert_eq!(share.wait_change(v0, Duration::from_millis(30)).version, v0);
        let w = {
            let share = share.clone();
            std::thread::spawn(move || share.wait_change(v0, Duration::from_secs(20)))
        };
        std::thread::sleep(Duration::from_millis(50));
        h.write(&sealed[..HEADER_LEN + T + 1]);
        let st = w.join().unwrap();
        assert!(st.version > v0 && st.live);
        let v1 = share.state().version;
        let w = {
            let share = share.clone();
            std::thread::spawn(move || share.wait_change(v1, Duration::from_secs(20)))
        };
        std::thread::sleep(Duration::from_millis(50));
        h.inc.abort();
        s.retire_part(id);
        let st = w.join().unwrap();
        assert!(!st.live && st.readable == 0, "ended: the waiter wakes and sees it");
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }

    // ------------------------------------------------ memory ranges

    #[test]
    fn range_windows_are_cut_along_segments_and_never_past_a_request() {
        assert_eq!((HEADER_LEN, TAG_LEN), (33, 16), "the geometry range_window assumes");
        let (seg16, t16) = (1u64 << 16, (1u64 << 16) + 16);
        let total = 33 + 1000 * t16;
        // Whole segments up to 2 MiB: 31 of them.
        assert_eq!(range_window(total, 16, 33), Some((33, 31 * t16)));
        assert!(31 * t16 <= RANGE_MAX && 32 * t16 > RANGE_MAX);
        assert_eq!(range_window(total, 16, 33 + 7 * t16), Some((33 + 7 * t16, 31 * t16)));
        // Cut at the end of the file (the last segment may be short).
        let short = 33 + 40 * t16 + 5 * seg16 / 2 + 16;
        assert_eq!(range_window(short, 16, 33 + 40 * t16), Some((33 + 40 * t16, short - 33 - 40 * t16)));
        // Not a segment start, past the end, or segments too big for one request.
        assert_eq!(range_window(total, 16, 34), None);
        assert_eq!(range_window(total, 16, 33 + t16 + 1), None);
        assert_eq!(range_window(total, 16, total), None);
        assert_eq!(range_window(1 << 40, 22, 33), None);
    }

    /// A host's view: the sealed file, a download that has the front (`front` bytes), and the
    /// range reader of playback `tag`.
    fn with_front(name: &str, id: &str, front: usize) -> (Store, Host, Vec<u8>, std::path::PathBuf, std::path::PathBuf) {
        let (d, app) = (tmp(name), tmp(&format!("{name}-app")));
        let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
        let sealed = sealed(id);
        let mut h = Host::new(&s, id, sealed.len() as u64);
        h.write(&sealed[..front]);
        (s, h, sealed, d, app)
    }

    fn opener_for(s: &Store, id: &str, tag: Option<&str>) -> (Arc<PartReader>, Opener<Src>) {
        let r = Arc::new(s.part_reader(id).unwrap().with_tag(tag.map(String::from)));
        let o = Opener::new(Src(r.clone()), &FK, &format!("gleanash:original:{id}")).unwrap();
        (r, o)
    }

    #[test]
    fn a_range_beyond_the_front_reads_from_memory_through_the_opener() {
        let id = "item0020";
        let (s, h, sealed, d, app) = with_front("rng1", id, HEADER_LEN + T + 1);
        let plain = plain();
        let share = s.part_pub(id).unwrap();
        let total = sealed.len() as u64;
        let (r, o) = opener_for(&s, id, Some("t1"));
        // The tail (segments 3 and the short last one 4) is not in the front.
        let e = o.read_range(3 * SEG as u64 + 5, 100).unwrap_err();
        assert!(matches!(kind(&e), Some(PartError::NotYet { .. })), "{e:?}");
        let seg3 = (HEADER_LEN + 3 * T) as u64;
        let (off, len) = range_window(total, 10, seg3).unwrap();
        assert_eq!((off, len), (seg3, total - seg3));
        assert!(!r.can_read(off, T as u64));
        assert_eq!(share.range_claim(Some("t1"), off, len), RangeClaim::Ask { off, len });
        assert_eq!(share.range_claim(Some("t1"), off, len), RangeClaim::Known, "not asked twice");
        assert_eq!(share.range_claim(Some("t1"), off + T as u64, len), RangeClaim::Known, "inside the asked range");
        assert_eq!(share.range_state(Some("t1"), off), Some(SlotState::Fetching));
        // It arrives in pieces: a segment reads once all of it is here, not before.
        let v0 = share.state().version;
        let mut at = off as usize;
        while at < off as usize + T - 1 {
            let to = (at + 333).min(off as usize + T - 1);
            assert!(share.range_put(at as u64, &sealed[at..to]));
            at = to;
            let e = o.read_range(3 * SEG as u64, 10).unwrap_err();
            assert!(matches!(kind(&e), Some(PartError::NotYet { .. })));
        }
        assert!(share.state().version > v0, "waiters are woken");
        assert!(!share.range_put(off + 5, b"x"), "only the next bytes of a range are taken");
        assert!(share.range_put(at as u64, &sealed[at..at + 1]));
        at += 1;
        assert_eq!(o.read_range(3 * SEG as u64 + 5, 100).unwrap(), plain[3 * SEG + 5..3 * SEG + 105]);
        // The rest, with the last (short) segment: read and authenticated as the last.
        assert!(share.range_put(at as u64, &sealed[at..]));
        assert_eq!(share.range_state(Some("t1"), off), Some(SlotState::Done));
        assert_eq!(o.read_range(4 * SEG as u64, 300).unwrap(), plain[4 * SEG..]);
        assert_eq!(o.read_range(3 * SEG as u64, 1324).unwrap(), plain[3 * SEG..]);
        // The front still reads from the part, and what is between is not here.
        assert_eq!(o.read_range(0, 100).unwrap(), plain[..100]);
        assert!(matches!(kind(&o.read_range(SEG as u64, 10).unwrap_err()), Some(PartError::NotYet { .. })));
        // Another playback sees none of it.
        let (_, other) = opener_for(&s, id, Some("t2"));
        assert!(matches!(kind(&other.read_range(3 * SEG as u64, 10).unwrap_err()), Some(PartError::NotYet { .. })));
        let (_, none) = opener_for(&s, id, None);
        assert!(matches!(kind(&none.read_range(3 * SEG as u64, 10).unwrap_err()), Some(PartError::NotYet { .. })));
        let st = share.range_stats();
        assert_eq!((st.held, st.asked, st.received), (len, len, len));
        // The viewer closes: gone, and the same bytes are not readable any more.
        s.release_ranges(Some(&["t1".to_string()]));
        assert_eq!(share.range_stats(), RangeStats { received: len, ..Default::default() }, "released; the count of what arrived stays");
        assert!(matches!(kind(&o.read_range(3 * SEG as u64, 10).unwrap_err()), Some(PartError::NotYet { .. })));
        drop(h);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn a_damaged_range_is_an_authentication_error_and_gives_no_plaintext() {
        let id = "item0021";
        let (s, h, sealed, d, app) = with_front("rng2", id, HEADER_LEN + T + 1);
        let share = s.part_pub(id).unwrap();
        let (_, o) = opener_for(&s, id, Some("t"));
        let seg2 = (HEADER_LEN + 2 * T) as u64;
        let (off, len) = range_window(sealed.len() as u64, 10, seg2).unwrap();
        assert!(matches!(share.range_claim(Some("t"), off, len), RangeClaim::Ask { .. }));
        let mut bad = sealed[off as usize..].to_vec();
        bad[T + 9] ^= 0x20; // inside segment 3
        assert!(share.range_put(off, &bad));
        // Segment 2 is fine; segment 3 does not open; the last one opens (its own tag).
        assert_eq!(o.read_range(2 * SEG as u64, 100).unwrap(), plain()[2 * SEG..2 * SEG + 100]);
        let e = o.read_range(3 * SEG as u64, 10).unwrap_err();
        assert!(e.not_authentic(), "{e:?}");
        // A segment moved to another place does not open either (position is in the nonce).
        let mut moved = sealed[off as usize..].to_vec();
        let (a, b) = (moved[..T].to_vec(), moved[T..2 * T].to_vec());
        moved[..T].copy_from_slice(&b);
        moved[T..2 * T].copy_from_slice(&a);
        share.range_release(None);
        assert!(matches!(share.range_claim(Some("t"), off, len), RangeClaim::Ask { .. }));
        assert!(share.range_put(off, &moved));
        let (_, o2) = opener_for(&s, id, Some("t")); // (the first one cached segment 2)
        assert!(o2.read_range(2 * SEG as u64, 10).unwrap_err().not_authentic());
        assert!(o2.read_range(3 * SEG as u64, 10).unwrap_err().not_authentic());
        drop(h);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn a_playback_holds_at_most_the_cap_and_a_failure_is_not_asked_again() {
        let (d, app) = (tmp("rng3"), tmp("rng3-app"));
        let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
        let share = s.publish_part("item0022");
        share.set_total(1 << 40);
        let mb = 1u64 << 20;
        // Asked for counts, not only what arrived.
        assert_eq!(share.range_claim(Some("c"), 0, 20 * mb), RangeClaim::Ask { off: 0, len: 20 * mb });
        assert_eq!(share.range_claim(Some("c"), 20 * mb, 12 * mb), RangeClaim::Ask { off: 20 * mb, len: 12 * mb });
        assert_eq!(share.range_claim(Some("c"), 32 * mb, 1), RangeClaim::Capped, "the cap is 32 MiB");
        assert_eq!(RANGE_CAP, 32 * mb);
        // Another playback has its own allowance; a request is cut before a later range of its own.
        assert_eq!(share.range_claim(Some("d"), 100 * mb, 5 * mb), RangeClaim::Ask { off: 100 * mb, len: 5 * mb });
        assert_eq!(share.range_claim(Some("d"), 98 * mb, 5 * mb), RangeClaim::Ask { off: 98 * mb, len: 2 * mb });
        assert_eq!(share.range_stats().asked, 32 * mb + 7 * mb);
        // Releasing a playback frees its allowance (and only its own).
        share.range_release(Some(&["c".to_string()]));
        assert_eq!(share.range_stats().asked, 7 * mb);
        assert_eq!(share.range_claim(Some("c"), 32 * mb, 1), RangeClaim::Ask { off: 32 * mb, len: 1 });
        // A failed request: `lost` is asked again once...
        share.range_failed(100 * mb, "lost");
        assert_eq!(share.range_state(Some("d"), 100 * mb), Some(SlotState::Failed("lost".into())));
        assert_eq!(share.range_claim(Some("d"), 100 * mb, 5 * mb), RangeClaim::Ask { off: 100 * mb, len: 5 * mb });
        assert!(share.range_put(100 * mb, b"xy"));
        share.range_failed(100 * mb, "lost");
        assert_eq!(share.range_claim(Some("d"), 100 * mb, 5 * mb), RangeClaim::Known, "no third try");
        // ...and from then on nothing new is asked: the player waits for the main download.
        assert_eq!(share.range_claim(Some("d"), 300 * mb, mb), RangeClaim::Off("lost".into()));
        assert_eq!(share.range_stats().failed.as_deref(), Some("lost"));
        // Any other reason stops it at once.
        share.range_release(None);
        assert_eq!(share.range_stats().failed, None, "a new playback may try again");
        assert!(matches!(share.range_claim(Some("e"), 0, mb), RangeClaim::Ask { .. }));
        share.range_failed(0, "no_direct");
        assert_eq!(share.range_claim(Some("e"), 5 * mb, mb), RangeClaim::Off("no_direct".into()));
        assert_eq!(share.range_claim(Some("e"), 0, mb), RangeClaim::Known);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn two_playbacks_asking_for_the_same_range_share_the_one_transfer() {
        let (d, app) = (tmp("rng5"), tmp("rng5-app"));
        let s = Store::create(&d, &app, "lib1", &keys(), fast()).unwrap();
        let share = s.publish_part("item0024");
        share.set_total(1 << 30);
        assert_eq!(share.range_claim(Some("a"), 1000, 500), RangeClaim::Ask { off: 1000, len: 500 });
        assert_eq!(share.range_claim(Some("b"), 1000, 500), RangeClaim::Ask { off: 1000, len: 500 });
        // The engine sends the range once (a second `WantRange` at the same offset is not sent): its pieces feed both.
        assert!(share.range_put(1000, &[7; 300]));
        assert!(share.range_put(1300, &[8; 200]));
        let mut buf = [0u8; 500];
        assert!(share.range_read(Some("a"), &mut buf, 1000) && share.range_read(Some("b"), &mut buf, 1000));
        assert_eq!(share.range_stats().received, 500, "counted once: it came once");
        share.range_failed(1000, "lost"); // no slot is fetching any more: nothing changes
        assert_eq!(share.range_state(Some("a"), 1000), Some(SlotState::Done));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn ranges_are_dropped_when_the_download_ends_or_the_generation_moves() {
        let id = "item0023";
        let (s, h, sealed, d, app) = with_front("rng4", id, HEADER_LEN + T + 1);
        let share = s.part_pub(id).unwrap();
        let seg3 = (HEADER_LEN + 3 * T) as u64;
        let (off, len) = range_window(sealed.len() as u64, 10, seg3).unwrap();
        assert!(matches!(share.range_claim(Some("t"), off, len), RangeClaim::Ask { .. }));
        assert!(share.range_put(off, &sealed[off as usize..]));
        assert_eq!(share.range_stats().held, len);
        // Another total (another file): the generation moves and what was fetched ahead goes.
        share.set_total(sealed.len() as u64 + 99);
        assert_eq!(share.range_stats().held, 0);
        // The download ends: retired, nothing is kept.
        share.set_total(sealed.len() as u64);
        assert!(matches!(share.range_claim(Some("t"), off, len), RangeClaim::Ask { .. }));
        s.retire_part(id);
        assert_eq!(share.range_stats().slots, 0);
        // A range arriving after the end is dropped.
        assert!(!share.range_put(off, b"late"));
        drop(h);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }
}

// ---------------------------------------------------------------- the sweep after an open

/// A device that was off for longer than the grace, while another
/// device brought a deleted item back. The background sweep after the open
/// must not delete its files before the sync brought that edit: it waits for
/// [`Store::caught_up`] (or [`Options::sweep_hold`]). Without the hold
/// (`sweep_hold` 0, the old behaviour) the first sweep, 5 s after the open,
/// deleted them and the record came back without its original.
#[test]
fn the_first_sweep_after_an_open_waits_for_the_catch_up() {
    let day = 24 * 3600 * 1000u64;
    let clock = Arc::new(AtomicU64::new(now_ms()));
    let c2 = clock.clone();
    let quick = Options { background: true, sync: false, fsync_every: Duration::from_millis(10), sweep_every: Duration::from_millis(30), clock: Arc::new(move || c2.load(Ordering::SeqCst)), ..Options::default() };
    // A store whose item `x` was deleted here 31 days ago (the grave is that old).
    let setup = |name: &str| {
        let (d, app) = (tmp(name), tmp(&format!("{name}-app")));
        let s = Store::create(&d, &app, "lib1", &keys(), Options { background: false, ..quick.clone() }).unwrap();
        s.put_original("gone0001", &mut &b"original"[..]).unwrap();
        s.put_preview("gone0001", b"preview").unwrap();
        s.commit(&[put("gone0001", "eA==")]).unwrap();
        s.commit(&[Op::Delete { id: "gone0001".into() }]).unwrap();
        assert!(s.sweep().unwrap().blobs.is_empty());
        s.close().unwrap();
        // Then this device is off for 31 days.
        clock.fetch_add(31 * day, Ordering::SeqCst);
        (d, app)
    };
    let has = |s: &Store| s.has_blob("gone0001", BlobKind::Original) && s.has_blob("gone0001", BlobKind::Thumb);
    let settle = || std::thread::sleep(Duration::from_millis(400));

    // The old behaviour: nothing held, the first sweep deletes at once.
    let (d, app) = setup("hold0");
    let s = Store::open(&d, &app, Options { sweep_hold: Duration::ZERO, ..quick.clone() }).unwrap();
    settle();
    assert!(!has(&s), "without the hold the files go right after the open");
    drop(s);

    // Held: the sync brings the other device's edit that revived it, then says it caught up.
    let (d, app) = setup("revived");
    let s = Store::open(&d, &app, quick.clone()).unwrap();
    settle();
    assert!(has(&s), "deleted before the sync caught up");
    assert!(!s.sweep_released());
    let mut b = Replica::new("lib1", "peerb");
    b.put("gone0001", ITEM, "ZWRpdA==", None).unwrap();
    s.apply_delta(&b.delta_for(&VClock::new()).unwrap()).unwrap();
    s.caught_up();
    assert!(s.sweep_released());
    settle();
    assert!(s.with(|r| r.record("gone0001").unwrap().is_live()));
    assert!(has(&s), "the revived item kept its files");
    drop(s);
    // Its preview also survives the next open (the pack drops nothing at open).
    let s = Store::open(&d, &app, Options { background: false, ..quick.clone() }).unwrap();
    assert!(has(&s));
    drop(s);

    // Held, and nothing came back: the files go once the replica caught up.
    let (d2, app2) = setup("stilldead");
    let s = Store::open(&d2, &app2, quick.clone()).unwrap();
    settle();
    assert!(has(&s));
    s.caught_up();
    settle();
    assert!(!has(&s), "dead past the grace and caught up: deleted");
    drop(s);

    // Held, and no device was ever reached: the hold ends by itself.
    let (d3, app3) = setup("timeout");
    let s = Store::open(&d3, &app3, Options { sweep_hold: Duration::from_millis(150), ..quick.clone() }).unwrap();
    settle();
    settle();
    assert!(!has(&s), "the hold ended after sweep_hold");
    drop(s);
    for p in [d, app, d2, app2, d3, app3] {
        let _ = std::fs::remove_dir_all(&p);
    }
}
