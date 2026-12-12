//! "이 날짜로 되돌리기" and "백업에서 원본 채우기": a member
//! device that overwrote every record with the ceiling stamp and a new file key, the backup that holds the days
//! before, the disconnect and the restore; the originals alone; a closed locked folder; the plan as a pure function.

use crate::backup;
use crate::crypto::{self, Key};
use crate::restore::{plan, At, Now, RestoreError, Then};
use crate::safety_tests::{follow_from, hear, live, offer_member, png, sync2, wait_for, Tmp};
use crate::session::{item_op, ItemEdit, Session};
use gleanash_core::merge::{self, kind, AddRem, FolderDoc, ItemDoc};
use gleanash_core::{Op, Record, Version};
use gleanash_store::{original_path, BlobKind};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::AtomicBool;

const PW: &str = "password1";

fn days_ago(n: i64) -> String {
    (chrono::Local::now() - chrono::Duration::days(n)).format("%Y-%m-%d").to_string()
}

/// The largest stamp a clock can write (`core/src/hlc.rs`), by device `dev`: the clock that sees it ticks below it.
fn ceiling(dev: &str) -> String {
    format!("{:011x}{:04x}{dev}", 0xfff_ffff_ffffu64, 0xffffu32)
}

/// The merged documents of the live items and folders `s` can open, by record id.
fn docs(s: &Session) -> BTreeMap<String, Value> {
    let keys = s.keys();
    s.store().with(|rep| {
        rep.records()
            .filter(|r| r.is_live() && (r.kind == kind::ITEM || r.kind == kind::FOLDER))
            .filter_map(|r| {
                let mut open = |rec: &Record, v: &Version| s.open_ver(&keys, rec, v);
                let v = if r.kind == kind::ITEM {
                    serde_json::to_value(merge::merge_item(&merge::decode::<ItemDoc>(r, &mut open)?)?).ok()?
                } else {
                    serde_json::to_value(merge::merge_folder(&merge::decode::<FolderDoc>(r, &mut open)?)?).ok()?
                };
                Some((r.id.clone(), v))
            })
            .collect()
    })
}

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

fn quiet(_: &str, _: usize, _: usize) {}

/// What a stolen phone does: every readable record gets the ceiling stamp on every field, a tag, another name,
/// and (an item with a file) a new file key with a new sealed original. Returns the new originals, sealed.
fn overwrite_all(b: &Session, plain: &HashMap<String, Vec<u8>>) -> HashMap<String, Vec<u8>> {
    let keys = b.keys();
    let ceil = ceiling(&b.store().device());
    let mut thief = HashMap::new();
    let mut ops: Vec<Op> = vec![];
    for (id, v) in docs(b) {
        let is_item = b.store().with(|r| r.record(&id).is_some_and(|r| r.kind == kind::ITEM));
        if is_item {
            let mut d: ItemDoc = serde_json::from_value(v).unwrap();
            d.name = "pwned".into();
            d.h.values_mut().for_each(|s| *s = ceil.clone());
            d.h.insert("name".into(), ceil.clone());
            d.tags.insert("evil".into(), AddRem(ceil.clone(), None));
            if d.file.has_original() {
                let nk: Key = crypto::random();
                d.file.fk = crypto::b64e(&nk);
                thief.insert(id.clone(), crypto::seal_file(&nk, &id, "original", &plain[&id]));
            }
            ops.push(item_op(&keys, &id, &d, None).unwrap());
        } else {
            let mut d: FolderDoc = serde_json::from_value(v).unwrap();
            d.name = "pwned".into();
            d.h.values_mut().for_each(|s| *s = ceil.clone());
            d.h.insert("name".into(), ceil.clone());
            ops.push(Op::Put { id: id.clone(), kind: kind::FOLDER.into(), v: crypto::seal_record(&keys.dk, kind::FOLDER, &id, &serde_json::to_vec(&d).unwrap()), k: None });
        }
    }
    b.commit_with(|_| Ok::<_, String>(ops.clone())).unwrap().unwrap();
    b.refresh();
    for (id, bytes) in &thief {
        b.store().put_original(id, &mut &bytes[..]).unwrap();
    }
    thief
}

/// The generation of `day` of a backup folder, opened with a key `s` holds.
fn generation(s: &Session, dest: &std::path::Path, day: &str) -> backup::Dump {
    s.known_bks().iter().find_map(|k| backup::open_generation(dest, day, k).ok()).expect("a key this device holds opens the generation")
}

#[test]
fn restoring_undoes_what_a_member_device_overwrote() {
    let t = Tmp::new("restore-overwrite");
    let a = Session::create(&t.lib("a"), &t.app(), "L", PW).unwrap();
    let mut plain: HashMap<String, Vec<u8>> = HashMap::new();
    let mut ids = vec![];
    for i in 1..=4u8 {
        let it = a.add_file(&png(i), &format!("p{i}.png"), None, "").unwrap();
        plain.insert(it.id.clone(), png(i));
        ids.push(it.id);
    }
    let f = a.create_folder("Folder", None).unwrap();
    a.edit(&[ids[0].clone()], &ItemEdit { add_tags: vec!["blue".into()], star: Some(4), add_folders: vec![f.id.clone()], ..Default::default() }).unwrap();
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), PW).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), PW).unwrap();
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
    }
    // The generation of two days ago.
    let day0 = days_ago(2);
    let last = a.backup_now_day(None, &day0).unwrap();
    assert!(last.ok && last.gen == day0, "{last:?}");
    // Edits that come after it: a new item, a rename, a delete.
    let n1 = a.add_file(&png(9), "n1.png", None, "").unwrap();
    plain.insert(n1.id.clone(), png(9));
    a.edit(&[ids[1].clone()], &ItemEdit { name: Some("renamed after the backup".into()), ..Default::default() }).unwrap();
    a.edit(&[ids[3].clone()], &ItemEdit { trash: Some(true), ..Default::default() }).unwrap();
    a.empty_trash().unwrap();
    assert!(!live(&a, &ids[3]));
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
    }
    // B, the stolen phone, overwrites everything; A and C get it, and A the new originals.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let thief = overwrite_all(&b, &plain);
    assert_eq!(thief.len(), 4, "three old items and the new one");
    sync2(&b, &a);
    sync2(&b, &c);
    for (id, bytes) in &thief {
        a.store().put_original(id, &mut &bytes[..]).unwrap();
    }
    assert_eq!(a.library().item(&ids[0]).unwrap().name, "pwned");
    // A's backup of today holds the damage (and moves the good originals aside as `.old`).
    let today = backup::local_day();
    assert!(a.backup_now_day(None, &today).unwrap().ok);
    assert!(!gleanash_store::backup::old_copies(&dest, &ids[0]).is_empty(), "the covered original is kept");

    // The preview: blocked while B is a member, and today's copy cannot be used.
    let v = a.restore_plan(&day0, None).unwrap();
    let blocked = v.blocked.expect("B is still connected");
    assert_eq!(blocked.reason, "member");
    assert_eq!(blocked.devices.len(), 1);
    assert_eq!(blocked.devices[0].id, b.store().device());
    assert_eq!((v.revert, v.revive, v.newer_kept), (4, 1, 1), "three items and the folder, the deleted one, the new one");
    assert_eq!(v.originals_missing, 0);
    assert_eq!(a.restore_plan(&today, None).unwrap().blocked.unwrap().reason, "today");
    let e = a.restore_to(&day0, None, &no_cancel(), &quiet).unwrap_err();
    assert!(matches!(&e, RestoreError::Blocked(b) if b.reason == "member"), "{e}");
    assert!(matches!(a.restore_to(&today, None, &no_cancel(), &quiet), Err(RestoreError::Blocked(b)) if b.reason == "today"));
    assert_eq!(a.library().item(&ids[0]).unwrap().name, "pwned", "nothing was written");

    // A disconnects B; C follows.
    a.disconnect(a.removal_targets(&b.member_file().me(), false)).unwrap();
    assert_eq!(a.epoch_id().n, 1);
    let to = a.epoch_id();
    hear(&a, &c);
    follow_from(&a, &c, &to);
    wait_for("C follows", || c.member_idle() && c.member_file().follow.is_none());
    sync2(&a, &c);
    let v = a.restore_plan(&day0, None).unwrap();
    assert!(v.blocked.is_none(), "{:?}", v.blocked);
    assert_eq!((v.revert, v.revive, v.newer_kept, v.originals_missing, v.locked_skipped, v.unreadable), (4, 1, 1, 0, 0, 0));

    // The restore.
    let events = std::sync::Mutex::new(vec![]);
    let r = a.restore_to(&day0, None, &no_cancel(), &|p, d, n| events.lock().unwrap().push((p.to_string(), d, n))).unwrap();
    assert_eq!((r.reverted, r.revived, r.newer_kept, r.originals_filled, r.originals_missing), (4, 1, 1, 3, 0), "{r:?}");
    assert_eq!(r.before, today, "the state before is saved as today's generation");
    assert!(!r.text.is_empty());
    let ev = events.lock().unwrap();
    assert!(ev.iter().any(|e| e.0 == "backup") && ev.iter().any(|e| e.0 == "records") && ev.last().is_some_and(|e| e.0 == "done"), "{ev:?}");
    drop(ev);
    // The state before the restore is pinned: it is kept whatever its age.
    assert!(gleanash_store::backup::manifest(&dest).unwrap().pinned.contains_key(&today));
    // Every document is the generation's, ceiling stamps gone; what came after stays.
    let dump = generation(&a, &dest, &day0);
    let now = docs(&a);
    for d in dump.docs.iter().filter(|d| d.doc.is_some()) {
        assert_eq!(now.get(&d.id), d.doc.as_ref(), "{} is as the generation had it", d.id);
    }
    let restored: BTreeMap<&String, &Value> = now.iter().filter(|(id, _)| dump.docs.iter().any(|d| &d.id == *id)).collect();
    let all = serde_json::to_string(&restored).unwrap();
    assert!(!all.contains(&ceiling(&b.store().device())) && !all.contains("evil"), "no ceiling stamp is left in a restored document");
    assert!(live(&a, &n1.id) && a.library().item(&n1.id).unwrap().name == "pwned", "the record made since is left as it is");
    assert_eq!(a.library().item(&ids[1]).unwrap().name, "p2", "an edit after the date is undone with the rest of its record");
    assert!(live(&a, &ids[3]), "a record deleted since is alive again");
    // The originals open with the keys of the generation.
    for id in &ids {
        assert_eq!(a.read_file(id, "original").unwrap(), plain[id], "original of {id}");
    }
    assert!(a.store().has_blob(&ids[0], BlobKind::Thumb), "previews are back");
    // The third device gets the same.
    sync2(&a, &c);
    assert_eq!(docs(&c), docs(&a));
    assert!(a.store().with(|q| q.digest()) == c.store().with(|q| q.digest()));
    // The clock never saw the ceiling: an edit after the restore takes, a name and a removed tag too.
    a.edit(&[ids[0].clone()], &ItemEdit { name: Some("mine".into()), add_tags: vec!["fresh".into()], remove_tags: vec!["blue".into()], ..Default::default() }).unwrap();
    let it = a.library().item(&ids[0]).unwrap().clone();
    assert_eq!(it.name, "mine");
    assert!(it.tags.contains(&"fresh".to_string()) && !it.tags.contains(&"blue".to_string()), "{:?}", it.tags);
    sync2(&a, &c);
    assert_eq!(c.library().item(&ids[0]).unwrap().name, "mine");
    // The restore again finds the same records only as far as they changed since: the edit above.
    let again = a.restore_plan(&day0, None).unwrap();
    assert_eq!((again.revert, again.revive), (1, 0), "{again:?}");
}

/// A restore also works with the scrapbook password alone (the device holds no backup key of that epoch), and a wrong one is told.
#[test]
fn a_generation_opens_with_the_password() {
    let t = Tmp::new("restore-password");
    let a = Session::create(&t.lib("a"), &t.app(), "L", PW).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    let day0 = days_ago(1);
    assert!(a.backup_now_day(None, &day0).unwrap().ok);
    a.edit(&[x.id.clone()], &ItemEdit { name: Some("later".into()), ..Default::default() }).unwrap();
    assert_eq!(a.restore_plan(&day0, None).unwrap().revert, 1);
    let e = a.restore_plan(&days_ago(5), None).unwrap_err();
    assert!(e.to_string().contains(crate::i18n::tr("그 날짜의 사본이 없습니다")), "{e}");
    // A library of another scrapbook does not read a copy that is not its own.
    let other = Session::create(&t.lib("o"), &t.lib("o-app"), "O", PW).unwrap();
    assert!(other.set_backup(dest.to_str().unwrap(), "off").is_err());
    let r = a.restore_to(&day0, Some(PW), &no_cancel(), &quiet).unwrap();
    assert_eq!((r.reverted, r.revived), (1, 0));
    assert_eq!(a.library().item(&x.id).unwrap().name, "x");
}

/// The originals alone, from the backup folder: the archive PC is lost, a new PC is added from the phone.
#[test]
fn originals_are_filled_from_the_backup_on_a_new_pc() {
    let t = Tmp::new("restore-fill");
    let a = Session::create(&t.lib("a"), &t.app(), "L", PW).unwrap();
    let mut plain = HashMap::new();
    let mut ids = vec![];
    for i in 1..=4u8 {
        let it = a.add_file(&png(i), &format!("p{i}.png"), None, "").unwrap();
        plain.insert(it.id.clone(), png(i));
        ids.push(it.id);
    }
    let p = Session::create_joined(&t.lib("p"), &t.lib("p-app"), &offer_member(&a), PW).unwrap();
    sync2(&a, &p);
    sync2(&a, &p);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    assert!(a.backup_now().unwrap().ok);
    // The PC is lost. The phone adds a new PC the ordinary way: the records come, the originals do not.
    drop(a);
    let n = Session::create_joined(&t.lib("n"), &t.lib("n-app"), &offer_member(&p), PW).unwrap();
    sync2(&p, &n);
    sync2(&p, &n);
    assert_eq!(n.missing_originals().len(), 4);
    // One original is in the backup no more.
    std::fs::remove_file(original_path(&dest, &ids[3])).unwrap();
    assert!(n.fill_originals(None, None, &no_cancel(), &quiet).is_err(), "no backup folder chosen yet");
    n.set_backup(dest.to_str().unwrap(), "off").unwrap();
    let r = n.fill_originals(None, None, &no_cancel(), &quiet).unwrap();
    assert_eq!((r.filled, r.missing), (3, 1), "{r:?}");
    for id in &ids[..3] {
        assert_eq!(n.read_file(id, "original").unwrap(), plain[id]);
    }
    assert_eq!(n.missing_originals(), vec![ids[3].clone()]);
    // Again: nothing more to fill.
    let r = n.fill_originals(None, None, &no_cancel(), &quiet).unwrap();
    assert_eq!((r.filled, r.missing), (0, 1));
    // A copy that does not open with the record's key is never put in.
    let raw = std::fs::read(original_path(&dest, &ids[0])).unwrap();
    std::fs::write(original_path(&dest, &ids[3]), &raw).unwrap();
    let r = n.fill_originals(None, None, &no_cancel(), &quiet).unwrap();
    assert_eq!((r.filled, r.missing), (0, 1), "the original of another item does not open with this key");
    assert!(!n.store().has_blob(&ids[3], BlobKind::Original));
    // The same generation can be asked for (and checked) too.
    let day = backup::local_day();
    // The new PC may not hold the backup key (it joined before the key was made): the manifest's seal under
    // the library key opens it, else the password does.
    let held = n.candidate_bks(&dest);
    if held.is_empty() {
        assert!(matches!(n.fill_originals(Some(&day), None, &no_cancel(), &quiet), Err(RestoreError::Msg(m)) if m == crate::restore::text_password_needed()));
        assert!(matches!(n.fill_originals(Some(&day), Some("wrong-password"), &no_cancel(), &quiet), Err(RestoreError::Msg(m)) if m == crate::restore::text_wrong_password()));
    }
    let r = n.fill_originals(Some(&day), Some(PW), &no_cancel(), &quiet);
    assert!(r.is_ok(), "{:?}", r.err());
    assert!(n.fill_originals(Some(&days_ago(9)), None, &no_cancel(), &quiet).is_err());
}

/// A locked folder that is closed is skipped and counted; once it is open the restore writes it.
#[test]
fn a_closed_locked_folder_is_skipped_until_it_is_open() {
    let t = Tmp::new("restore-locked");
    let a = Session::create(&t.lib("a"), &t.app(), "L", PW).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let f = a.create_folder("Secret", None).unwrap();
    let s = a.add_file(&png(2), "secret.png", Some(&f.id), "").unwrap();
    a.lock_folder(&f.id, "folder-pw").unwrap();
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    let day0 = days_ago(1);
    assert!(a.backup_now_day(None, &day0).unwrap().ok);
    // After it: the plain item and the locked one are renamed, the folder is closed again.
    a.edit(&[x.id.clone()], &ItemEdit { name: Some("x2".into()), ..Default::default() }).unwrap();
    a.edit(&[s.id.clone()], &ItemEdit { name: Some("secret2".into()), ..Default::default() }).unwrap();
    a.relock(&f.id);
    let v = a.restore_plan(&day0, None).unwrap();
    assert_eq!((v.revert, v.revive, v.locked_skipped), (1, 0, 1), "{v:?}");
    let r = a.restore_to(&day0, None, &no_cancel(), &quiet).unwrap();
    assert_eq!((r.reverted, r.locked_skipped), (1, 1), "{r:?}");
    assert_eq!(a.library().item(&x.id).unwrap().name, "x");
    a.unlock_folder(&f.id, "folder-pw").unwrap();
    assert_eq!(a.library().item(&s.id).unwrap().name, "secret2", "the locked item was not touched");
    // Open: it is a record like another, sealed with the folder key again.
    let v = a.restore_plan(&day0, None).unwrap();
    assert_eq!((v.revert, v.locked_skipped), (1, 0), "{v:?}");
    let r = a.restore_to(&day0, None, &no_cancel(), &quiet).unwrap();
    assert_eq!(r.reverted, 1, "{r:?}");
    assert_eq!(a.library().item(&s.id).unwrap().name, "secret");
    let vers = a.store().with(|q| q.record(&s.id).unwrap().vers.clone());
    assert!(vers.len() == 1 && vers[0].k.is_some(), "one version, sealed with the folder key");
}

/// The restore commits are ordinary ones: one version per record (every sibling replaced), kept in the own-edit log.
#[test]
fn a_restore_is_an_ordinary_commit_that_replaces_the_siblings() {
    let t = Tmp::new("restore-siblings");
    let a = Session::create(&t.lib("a"), &t.app(), "L", PW).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), PW).unwrap();
    sync2(&a, &b);
    sync2(&a, &b);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    let day0 = days_ago(1);
    assert!(a.backup_now_day(None, &day0).unwrap().ok);
    // Concurrent edits: two siblings.
    a.edit(&[x.id.clone()], &ItemEdit { name: Some("by A".into()), ..Default::default() }).unwrap();
    b.edit(&[x.id.clone()], &ItemEdit { star: Some(3), ..Default::default() }).unwrap();
    sync2(&a, &b);
    assert_eq!(a.store().with(|q| q.record(&x.id).unwrap().vers.len()), 2);
    // B is a member who wrote after the date: blocked until it is disconnected.
    assert_eq!(a.restore_plan(&day0, None).unwrap().blocked.unwrap().reason, "member");
    a.disconnect(a.removal_targets(&b.member_file().me(), false)).unwrap();
    let log_before = a.store().log_len();
    let r = a.restore_to(&day0, None, &no_cancel(), &quiet).unwrap();
    assert_eq!(r.reverted, 1);
    assert_eq!(a.store().with(|q| q.record(&x.id).unwrap().vers.len()), 1, "one version again");
    assert_eq!(a.library().item(&x.id).unwrap().name, "x");
    assert_eq!(a.library().item(&x.id).unwrap().star, 0);
    assert!(a.store().log_len() > log_before, "the commit is in the own-edit log");
}

fn at(k: &str, id: &str) -> At {
    (k.to_string(), id.to_string())
}

/// The plan, as a function of two maps.
#[test]
fn the_plan_compares_documents() {
    let d = |n: &str| json!({"name": n});
    let mut then: BTreeMap<At, Then> = BTreeMap::new();
    let mut now: BTreeMap<At, Now> = BTreeMap::new();
    // Same: nothing. Different: revert. Dead now: revive.
    then.insert(at("i", "same"), Then::Doc(d("a")));
    now.insert(at("i", "same"), Now::Doc(d("a")));
    then.insert(at("i", "changed"), Then::Doc(d("a")));
    now.insert(at("i", "changed"), Now::Doc(d("b")));
    then.insert(at("f", "folder"), Then::Doc(d("a")));
    now.insert(at("f", "folder"), Now::Doc(d("b")));
    then.insert(at("i", "dead"), Then::Doc(d("a")));
    // Made since: left alone, counted. A locked item that moved, one that did not; one that cannot be read.
    now.insert(at("i", "new"), Now::Doc(d("n")));
    now.insert(at("i", "new-locked"), Now::Locked(vec!["x".into()]));
    then.insert(at("i", "lock-same"), Then::Locked(vec!["a".into(), "b".into()]));
    now.insert(at("i", "lock-same"), Now::Locked(vec!["a".into(), "b".into()]));
    then.insert(at("i", "lock-moved"), Then::Locked(vec!["a".into()]));
    now.insert(at("i", "lock-moved"), Now::Locked(vec!["z".into()]));
    then.insert(at("i", "lock-dead"), Then::Locked(vec!["a".into()]));
    then.insert(at("i", "broken-then"), Then::Unreadable);
    then.insert(at("i", "broken-now"), Then::Doc(d("a")));
    now.insert(at("i", "broken-now"), Now::Unreadable);
    let p = plan(&then, &now);
    let ids = |v: &[crate::restore::Step]| v.iter().map(|s| (s.kind.clone(), s.id.clone())).collect::<Vec<_>>();
    assert_eq!(ids(&p.revert), vec![at("f", "folder"), at("i", "changed")]);
    assert_eq!(ids(&p.revive), vec![at("i", "dead")]);
    assert_eq!(p.revert[1].doc, d("a"), "the generation's document is what is written");
    assert_eq!((p.newer_kept, p.locked_skipped, p.unreadable), (2, 2, 2));
    // A whole library that is the same: nothing to do.
    let same = plan(&then.iter().filter(|(_, t)| matches!(t, Then::Doc(_))).map(|(k, t)| (k.clone(), t.clone())).collect(), &BTreeMap::new());
    assert_eq!(same.revive.len(), 5, "everything in the generation is dead now");
    assert_eq!(plan(&BTreeMap::new(), &BTreeMap::new()), Default::default());
}

#[test]
fn the_state_before_a_restore_is_kept_and_a_cancelled_restore_stops_cleanly() {
    let t = Tmp::new("restore-cancel");
    let a = Session::create(&t.lib("a"), &t.app(), "L", PW).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    let day0 = days_ago(3);
    assert!(a.backup_now_day(None, &day0).unwrap().ok);
    a.edit(&[x.id.clone()], &ItemEdit { name: Some("later".into()), ..Default::default() }).unwrap();
    // Cancelled before the first batch: the state before was saved, nothing written.
    let r = a.restore_to(&day0, None, &AtomicBool::new(true), &quiet).unwrap();
    assert!(r.cancelled && r.reverted == 0 && !r.before.is_empty(), "{r:?}");
    assert_eq!(a.library().item(&x.id).unwrap().name, "later");
    // The pinned generation is today's: the state with the edit.
    let dump = generation(&a, &dest, &r.before);
    assert!(dump.docs.iter().any(|d| d.doc.as_ref().is_some_and(|v| v["name"] == "later")));
    // Run again: it finishes.
    let r = a.restore_to(&day0, None, &no_cancel(), &quiet).unwrap();
    assert!(!r.cancelled && r.reverted == 1);
    assert_eq!(a.library().item(&x.id).unwrap().name, "x");
    // Nothing differs now: nothing is saved or written.
    let r = a.restore_to(&day0, None, &no_cancel(), &quiet).unwrap();
    assert_eq!((r.reverted, r.revived), (0, 0));
}
