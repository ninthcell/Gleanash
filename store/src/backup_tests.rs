//! Backup (OBLIGATIONS B1–B5): a backup of a live store is a state it
//! had; a backup cut anywhere opens as this or the previous one; incremental; deleted originals
//! kept for the grace; damage found (the old format and the new one); the folder of a new library
//! being built is no library until it is finished.

use super::backup::{self, BackupOptions};
use super::*;
use std::sync::atomic::AtomicU64;

fn tmp(name: &str) -> PathBuf {
    super::tests::tmp(&format!("bk-{name}"))
}

const DAY: u64 = 24 * 3600 * 1000;

fn opts() -> Options {
    Options { background: false, sync: false, ..Options::default() }
}

fn keys() -> KeyBundle {
    KeyBundle { salt: "c2FsdA==".into(), iter: 600_000, wrapped_dk: "d3JhcHBlZA==".into(), ..Default::default() }
}

fn put(id: &str, v: &str) -> Op {
    Op::Put { id: id.into(), kind: ITEM.into(), v: v.into(), k: None }
}

fn add(s: &Store, id: &str, n: usize) {
    s.put_original(id, &mut &vec![n as u8; 1000 + n][..]).unwrap();
    s.put_preview(id, &vec![(n + 1) as u8; 100 + n]).unwrap();
    s.commit(&[put(id, &format!("item {n}"))]).unwrap();
}

fn digest(s: &Store) -> String {
    s.with(|r| r.digest())
}

fn ro(d: &Path) -> Store {
    Store::open_read_only(d, opts()).unwrap()
}

/// B1: a backup made while another thread keeps committing is a state the
/// store had (the digest after some commit).
#[test]
fn a_live_backup_is_a_state_the_store_had() {
    let (d, app, b) = (tmp("live"), tmp("live-app"), tmp("live-dest"));
    let s = Arc::new(Store::create(&d, &app, "lib1", &keys(), opts()).unwrap());
    let states: Arc<Mutex<BTreeMap<u64, String>>> = Arc::default();
    states.lock().unwrap().insert(s.with(|r| r.counter()), digest(&s));
    let stop = Arc::new(AtomicBool::new(false));
    // The writer gets this many more items per round, so it still writes while
    // the backup runs but cannot outrun it: it does not fsync (opts) and the
    // backup fsyncs every file it copies, so where a flush is slow each round
    // had many times the work of the one before and the test did not end.
    let allowed = Arc::new(AtomicU64::new(0));
    let w = {
        let (s, states, stop, allowed) = (s.clone(), states.clone(), stop.clone(), allowed.clone());
        std::thread::spawn(move || {
            let mut i = 0;
            while !stop.load(Ordering::SeqCst) {
                if i as u64 >= allowed.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let id = format!("w{i:05}");
                s.put_original(&id, &mut &vec![1u8; 300][..]).unwrap();
                s.commit(&[put(&id, &"v".repeat(50 + i % 40))]).unwrap();
                let (c, dg) = s.with(|r| (r.counter(), r.digest()));
                states.lock().unwrap().insert(c, dg);
                if i % 7 == 0 {
                    let _ = s.compact();
                }
                i += 1;
            }
        })
    };
    for round in 0..5 {
        allowed.fetch_add(100, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        let rep = s.backup_to_legacy(&b, &BackupOptions { sample: None, ..Default::default() }).unwrap();
        assert!(rep.ok(), "round {round}: {rep:?}");
        let bk = ro(&b);
        let (c, dg) = bk.with(|r| (r.counter(), r.digest()));
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(states.lock().unwrap().get(&c), Some(&dg), "round {round}: the backup's state is the store's after commit {c}");
        // Every live item of the backup has its original in the backup.
        let missing: Vec<String> = bk.with(|r| r.records().filter(|x| x.is_live()).map(|x| x.id.clone()).collect::<Vec<_>>()).into_iter().filter(|id| !bk.has_blob(id, BlobKind::Original)).collect();
        assert!(missing.is_empty(), "round {round}: {missing:?}");
    }
    stop.store(true, Ordering::SeqCst);
    w.join().unwrap();
}

#[test]
fn incremental_and_deleted_originals_kept_for_the_grace() {
    let (d, app, b) = (tmp("inc"), tmp("inc-app"), tmp("inc-dest"));
    let clock = Arc::new(AtomicU64::new(1000 * DAY));
    let c2 = clock.clone();
    let o = Options { grace_ms: 30 * DAY, clock: Arc::new(move || c2.load(Ordering::SeqCst)), ..opts() };
    let s = Store::create(&d, &app, "lib1", &keys(), o).unwrap();
    for i in 0..4 {
        add(&s, &format!("item{i}"), i);
    }
    let bo = |now| BackupOptions { now, ..Default::default() };
    assert_eq!(s.backup_to_legacy(&b, &bo(clock.load(Ordering::SeqCst))).unwrap().copied, 4);
    add(&s, "item4", 4);
    let r = s.backup_to_legacy(&b, &bo(clock.load(Ordering::SeqCst))).unwrap();
    assert_eq!((r.copied, r.unchanged), (1, 4), "only the new original");
    // item0 deleted; the library removes its files after 30 days.
    s.commit(&[Op::Delete { id: "item0".into() }]).unwrap();
    s.sweep().unwrap();
    clock.store(1031 * DAY, Ordering::SeqCst);
    assert!(s.sweep().unwrap().blobs.contains(&"item0".to_string()));
    let r = s.backup_to_legacy(&b, &bo(clock.load(Ordering::SeqCst))).unwrap();
    assert_eq!((r.kept_deleted, r.removed), (1, 0), "{r:?}");
    assert!(original_path(&b, "item0").exists(), "the backup still has it");
    let r = s.backup_to_legacy(&b, &bo(1062 * DAY)).unwrap();
    assert_eq!((r.kept_deleted, r.removed), (0, 1), "{r:?}");
    assert!(!original_path(&b, "item0").exists());
}

/// B2: a backup cut short anywhere (the backup drive fills at every
/// possible byte) opens as the previous backup; the next one completes.
#[test]
fn a_backup_cut_anywhere_opens_as_this_or_the_previous_one() {
    let (d, app, b) = (tmp("cut"), tmp("cut-app"), tmp("cut-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    for i in 0..3 {
        add(&s, &format!("item{i}"), i);
    }
    s.backup_to_legacy(&b, &BackupOptions::default()).unwrap();
    let first = digest(&ro(&b));
    for i in 3..6 {
        add(&s, &format!("item{i}"), i);
    }
    s.compact().unwrap();
    s.commit(&[put("item1", "changed")]).unwrap();
    let want = digest(&s);
    let mut budget = 0;
    let mut cuts = 0;
    loop {
        space::limit(&b, budget);
        let r = s.backup_to_legacy(&b, &BackupOptions::default());
        space::limit(&b, u64::MAX);
        let got = digest(&ro(&b));
        match r {
            Ok(rep) => {
                assert!(rep.ok() && got == want, "{rep:?}");
                break;
            }
            Err(e) => {
                assert!(e.is_full(), "budget {budget}: {e}");
                assert!(got == first || got == want, "budget {budget}: the backup opens as neither backup");
                cuts += 1;
            }
        }
        budget += 997;
        assert!(budget < 10_000_000);
    }
    assert!(cuts > 3, "the drive filled at several points ({cuts})");
    for f in std::fs::read_dir(&b).unwrap().flatten() {
        assert!(!f.file_name().to_string_lossy().ends_with("tmp"), "temp file left: {:?}", f.file_name());
    }
}

#[test]
fn damage_in_the_backup_is_found_and_a_missing_drive_is_said() {
    let (d, app, b) = (tmp("bad"), tmp("bad-app"), tmp("bad-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    for i in 0..3 {
        add(&s, &format!("item{i}"), i);
    }
    s.backup_to_legacy(&b, &BackupOptions::default()).unwrap();
    let p = original_path(&b, "item1");
    let mut bytes = std::fs::read(&p).unwrap();
    bytes[10] ^= 0xff;
    std::fs::write(&p, &bytes).unwrap();
    let lib = d.clone();
    let check = move |id: &str, b: &[u8]| Some(std::fs::read(original_path(&lib, id)).ok()? == b);
    let r = s.backup_to_legacy(&b, &BackupOptions { sample: None, check: Some(&check), ..Default::default() }).unwrap();
    assert!(!r.ok() && r.bad == vec!["original item1".to_string()], "{r:?}");
    let gone = Path::new("Q:\\no-such-drive\\gleanash-backup");
    let e = s.backup_to_legacy(gone, &BackupOptions::default()).unwrap_err();
    assert!(e.to_string().contains("not there"), "{e}");
    assert!(s.backup_to_legacy(&d.join("inside"), &BackupOptions::default()).is_err(), "never inside the library");
    let other = tmp("other");
    std::fs::write(other.join("library.json"), b"{}").unwrap();
    assert!(s.backup_to_legacy(&other, &BackupOptions::default()).is_err(), "never over something else");
}

/// Ids in `backup.json` become paths (removed after their grace):
/// one that is not an id is ignored, and nothing outside is touched.
#[test]
fn bad_ids_in_the_manifest_touch_nothing() {
    let (d, app, b) = (tmp("badid-lib"), tmp("badid-app"), tmp("badid-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    add(&s, "item1", 1);
    s.backup_to_legacy(&b, &BackupOptions::default()).unwrap();
    let victim = b.join("victim.bin");
    std::fs::write(&victim, b"keep me").unwrap();
    let bad = "xx/../../../victim";
    // Where the bad id leads through folders that exist: a POSIX path walks `xx/..` through the disk (Windows
    // resolves `..` by its text), so the folders it passes have to be there for the id to name the file.
    std::fs::create_dir_all(b.join("files").join("xx").join("xx")).unwrap();
    assert_eq!(original_path(&b, bad).canonicalize().ok(), victim.canonicalize().ok(), "the id names the file");
    let mut m = backup::manifest(&b).unwrap();
    m.originals.insert(bad.into(), (7, 0));
    m.gone.insert(bad.into(), 0);
    std::fs::write(b.join("backup.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    let read = backup::manifest(&b).unwrap();
    assert!(!read.originals.contains_key(bad) && !read.gone.contains_key(bad) && read.originals.contains_key("item1"));
    let rep = s.backup_to_legacy(&b, &BackupOptions { sample: None, grace_ms: 0, ..Default::default() }).unwrap();
    assert!(rep.ok() && rep.removed == 0, "{rep:?}");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
}

// ---------------------------------------------------------------- the content-only format

use super::gens::{self, DumpMeta};

/// A stand-in for the session's dump (the store never opens a record): the
/// live item, folder and vault versions as they are, "sealed" by being JSON.
fn fake_dump(i: &backup::DumpIn) -> Result<backup::DumpOut, String> {
    let mut docs: Vec<(String, String, String)> = i.rep.records().filter(|r| r.is_live() && ["i", "f", "v"].contains(&r.kind.as_str())).map(|r| (r.id.clone(), r.kind.clone(), r.vers.iter().map(|v| v.v.clone()).collect::<Vec<_>>().join("|"))).collect();
    docs.sort();
    let sealed = serde_json::to_vec(&docs).map_err(|e| e.to_string())?;
    let sum = format!("{:x}", sealed.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3)));
    Ok(backup::DumpOut { sealed, docs: docs.len() as u64, skipped: 0, sum })
}

fn fake_open(b: &[u8]) -> Option<DumpMeta> {
    let docs: Vec<(String, String, String)> = serde_json::from_slice(b).ok()?;
    let sum = format!("{:x}", b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| (h ^ *x as u64).wrapping_mul(0x100_0000_01b3)));
    Some(DumpMeta { docs: docs.len() as u64, sum })
}

/// A backup whose key a password opens (what lets the old format's files go).
fn bw(day_no: i64) -> BackupOptions<'static> {
    BackupOptions { bk: vec![gens::BkEntry { at: 0, salt: "c2FsdA==".into(), iter: 600_000, wrapped_bk: "d3JhcHBlZA==".into() }], ..bo(day_no, "") }
}

fn bo(day_no: i64, extra: &str) -> BackupOptions<'static> {
    let _ = extra;
    let day = gens::day_name(20_000 + day_no);
    BackupOptions { dump: Some(&fake_dump), open_dump: Some(&fake_open), now: (20_000 + day_no) as u64 * DAY + 12 * 3600 * 1000, day, ..Default::default() }
}

fn days_in(b: &Path) -> Vec<String> {
    let mut v: Vec<String> = backup::list_gens(b).into_iter().map(|g| g.0).collect();
    v.sort();
    v
}

/// The folder of the new format holds no room key and no store state, and its generations read back.
#[test]
fn the_new_format_holds_content_and_no_keys() {
    let (d, app, b) = (tmp("nf-lib"), tmp("nf-app"), tmp("nf-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    for i in 0..3 {
        add(&s, &format!("item{i}"), i);
    }
    // Everything the library folder has that must not leave it.
    std::fs::write(d.join("keyring.json"), b"{}").unwrap();
    assert!(d.join("keys.json").exists() && d.join("library.json").exists());
    let rep = s.backup_to(&b, &bw(0)).unwrap();
    assert!(rep.ok() && rep.copied == 3 && rep.docs == 3 && rep.gen == gens::day_name(20_000) && !rep.legacy_written, "{rep:?}");
    for f in ["keys.json", "keys.json.bak", "keyring.json", "library.json", "journal.jsonl", "graves.json"] {
        assert!(!b.join(f).exists(), "{f} must not be in the backup");
    }
    assert!(backup::is_new_format(&b));
    assert_eq!(days_in(&b), vec![gens::day_name(20_000)]);
    let mf = backup::manifest(&b).unwrap();
    assert_eq!((mf.fmt, mf.lib.as_str(), mf.gens.len()), (backup::FORMAT, "lib1", 1));
    assert_eq!(mf.gens[&gens::day_name(20_000)].docs, 3);
    let g = backup::read_gen(&b, &gens::day_name(20_000)).unwrap();
    assert_eq!(fake_open(&g).unwrap().docs, 3);
    assert!(backup::read_gen(&b, "../keys").is_err(), "a generation name is a day");
    // The wrapped keys are added, never repeated, never removed.
    let e = |w: &str| gens::BkEntry { at: 0, salt: "c2FsdA==".into(), iter: 600_000, wrapped_bk: w.into() };
    s.backup_to(&b, &BackupOptions { bk: vec![e("old")], ..bo(0, "") }).unwrap();
    s.backup_to(&b, &BackupOptions { bk: vec![e("old"), e("new")], ..bo(0, "") }).unwrap();
    let mf = backup::manifest(&b).unwrap();
    assert_eq!(mf.bk.iter().map(|x| x.wrapped_bk.as_str()).collect::<Vec<_>>(), ["d3JhcHBlZA==", "old", "new"]);
    assert_eq!(days_in(&b).len(), 1, "the same day: one generation");
}

/// 7 daily generations, then the last one of each of the 4 weeks before; the same day replaces its generation.
#[test]
fn generations_stay_by_the_retention_rule() {
    let (d, app, b) = (tmp("ret-lib"), tmp("ret-app"), tmp("ret-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    add(&s, "item0", 0);
    for day in 0..60 {
        if day % 10 == 5 {
            add(&s, &format!("more{day}"), day as usize);
        }
        let rep = s.backup_to(&b, &bo(day, "")).unwrap();
        assert!(rep.ok(), "day {day}: {rep:?}");
    }
    let have = days_in(&b);
    assert!((10..=11).contains(&have.len()), "{have:?}");
    let today = 20_059;
    for k in 0..7 {
        assert!(have.contains(&gens::day_name(today - k)), "day -{k}");
    }
    for w in 1..=4 {
        let last = (today.div_euclid(7) - w) * 7 + 6;
        assert!(have.contains(&gens::day_name(last)), "the last day of week -{w}");
    }
    assert!(have.iter().all(|d| gens::day_index(d).unwrap() >= (today.div_euclid(7) - 4) * 7), "{have:?}");
    let mf = backup::manifest(&b).unwrap();
    assert_eq!(mf.gens.keys().cloned().collect::<Vec<_>>(), have, "the manifest names what is there");
    // The oldest generation read back is the state of its day (items were added on days 5, 15, ... 55).
    let docs = |day: &str| fake_open(&backup::read_gen(&b, day).unwrap()).unwrap().docs;
    assert!(docs(&have[0]) < docs(have.last().unwrap()), "an old generation holds the old state");
    // A pinned one stays whatever its age.
    let mut m = backup::manifest(&b).unwrap();
    let old = have[0].clone();
    m.pinned.insert(old.clone(), 0);
    std::fs::write(b.join("backup.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    s.backup_to(&b, &bo(70, "")).unwrap();
    assert!(days_in(&b).contains(&old), "pinned");
}

/// A replaced original moves aside, and goes when no generation is that old any more.
#[test]
fn a_replaced_original_is_kept_as_long_as_a_generation_needs_it() {
    let (d, app, b) = (tmp("old-lib"), tmp("old-app"), tmp("old-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    add(&s, "item0", 0);
    add(&s, "item1", 1);
    let first = std::fs::read(original_path(&d, "item0")).unwrap();
    assert!(s.backup_to(&b, &bo(0, "")).unwrap().ok());
    assert!(backup::old_copies(&b, "item0").is_empty());
    // A device overwrote the original (a new file under the same id; the time differs).
    std::thread::sleep(Duration::from_millis(20));
    s.put_original("item0", &mut &vec![9u8; 777][..]).unwrap();
    let rep = s.backup_to(&b, &bo(1, "")).unwrap();
    assert!(rep.ok() && rep.copied == 1 && rep.old_moved == 1 && rep.old_removed == 0, "{rep:?}");
    let olds = backup::old_copies(&b, "item0");
    assert_eq!(olds.len(), 1);
    assert_eq!(std::fs::read(&olds[0].1).unwrap(), first, "the covered original is the first one");
    assert_eq!(std::fs::read(original_path(&b, "item0")).unwrap().len() as u64, std::fs::metadata(original_path(&d, "item0")).unwrap().len(), "the backup's own copy is the new one");
    assert!(backup::manifest(&b).unwrap().old.keys().all(|n| gens::parse_old(n).is_some()));
    // The copy stays exactly as long as the generation of day 0 (the only one from before the overwrite) does.
    let mut gone_at = None;
    for day in 2..60 {
        s.backup_to(&b, &bo(day, "")).unwrap();
        let needed = days_in(&b).contains(&gens::day_name(20_000));
        assert_eq!(!backup::old_copies(&b, "item0").is_empty(), needed, "day {day}");
        if !needed && gone_at.is_none() {
            gone_at = Some(day);
        }
    }
    assert!(gone_at.is_some_and(|d| (7..40).contains(&d)), "the generation of day 0 went, and its original copy with it: {gone_at:?}");
    assert!(backup::manifest(&b).unwrap().old.is_empty());
    assert!(original_path(&b, "item0").exists());
}

/// A deleted original stays at least 30 days, and as long as a generation from before it was missed exists.
#[test]
fn a_deleted_original_stays_as_long_as_the_oldest_generation() {
    let (d, app, b) = (tmp("gone-lib"), tmp("gone-app"), tmp("gone-dest"));
    let clock = Arc::new(AtomicU64::new(0));
    let c2 = clock.clone();
    let o = Options { grace_ms: 30 * DAY, clock: Arc::new(move || c2.load(Ordering::SeqCst)), ..opts() };
    let s = Store::create(&d, &app, "lib1", &keys(), o).unwrap();
    add(&s, "item0", 0);
    add(&s, "item1", 1);
    let mut since = None;
    for day in 0..140 {
        clock.store((20_000 + day) as u64 * DAY + 12 * 3600 * 1000, Ordering::SeqCst);
        if day == 10 {
            s.commit(&[Op::Delete { id: "item0".into() }]).unwrap();
        }
        let _ = s.sweep(); // the library removes the files of a record 30 days dead
        let r = s.backup_to(&b, &bo(day, "")).unwrap();
        assert!(r.ok(), "{r:?}");
        let had = original_path(&b, "item0").exists();
        if since.is_none() && !s.has_blob("item0", BlobKind::Original) {
            since = Some(day); // the first backup that missed it
        }
        if let Some(since) = since {
            let oldest = gens::day_index(&days_in(&b)[0]).unwrap() - 20_000;
            // A generation taken before the backup that missed it refers to it: it is still there.
            if oldest < since {
                assert!(had, "day {day}: a generation from day {oldest} (before day {since}) needs it");
            }
            // And never sooner than the plain 30 days.
            if day - since < 30 {
                assert!(had, "day {day}");
            }
        }
    }
    assert!(since.is_some_and(|s| s >= 40));
    assert!(!original_path(&b, "item0").exists(), "in the end it goes");
    assert!(original_path(&b, "item1").exists());
}

/// A backup cut anywhere (the drive fills at every byte) leaves whole generations only, and the next one completes.
#[test]
fn a_cut_backup_leaves_no_half_generation() {
    let (d, app, b) = (tmp("cutg-lib"), tmp("cutg-app"), tmp("cutg-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    for i in 0..3 {
        add(&s, &format!("item{i}"), i);
    }
    assert!(s.backup_to(&b, &bo(0, "")).unwrap().ok());
    for i in 3..6 {
        add(&s, &format!("item{i}"), i);
    }
    s.commit(&[put("item1", "changed")]).unwrap();
    let mut budget = 0;
    let mut cuts = 0;
    loop {
        space::limit(&b, budget);
        let r = s.backup_to(&b, &bo(1, ""));
        space::limit(&b, u64::MAX);
        // Whatever is in gens/ now opens, whole.
        for (day, _) in backup::list_gens(&b) {
            assert!(fake_open(&backup::read_gen(&b, &day).unwrap()).is_some(), "budget {budget}: {day} is a half generation");
        }
        match r {
            Ok(rep) => {
                assert!(rep.ok(), "{rep:?}");
                break;
            }
            Err(e) => {
                assert!(e.is_full(), "budget {budget}: {e}");
                assert!(days_in(&b).contains(&gens::day_name(20_000)), "the previous generation is still there");
                cuts += 1;
            }
        }
        budget += 997;
        assert!(budget < 10_000_000);
    }
    assert!(cuts > 3, "the drive filled at several points ({cuts})");
    assert_eq!(days_in(&b).len(), 2);
    for f in std::fs::read_dir(b.join("gens")).unwrap().flatten() {
        assert!(!f.file_name().to_string_lossy().ends_with("tmp"), "temp file left: {:?}", f.file_name());
    }
}

/// A dump that does not read back as the frozen state writes nothing.
#[test]
fn a_dump_that_does_not_read_back_writes_nothing() {
    let (d, app, b) = (tmp("badd-lib"), tmp("badd-app"), tmp("badd-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    add(&s, "item0", 0);
    let wrong = |_: &[u8]| Some(DumpMeta { docs: 99, sum: "x".into() });
    let rep = s.backup_to(&b, &BackupOptions { open_dump: Some(&wrong), ..bo(0, "") }).unwrap();
    assert!(!rep.ok() && !rep.state_ok);
    assert!(!b.join("gens").exists() && !b.join("backup.json").exists() && !original_path(&b, "item0").exists());
    // A dump that leaves records out and says so is fine; one that loses some without saying is not.
    let lossy = |i: &backup::DumpIn| {
        let mut o = fake_dump(i)?;
        o.docs -= 1;
        Ok(o)
    };
    assert!(!s.backup_to(&b, &BackupOptions { dump: Some(&lossy), ..bo(0, "") }).unwrap().state_ok);
}

/// A folder of the old format becomes the new one by its first good backup: the key files go.
#[test]
fn an_old_format_folder_loses_its_key_files_after_the_first_new_backup() {
    let (d, app, b) = (tmp("conv-lib"), tmp("conv-app"), tmp("conv-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    for i in 0..3 {
        add(&s, &format!("item{i}"), i);
    }
    std::fs::write(d.join("keyring.json"), b"{}").unwrap();
    s.backup_to_legacy(&b, &BackupOptions::default()).unwrap();
    for f in ["keys.json", "keyring.json", "library.json"] {
        assert!(b.join(f).exists(), "the old format has {f}");
    }
    assert!(!backup::is_new_format(&b));
    // No password opens this backup's key yet: the old format's files stay, and follow the library.
    add(&s, "item3", 3);
    let rep = s.backup_to(&b, &bo(0, "")).unwrap();
    assert!(rep.ok() && rep.legacy_written && !rep.legacy_removed && rep.copied == 1 && rep.unchanged == 3, "{rep:?}");
    for f in ["keys.json", "keyring.json", "library.json"] {
        assert!(b.join(f).exists(), "{f} stays while no password opens the key");
    }
    assert_eq!(digest(&ro(&b)), digest(&s), "the old format's copy is the library as of this backup");
    add(&s, "item4", 4);
    s.backup_to(&b, &bo(1, "")).unwrap();
    assert_eq!(digest(&ro(&b)), digest(&s));
    // The first backup of a key a password opens: they go.
    let rep = s.backup_to(&b, &bw(2)).unwrap();
    assert!(rep.ok() && rep.legacy_removed && !rep.legacy_written && rep.copied == 0, "{rep:?}");
    for f in ["keys.json", "keyring.json", "library.json", "journal.jsonl", "graves.json", "library.json.bak"] {
        assert!(!b.join(f).exists(), "{f} is gone");
    }
    assert!(backup::is_new_format(&b));
    // A new folder is the same: with no password for the key, the old format's files are there too.
    let fresh = tmp("conv-fresh");
    let rep = s.backup_to(&fresh, &bo(0, "")).unwrap();
    assert!(rep.ok() && rep.legacy_written, "{rep:?}");
    for f in ["keys.json", "library.json"] {
        assert!(fresh.join(f).exists(), "{f}");
    }
    assert_eq!(digest(&ro(&fresh)), digest(&s));
    // Another library's folder is not taken over.
    let other = tmp("conv-other");
    let s2 = Store::create(&tmp("conv-lib2"), &tmp("conv-app2"), "lib2", &keys(), opts()).unwrap();
    assert!(s2.backup_to(&b, &bo(0, "")).is_err());
    assert!(s2.backup_to(&other, &bo(0, "")).is_ok());
}

/// A new library is built behind a mark: until `finish_building` the folder opens as nothing
/// (a stop at any point leaves no half library), afterwards as an ordinary library.
#[test]
fn a_library_being_built_is_no_library_until_it_is_finished() {
    let (d, app) = (tmp("build-lib"), tmp("build-app"));
    let s = Store::create_building(&d, &app, "lib1", &keys(), opts()).unwrap();
    assert!(d.join(BUILDING).exists() && d.join("library.json").exists());
    add(&s, "item1", 1);
    s.flush_now().unwrap();
    // Another open (a later start after a stop here) is refused, read-only too.
    assert!(matches!(Store::open_read_only(&d, opts()), Err(Error::Unfinished)));
    s.close().unwrap();
    assert!(matches!(Store::open(&d, &app, opts()), Err(Error::Unfinished)));
    // The builder finishing it.
    let (d2, app2) = (tmp("build-lib2"), tmp("build-app2"));
    let s2 = Store::create_building(&d2, &app2, "lib2", &keys(), opts()).unwrap();
    add(&s2, "item1", 1);
    s2.finish_building().unwrap();
    assert!(!d2.join(BUILDING).exists());
    s2.close().unwrap();
    let s3 = Store::open(&d2, &app2, opts()).unwrap();
    assert!(s3.with(|r| r.record("item1").is_some_and(|x| x.is_live())));
    assert!(s3.has_blob("item1", BlobKind::Original) && s3.has_blob("item1", BlobKind::Thumb));
}

/// The previews of a backup folder (and of a store folder) are read sealed, as they were written.
#[test]
fn previews_of_a_folder_are_read_as_written() {
    let (d, app, b) = (tmp("pv-lib"), tmp("pv-app"), tmp("pv-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    for i in 0..3 {
        add(&s, &format!("item{i}"), i);
    }
    s.backup_to(&b, &bo(0, "")).unwrap();
    let p = backup::Previews::open(&b).unwrap();
    assert!(p.has("item2") && !p.has("item9"));
    assert_eq!(p.get("item2").unwrap(), vec![3u8; 102]);
    assert!(backup::Previews::open(&tmp("pv-none")).is_none());
}

// ---------------------------------------------------------------- a mass change pins the generation before it

/// The documents of two fake dumps compared by id, as the session's diff does for the real ones.
fn fake_diff(prev: &[u8], new: &[u8]) -> Option<gens::DumpDiff> {
    let read = |b: &[u8]| serde_json::from_slice::<Vec<(String, String, String)>>(b).ok().map(|v| v.into_iter().map(|(id, _, t)| (id, t)).collect::<BTreeMap<_, _>>());
    let (p, n) = (read(prev)?, read(new)?);
    Some(gens::DumpDiff { changed: p.iter().filter(|(id, t)| n.get(*id) != Some(*t)).count() as u64, total: p.len() as u64 })
}

fn bd(day_no: i64) -> BackupOptions<'static> {
    BackupOptions { diff: Some(&fake_diff), ..bo(day_no, "") }
}

fn many(s: &Store, n: usize, text: &str) {
    let ops: Vec<Op> = (0..n).map(|i| put(&format!("doc{i:05}"), &format!("{text} {i}"))).collect();
    s.commit(&ops).unwrap();
}

fn pinned_of(b: &Path) -> BTreeMap<String, u64> {
    backup::manifest(b).unwrap().pinned
}

/// 2000 of 2100 documents overwritten: the generation before is pinned, stays through 60 days of
/// backups of the damaged state, and goes 90 days after it was pinned.
#[test]
fn a_mass_overwrite_pins_the_generation_before_it_for_90_days() {
    let (d, app, b) = (tmp("pin-lib"), tmp("pin-app"), tmp("pin-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    many(&s, 2100, "mine");
    let r0 = s.backup_to(&b, &bd(0)).unwrap();
    assert!(r0.ok() && r0.pinned.is_empty() && r0.docs == 2100, "{r0:?}");
    // A stolen phone overwrites 2000 of them.
    many(&s, 2000, "overwritten");
    let r1 = s.backup_to(&b, &bd(1)).unwrap();
    let (day0, day1) = (gens::day_name(20_000), gens::day_name(20_001));
    assert!(r1.ok() && r1.pinned == day0 && r1.changed == 2000, "{r1:?}");
    let until = (20_001 * DAY + 12 * 3600 * 1000) + gens::PIN_MS;
    assert_eq!(pinned_of(&b), BTreeMap::from([(day0.clone(), until)]));
    // Days of the damaged state, daily: the pin stays, and nothing else is pinned.
    for day in 2..=90 {
        let r = s.backup_to(&b, &bd(day)).unwrap();
        assert!(r.ok() && r.pinned.is_empty() && r.changed == 0, "day {day}: {r:?}");
        assert!(days_in(&b).contains(&day0), "day {day}: the generation before the overwrite is still there");
        if day == 62 {
            // Past the 60 days the retention rule alone would have kept only a week and four weeks.
            assert!(!days_in(&b).contains(&day1), "the damaged one is not pinned (its week's newest day is another)");
            let g = fake_open(&backup::read_gen(&b, &day0).unwrap()).unwrap();
            assert_eq!(g.docs, 2100);
            let docs: Vec<(String, String, String)> = serde_json::from_slice(&backup::read_gen(&b, &day0).unwrap()).unwrap();
            assert!(docs.iter().all(|x| x.2.starts_with("mine")), "the pinned generation holds the state before the overwrite");
        }
    }
    assert!(pinned_of(&b).contains_key(&day0));
    // 90 days after it was pinned it is released, and goes by the retention rule.
    let r = s.backup_to(&b, &bd(91)).unwrap();
    assert!(r.ok() && r.gens_removed >= 1, "{r:?}");
    assert!(!days_in(&b).contains(&day0) && pinned_of(&b).is_empty());
}

/// Ordinary editing pins nothing; a mass change is a thousand and a fifth of the documents.
#[test]
fn ordinary_edits_pin_nothing() {
    let (d, app, b) = (tmp("nopin-lib"), tmp("nopin-app"), tmp("nopin-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    many(&s, 2100, "mine");
    s.backup_to(&b, &bd(0)).unwrap();
    many(&s, 10, "edited");
    let r = s.backup_to(&b, &bd(1)).unwrap();
    assert!(r.ok() && r.pinned.is_empty() && r.changed == 10, "{r:?}");
    // 1000 changed is not over 1000.
    many(&s, 1000, "more");
    let r = s.backup_to(&b, &bd(2)).unwrap();
    assert!(r.pinned.is_empty() && r.changed == 1000, "{r:?}");
    // 1100 are, though that is not a fifth of a library of 6000: pinned only when both.
    s.commit(&(2100..6000).map(|i| put(&format!("doc{i:05}"), "x")).collect::<Vec<_>>()).unwrap();
    s.backup_to(&b, &bd(3)).unwrap();
    many(&s, 1100, "third");
    let r = s.backup_to(&b, &bd(4)).unwrap();
    assert!(r.pinned.is_empty() && r.changed == 1100, "{r:?}");
    assert!(pinned_of(&b).is_empty());
    // A first backup, and one that did not change anything, pin nothing.
    let s2 = Store::create(&tmp("nopin-lib2"), &tmp("nopin-app2"), "lib2", &keys(), opts()).unwrap();
    many(&s2, 2100, "a");
    assert!(s2.backup_to(&tmp("nopin-dest2"), &bd(0)).unwrap().pinned.is_empty());
    // Without a diff function the documents say nothing.
    many(&s, 2000, "overwritten");
    assert!(s.backup_to(&b, &bo(5, "")).unwrap().pinned.is_empty());
}

/// More than 100 originals replaced by one backup pins the generation before it, and the originals
/// that generation points at stay as long as it is pinned.
#[test]
fn replaced_originals_pin_too_and_the_pinned_generation_keeps_its_originals() {
    let (d, app, b) = (tmp("pino-lib"), tmp("pino-app"), tmp("pino-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    for i in 0..120 {
        add(&s, &format!("item{i:03}"), i);
    }
    let before: Vec<u8> = std::fs::read(original_path(&d, "item000")).unwrap();
    s.backup_to(&b, &bd(0)).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    // 100 replaced: not over the line.
    for i in 0..100 {
        s.put_original(&format!("item{i:03}"), &mut &vec![9u8; 500 + i][..]).unwrap();
    }
    let r = s.backup_to(&b, &bd(1)).unwrap();
    assert!(r.ok() && r.old_moved == 100 && r.pinned.is_empty(), "{r:?}");
    std::thread::sleep(Duration::from_millis(20));
    // 101 more (a new file each): over it.
    for i in 0..101 {
        s.put_original(&format!("item{i:03}"), &mut &vec![7u8; 900 + i][..]).unwrap();
    }
    let r = s.backup_to(&b, &bd(2)).unwrap();
    let (day0, day1) = (gens::day_name(20_000), gens::day_name(20_001));
    assert!(r.ok() && r.old_moved == 101 && r.pinned == day1, "the generation before this backup is pinned: {r:?}");
    for day in 3..=89 {
        s.backup_to(&b, &bd(day)).unwrap();
        // The pinned generation of day 1 was taken before the second replacement: the first replacement's covered
        // copy of item000 is what it needs (its own copy of the file was the first replacement's).
        assert!(days_in(&b).contains(&day1), "day {day}");
        assert!(backup::old_copies(&b, "item000").iter().any(|c| std::fs::read(&c.1).unwrap().len() == 500), "day {day}: the original day 1 points at is still there");
        assert!(backup::manifest(&b).unwrap().old.keys().all(|n| backup::old_copies(&b, &gens::parse_old(n).unwrap().0).iter().any(|c| c.1.ends_with(n))));
    }
    assert!(!days_in(&b).contains(&day0), "the generation of day 0 was not pinned and went");
    assert_eq!(before.len(), 1000);
    // Released with the pin 90 days after day 2: the covered originals no generation needs go with it.
    s.backup_to(&b, &bd(92)).unwrap();
    assert!(!days_in(&b).contains(&day1) && pinned_of(&b).is_empty());
    assert!(backup::old_copies(&b, "item000").is_empty(), "{:?}", backup::old_copies(&b, "item000"));
}

/// A person pins a day and releases it; the pin of a day with no generation is refused.
#[test]
fn a_person_pins_and_releases_a_generation() {
    let (d, app, b) = (tmp("pinp-lib"), tmp("pinp-app"), tmp("pinp-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    add(&s, "item0", 0);
    s.backup_to(&b, &bd(0)).unwrap();
    let day0 = gens::day_name(20_000);
    assert_eq!(backup::set_pinned(&b, &day0, true).unwrap(), Some(0));
    assert!(backup::set_pinned(&b, &gens::day_name(19_000), true).is_err(), "no generation of that day");
    assert!(backup::set_pinned(&b, "../keys", true).is_err() && backup::set_pinned(&tmp("pinp-none"), &day0, true).is_err());
    for day in 1..=100 {
        s.backup_to(&b, &bd(day)).unwrap();
    }
    assert!(days_in(&b).contains(&day0), "a person's pin has no end");
    // A mass change that pins it again does not turn that pin into a 90-day one.
    many(&s, 2000, "x");
    s.backup_to(&b, &bd(101)).unwrap();
    many(&s, 2000, "y");
    let r = s.backup_to(&b, &bd(102)).unwrap();
    assert_eq!(r.pinned, gens::day_name(20_101), "{r:?}");
    assert_eq!(pinned_of(&b).get(&day0), Some(&0));
    assert_eq!(backup::set_pinned(&b, &day0, false).unwrap(), None);
    s.backup_to(&b, &bd(103)).unwrap();
    assert!(!days_in(&b).contains(&day0), "released: it goes by the retention rule");
    assert!(backup::set_pinned(&b, &day0, false).is_ok(), "releasing what is not pinned is fine");
}

/// The manifest keeps each generation's key seal, replaced with the generation of the same day.
#[test]
fn a_generation_keeps_its_key_seal_in_the_manifest() {
    let (d, app, b) = (tmp("seal-lib"), tmp("seal-app"), tmp("seal-dest"));
    let s = Store::create(&d, &app, "lib1", &keys(), opts()).unwrap();
    add(&s, "item0", 0);
    let seal = |t: &str| Some(gens::KeySeal { n: 1, eid: "e1".into(), sealed: t.into() });
    s.backup_to(&b, &BackupOptions { seal: seal("a"), ..bo(0, "") }).unwrap();
    s.backup_to(&b, &BackupOptions { seal: seal("b"), ..bo(1, "") }).unwrap();
    s.backup_to(&b, &bo(2, "")).unwrap();
    let mf = backup::manifest(&b).unwrap();
    let get = |n: i64| mf.gens[&gens::day_name(20_000 + n)].seal.clone();
    assert_eq!((get(0), get(1), get(2)), (seal("a"), seal("b"), None));
    s.backup_to(&b, &BackupOptions { seal: seal("c"), ..bo(1, "") }).unwrap();
    assert_eq!(backup::manifest(&b).unwrap().gens[&gens::day_name(20_001)].seal, seal("c"), "the same day's generation is replaced with its seal");
}
