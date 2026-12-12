//! "Recently deleted" (OBLIGATIONS K-U1–U5):
//! captured where a record dies, rebuilt by every replay, cut where the
//! journal is cut, gone after the grace period, `forget` durable.

use super::*;
use std::sync::atomic::AtomicU64;

fn tmp(name: &str) -> PathBuf {
    super::tests::tmp(&format!("kept-{name}"))
}

const DAY: u64 = 24 * 3600 * 1000;

fn opts(clock: &Arc<AtomicU64>) -> Options {
    let c = clock.clone();
    Options { background: false, sync: false, clock: Arc::new(move || c.load(Ordering::SeqCst)), ..Options::default() }
}

fn keys() -> KeyBundle {
    KeyBundle { salt: "c2FsdA==".into(), iter: 600_000, wrapped_dk: "d3JhcHBlZA==".into(), ..Default::default() }
}

fn put(id: &str, v: &str) -> Op {
    Op::Put { id: id.into(), kind: ITEM.into(), v: v.into(), k: None }
}

fn del(id: &str) -> Op {
    Op::Delete { id: id.into() }
}

fn listed(s: &Store) -> Vec<(String, Vec<String>, u64)> {
    s.recently_deleted().into_iter().map(|k| (k.id, k.vers.into_iter().map(|v| v.v).collect(), k.at)).collect()
}

fn setup(name: &str) -> (PathBuf, PathBuf, Arc<AtomicU64>, Store) {
    let d = tmp(name);
    let app = tmp(&format!("{name}-app"));
    let clock = Arc::new(AtomicU64::new(1_000 * DAY));
    let s = Store::create(&d, &app, "lib1", &keys(), opts(&clock)).unwrap();
    (d, app, clock, s)
}

#[test]
fn a_delete_is_kept_with_its_last_versions_and_time() {
    let (d, app, clock, s) = setup("basic");
    s.commit(&[put("aaaa1", "one"), put("bbbb2", "two"), Op::Put { id: "dev1".into(), kind: "d".into(), v: "device".into(), k: None }]).unwrap();
    s.commit(&[put("aaaa1", "one-b")]).unwrap();
    clock.store(1_001 * DAY, Ordering::SeqCst);
    s.commit(&[del("aaaa1"), del("dev1")]).unwrap();
    assert_eq!(listed(&s), vec![("aaaa1".into(), vec!["one-b".into()], 1_001 * DAY)], "items and folders only, the last version");
    // Replayed from the journal (no snapshot since): the same list, same time.
    s.crash();
    clock.store(1_002 * DAY, Ordering::SeqCst);
    let s = Store::open(&d, &app, opts(&clock)).unwrap();
    assert_eq!(listed(&s), vec![("aaaa1".into(), vec!["one-b".into()], 1_001 * DAY)]);
    // And from a snapshot.
    s.compact().unwrap();
    drop(s);
    let s = Store::open(&d, &app, opts(&clock)).unwrap();
    assert_eq!(listed(&s), vec![("aaaa1".into(), vec!["one-b".into()], 1_001 * DAY)]);
    // After the grace period: gone, also after a reopen.
    clock.store(1_031 * DAY, Ordering::SeqCst);
    assert!(listed(&s).is_empty());
    drop(s);
    let s = Store::open(&d, &app, opts(&clock)).unwrap();
    assert!(listed(&s).is_empty());
}

/// A restore is a put after the delete: same id, a new dot. It hides the
/// entry; the record syncs as any edit, and a peer that holds the tomb takes it.
#[test]
fn restore_is_a_new_write_that_peers_take_over_their_tomb() {
    let (_d, _app, _clock, s) = setup("restore");
    let mut peer = Replica::new("lib1", "peer1");
    s.commit(&[put("aaaa1", "one")]).unwrap();
    s.flush_now().unwrap();
    peer.apply_delta(&s.delta_for(peer.vector()).unwrap()).unwrap();
    s.commit(&[del("aaaa1")]).unwrap();
    s.flush_now().unwrap();
    peer.apply_delta(&s.delta_for(peer.vector()).unwrap()).unwrap();
    assert!(!peer.record("aaaa1").unwrap().is_live(), "the peer holds the tomb");
    let k = s.kept("aaaa1").unwrap();
    let old_dot = k.vers[0].dot.clone();
    s.commit(&[put("aaaa1", &k.vers[0].v)]).unwrap();
    assert!(s.recently_deleted().is_empty(), "alive again: not listed");
    s.flush_now().unwrap();
    peer.apply_delta(&s.delta_for(peer.vector()).unwrap()).unwrap();
    let r = peer.record("aaaa1").unwrap();
    assert!(r.is_live() && r.vers[0].v == "one" && r.vers[0].dot != old_dot, "restored at the peer under a new dot; the old one stays dead");
    s.compact().unwrap();
    assert!(s.kept("aaaa1").is_none());
}

/// A delete received from another device is kept here too (restore on
/// another device than the one that deleted).
#[test]
fn a_received_delete_is_kept() {
    let (_d, _app, _clock, s) = setup("remote");
    let mut peer = Replica::new("lib1", "peer1");
    s.commit(&[put("aaaa1", "one")]).unwrap();
    s.flush_now().unwrap();
    peer.apply_delta(&s.delta_for(peer.vector()).unwrap()).unwrap();
    peer.delete("aaaa1").unwrap();
    s.apply_delta(&peer.delta_for(&s.hello().v).unwrap()).unwrap();
    assert_eq!(listed(&s).len(), 1);
    // A concurrent edit elsewhere (it did not see the delete) survives the
    // delete: the record is alive again here, not listed.
    let mut p3 = Replica::new("lib1", "peer3");
    p3.apply_delta(&s.delta_for(p3.vector()).unwrap_or_default()).ok();
    let mut p4 = Replica::new("lib1", "peer4");
    p4.put("aaaa1", ITEM, "concurrent", None).unwrap();
    s.apply_delta(&p4.delta_for(&s.hello().v).unwrap()).unwrap();
    assert!(listed(&s).is_empty());
    let _ = p3;
}

#[test]
fn forget_is_durable() {
    let (d, app, clock, s) = setup("forget");
    s.commit(&[put("aaaa1", "one"), put("bbbb2", "two")]).unwrap();
    s.commit(&[del("aaaa1"), del("bbbb2")]).unwrap();
    assert_eq!(s.forget_deleted(&["aaaa1".into(), "zzzz9".into()]).unwrap(), 1);
    assert_eq!(listed(&s).iter().map(|x| x.0.clone()).collect::<Vec<_>>(), vec!["bbbb2".to_string()]);
    s.crash();
    let s = Store::open(&d, &app, opts(&clock)).unwrap();
    assert_eq!(listed(&s).iter().map(|x| x.0.clone()).collect::<Vec<_>>(), vec!["bbbb2".to_string()]);
}

/// K-U1: cut the journal at every byte: the list is always the one of the
/// units before the cut (and so agrees with the records).
#[test]
fn every_cut_gives_the_list_of_a_prefix() {
    let (d, app, clock, s) = setup("cuts");
    s.commit(&[put("aaaa1", "one"), put("bbbb2", "two"), put("cccc3", "three")]).unwrap();
    s.compact().unwrap();
    let snap = std::fs::read(d.join("library.json")).unwrap();
    let mut states = vec![];
    let lens = |d: &Path| std::fs::metadata(d.join("journal.jsonl")).map(|m| m.len()).unwrap_or(0);
    states.push((lens(&d), vec![]));
    let steps: Vec<Box<dyn Fn(&Store)>> = vec![
        Box::new(|s: &Store| drop(s.commit(&[del("aaaa1")]).unwrap())),
        Box::new(|s: &Store| drop(s.commit(&[del("bbbb2")]).unwrap())),
        Box::new(|s: &Store| { s.forget_deleted(&["aaaa1".into()]).unwrap(); }),
        Box::new(|s: &Store| drop(s.commit(&[put("bbbb2", "two-back")]).unwrap())),
        Box::new(|s: &Store| drop(s.commit(&[del("cccc3"), del("bbbb2")]).unwrap())),
    ];
    for (i, f) in steps.iter().enumerate() {
        clock.store(1_000 * DAY + (i as u64 + 1) * 1000, Ordering::SeqCst);
        f(&s);
        let l: Vec<(String, Vec<String>, u64)> = listed(&s);
        states.push((lens(&d), l));
    }
    s.crash();
    let journal = std::fs::read(d.join("journal.jsonl")).unwrap();
    for cut in 0..=journal.len() {
        std::fs::write(d.join("library.json"), &snap).unwrap();
        std::fs::write(d.join("journal.jsonl"), &journal[..cut]).unwrap();
        let s = Store::open(&d, &app, opts(&clock)).unwrap();
        let want = &states.iter().rev().find(|(len, _)| *len as usize <= cut).unwrap().1;
        assert_eq!(&listed(&s), want, "cut at {cut}");
        s.crash();
    }
}

#[test]
fn caps_drop_the_oldest() {
    let mut k = KeepList::default();
    for i in 0..(kept::MAX_ENTRIES + 10) {
        let r = Record { id: format!("id{i:06}"), kind: "i".into(), vers: vec![gleanash_core::Version { dot: Dot::new("x".to_string(), i as u64 + 1), v: "v".into(), k: None, e: 0, ef: String::new() }], tombs: vec![] };
        k.capture(vec![Arc::new(r)], i as u64);
    }
    assert_eq!(k.len(), kept::MAX_ENTRIES);
    assert_eq!(k.overflowed, 10);
    assert!(k.get("id000000").is_none() && k.get(&format!("id{:06}", kept::MAX_ENTRIES + 9)).is_some());
}

/// Under write failure (no space) the list stays the list of what the
/// journal holds: a refused delete keeps nothing; the unsaved one is lost
/// with its delete if the app dies before it is written.
#[test]
fn no_space_keeps_list_and_journal_together() {
    let (d, app, clock, s) = setup("full");
    s.commit(&[put("aaaa1", "one"), put("bbbb2", "two")]).unwrap();
    s.flush_now().unwrap();
    space::limit(&d, 10);
    s.commit(&[del("aaaa1")]).unwrap(); // unsaved
    assert!(s.commit(&[del("bbbb2")]).unwrap_err().is_full());
    assert_eq!(listed(&s).iter().map(|x| x.0.clone()).collect::<Vec<_>>(), vec!["aaaa1".to_string()]);
    s.crash();
    space::limit(&d, u64::MAX);
    let s = Store::open(&d, &app, opts(&clock)).unwrap();
    assert!(listed(&s).is_empty());
    assert!(s.with(|r| r.record("aaaa1").unwrap().is_live()));
}
