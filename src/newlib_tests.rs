//! A new library from a backup or from the open library: the
//! same documents with their stamps, every original and preview, a locked folder still locked, a new library
//! id and key, the old room shut to the old devices, a second device that joins; the cases that write
//! nothing or leave no half library.

use crate::backup_tests::old_format_backup;
use crate::newlib::{self, Make, Source};
use crate::safety_tests::{offer_member, png, sync2, Tmp};
use crate::session::{ItemEdit, Locked, Session};
use gleanash_net::keys::RoomSecrets;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const PW: &str = "password1";
const NEW_PW: &str = "another password 2";

/// A library of two pictures (one tagged and starred), a deleted one, and a folder with a password holding one.
fn library(t: &Tmp) -> (Arc<Session>, Vec<String>) {
    let a = Session::create(&t.lib("pc"), &t.app(), "My scrapbook", PW).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let y = a.add_file(&png(4), "y.png", None, "").unwrap();
    let f = a.create_folder("Secret", None).unwrap();
    let s = a.add_file(&png(2), "secret.png", Some(&f.id), "").unwrap();
    a.lock_folder(&f.id, "folder-pw").unwrap();
    let gone = a.add_file(&png(3), "gone.png", None, "").unwrap();
    a.edit(&[x.id.clone()], &ItemEdit { add_tags: vec!["blue".into()], star: Some(4), annotation: Some("a note".into()), ..Default::default() }).unwrap();
    a.edit(&[gone.id.clone()], &ItemEdit { trash: Some(true), ..Default::default() }).unwrap();
    a.empty_trash().unwrap();
    (a, vec![x.id, s.id, f.id, y.id])
}

fn make(src: &Source, dir: &Path, app: &Path, password: &str) -> Result<(Arc<Session>, newlib::Made), String> {
    let cancel = AtomicBool::new(false);
    newlib::create(src, &Make { dir, app, password, cancel: &cancel, progress: &|_, _, _| {} })
}

/// The documents of a library as a dump would hold them, by id (field stamps included).
fn docs(s: &Arc<Session>) -> BTreeMap<String, String> {
    Source::from_session(s).unwrap().docs.iter().map(|d| (d.id.clone(), serde_json::to_string(d).unwrap())).collect()
}

fn files_in(d: &Path) -> Vec<String> {
    fn walk(d: &Path, out: &mut Vec<String>, root: &Path) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out, root);
            } else {
                out.push(p.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    let mut v = vec![];
    walk(d, &mut v, d);
    v.sort();
    v
}

#[test]
fn a_backup_becomes_a_library_of_its_own_with_everything_in_it() {
    let t = Tmp::new("nl-backup");
    let (a, ids) = library(&t);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    let last = a.backup_now().unwrap();
    assert!(last.ok && !last.password_needed, "{last:?}");
    // What the backup would give: counts first (nothing is written).
    let src = Source::from_backup(None, &dest, None, PW).unwrap();
    let p = src.probe();
    assert_eq!((p.items, p.folders, p.locked_items, p.originals, p.originals_here, p.originals_missing), (3, 1, 1, 2, 2, 0), "{p:?}");
    assert_eq!(p.name, "My scrapbook");
    // A new library, with another password.
    let (n, made) = make(&src, &t.lib("new"), &t.lib("new-app"), NEW_PW).unwrap();
    assert_eq!((made.items, made.folders, made.originals, made.originals_missing, made.skipped), (3, 1, 3, 0, 0), "{made:?}");
    assert!(made.previews >= 3, "{made:?}");
    assert!(!t.lib("new").join(gleanash_store::BUILDING).exists(), "the mark is off");
    // The same documents, field stamps included; the library is a new one.
    assert_eq!(docs(&n), docs(&a), "the same documents");
    assert_ne!(n.lib_id(), a.lib_id(), "a new library id");
    assert_ne!(n.dk(), a.dk(), "a new library key");
    assert_ne!(n.store().keys().unwrap().wrapped_dk, a.store().keys().unwrap().wrapped_dk);
    assert!(gleanash_core::member::is_current_lib(&n.lib_id()));
    assert_eq!(n.library().name, "My scrapbook");
    let lib = n.library();
    let x = lib.item(&ids[0]).unwrap();
    assert_eq!((x.name.as_str(), x.star, x.annotation.as_str(), x.tags.clone()), ("x", 4, "a note", vec!["blue".to_string()]));
    // Every original and preview opens (sealed under the file keys the documents hold: not sealed again).
    for (id, seed) in [(&ids[0], 1u8), (&ids[3], 4)] {
        assert_eq!(n.read_file(id, "original").unwrap(), png(seed));
        assert!(!n.read_file(id, "thumb").unwrap().is_empty());
        assert_eq!(a.read_file(id, "thumb").unwrap(), n.read_file(id, "thumb").unwrap());
    }
    // The locked folder is locked still, and opens with the folder's password.
    assert!(n.info().hidden > 0 || n.library().item(&ids[1]).is_none(), "the locked item is not shown");
    assert!(n.library().folders.iter().any(|f| f.id == ids[2] && f.lock.is_some()));
    n.unlock_folder(&ids[2], "folder-pw").unwrap();
    assert_eq!(n.library().item(&ids[1]).unwrap().name, "secret");
    assert_eq!(n.read_file(&ids[1], "original").unwrap(), png(2));
    assert!(n.unlock_folder(&ids[2], "wrong").is_err());
    // The room: secrets of the old library do not open the new one, and the other way round.
    let (ra, rn) = (RoomSecrets::from_dk(&a.dk()), RoomSecrets::from_dk(&n.dk()));
    assert_ne!(ra.room, rn.room, "another room");
    assert!(ra != rn);
    // The new password opens the folder; the old one (not the same) does not.
    drop(n);
    let l = Locked::open(&t.lib("new"), &t.lib("new-app")).unwrap();
    assert!(l.key_for(NEW_PW).is_ok() && l.key_for(PW).is_err());
    // The old library is as it was: its devices stay in the old room.
    assert!(a.library().item(&ids[0]).is_some());
}

/// A backup made with no password given keeps the old format's files beside its generations: no
/// password opens a generation, so the new library is made from the old copy with the library's password;
/// once a generation opens (the password given), the generation is the source.
#[test]
fn a_backup_made_without_the_password_still_becomes_a_new_library() {
    let t = Tmp::new("nl-nopw");
    let (a, ids) = library(&t);
    let dest = t.lib("backup");
    a.set_backup(dest.to_str().unwrap(), "off").unwrap();
    let last = a.backup_now().unwrap();
    assert!(last.ok && last.password_needed, "{last:?}");
    assert!(dest.join("library.json").exists() && dest.join("gens").exists());
    assert_eq!(Source::from_backup(None, &dest, None, "wrong password").err().as_deref(), Some("비밀번호가 틀렸습니다"));
    let src = Source::from_backup(None, &dest, None, PW).unwrap();
    assert!(src.gen.is_empty(), "the old copy: no generation");
    let (n, made) = make(&src, &t.lib("new"), &t.lib("new-app"), NEW_PW).unwrap();
    assert_eq!((made.items, made.originals), (3, 3), "{made:?}");
    assert_eq!(docs(&n), docs(&a));
    assert_eq!(n.read_file(&ids[0], "original").unwrap(), png(1));
    n.unlock_folder(&ids[2], "folder-pw").unwrap();
    assert_eq!(n.read_file(&ids[1], "original").unwrap(), png(2));
    // With the library open (this is its backup): what it knows opens the generation, no password needed.
    let known = Source::from_backup(Some(&a), &dest, None, "").unwrap();
    assert_eq!(known.gen, chrono::Local::now().format("%Y-%m-%d").to_string());
    // The password given: the next backup is of a key a password opens, and the generation is the source.
    assert!(a.backup_now_with(Some(PW)).unwrap().ok);
    let src = Source::from_backup(None, &dest, None, PW).unwrap();
    assert!(!src.gen.is_empty());
}

#[test]
fn a_second_device_joins_the_new_library_and_syncs() {
    let t = Tmp::new("nl-join");
    let (a, ids) = library(&t);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    assert!(a.backup_now().unwrap().ok);
    // The same password for the new library is fine.
    let src = Source::from_backup(None, &dest, Some(&chrono::Local::now().format("%Y-%m-%d").to_string()), PW).unwrap();
    let (n, _) = make(&src, &t.lib("new"), &t.lib("new-app"), PW).unwrap();
    let phone = Session::create_joined(&t.lib("phone"), &t.lib("phone-app"), &offer_member(&n), PW).unwrap();
    sync2(&n, &phone);
    sync2(&n, &phone);
    assert_eq!(phone.library().item(&ids[0]).unwrap().name, "x");
    assert_eq!(n.store().with(|r| r.digest()), phone.store().with(|r| r.digest()));
    // A phone of the old library is not a member of the new one: its codes name another library.
    let old_phone = Session::create_joined(&t.lib("old-phone"), &t.lib("old-phone-app"), &offer_member(&a), PW).unwrap();
    assert_ne!(old_phone.lib_id(), n.lib_id());
    assert_ne!(RoomSecrets::from_dk(&old_phone.dk()).room, RoomSecrets::from_dk(&n.dk()).room);
    // The new library goes on: an edit and the phone sees it.
    n.edit(&[ids[0].clone()], &ItemEdit { name: Some("renamed".into()), ..Default::default() }).unwrap();
    sync2(&n, &phone);
    assert_eq!(phone.library().item(&ids[0]).unwrap().name, "renamed");
}

#[test]
fn a_wrong_password_a_full_folder_or_a_stop_leaves_nothing_behind() {
    let t = Tmp::new("nl-nothing");
    let (a, _) = library(&t);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    assert!(a.backup_now().unwrap().ok);
    let before = files_in(&dest);
    // A wrong password: no source, nothing written (the target folder is not even made).
    assert_eq!(Source::from_backup(None, &dest, None, "wrong password").err().as_deref(), Some("비밀번호가 틀렸습니다"));
    assert!(!t.lib("new").exists());
    // A folder that is not a backup.
    std::fs::create_dir_all(t.lib("notbackup")).unwrap();
    assert!(Source::from_backup(None, &t.lib("notbackup"), None, PW).is_err());
    let src = Source::from_backup(None, &dest, None, PW).unwrap();
    // Not empty: refused; what is in it stays.
    std::fs::create_dir_all(t.lib("full")).unwrap();
    std::fs::write(t.lib("full").join("mine.txt"), b"mine").unwrap();
    let e = make(&src, &t.lib("full"), &t.lib("app2"), NEW_PW).err().unwrap();
    assert!(e.contains("비어"), "{e}");
    assert_eq!(files_in(&t.lib("full")), vec!["mine.txt".to_string()]);
    // A file instead of a folder; a folder inside the backup or over it; a short password.
    assert!(make(&src, &t.lib("full").join("mine.txt"), &t.lib("app2"), NEW_PW).is_err());
    assert!(make(&src, &dest.join("inside"), &t.lib("app2"), NEW_PW).is_err());
    assert!(make(&src, t.lib("backup-parent").as_path(), &t.lib("app2"), "short").is_err());
    // A stop (the cancel switch) in the middle: the folder is empty again, as it was (here: missing).
    let cancel = AtomicBool::new(false);
    let r = newlib::create(&src, &Make { dir: &t.lib("new"), app: &t.lib("app2"), password: NEW_PW, cancel: &cancel, progress: &|_, done, _| {
        if done == 0 {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    } });
    assert_eq!(r.err().as_deref(), Some("취소했습니다"));
    assert!(!t.lib("new").exists() || files_in(&t.lib("new")).is_empty(), "{:?}", files_in(&t.lib("new")));
    // An empty folder that was there stays, empty.
    std::fs::create_dir_all(t.lib("empty")).unwrap();
    let cancel = AtomicBool::new(false);
    let r = newlib::create(&src, &Make { dir: &t.lib("empty"), app: &t.lib("app2"), password: NEW_PW, cancel: &cancel, progress: &|_, done, _| {
        if done == 0 {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    } });
    assert!(r.is_err());
    assert!(t.lib("empty").exists() && files_in(&t.lib("empty")).is_empty());
    // The backup was never touched.
    assert_eq!(files_in(&dest), before);
    // The work that is cut short by a stop of the program (no clean-up): the folder opens as nothing.
    let s = Session::create_building(&t.lib("cut"), &t.lib("app3"), "x", NEW_PW).unwrap();
    s.add_file(&png(9), "z.png", None, "").unwrap();
    s.store().flush_now().unwrap();
    drop(s);
    let e = Locked::open(&t.lib("cut"), &t.lib("app3")).err().unwrap();
    assert!(e.contains("만들다 멈춘"), "{e}");
    assert!(make(&src, &t.lib("cut"), &t.lib("app3"), NEW_PW).err().unwrap().contains("만들다 멈춘"));
}

/// A backup keeps the original a later one replaced as a covered copy (`.old`): the original that opens
/// with the file key of the generation's document is the one taken.
#[test]
fn an_original_that_does_not_open_with_the_documents_key_is_looked_for_among_the_covered_ones() {
    let t = Tmp::new("nl-old");
    let (a, ids) = library(&t);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    assert!(a.backup_now().unwrap().ok);
    // Later the original of x was replaced in the backup by another file (another key); the old one was moved aside.
    let bin = gleanash_store::original_path(&dest, &ids[0]);
    let old = bin.with_file_name(format!("{}.1000.old", ids[0]));
    std::fs::rename(&bin, &old).unwrap();
    std::fs::write(&bin, crate::crypto::seal_file(&crate::crypto::random(), &ids[0], "original", b"another picture")).unwrap();
    // And the original of y is gone from the backup altogether.
    std::fs::remove_file(gleanash_store::original_path(&dest, &ids[3])).unwrap();
    let src = Source::from_backup(None, &dest, None, PW).unwrap();
    let p = src.probe();
    assert_eq!((p.originals, p.originals_here, p.originals_missing), (2, 1, 1), "{p:?}");
    let (n, made) = make(&src, &t.lib("new"), &t.lib("new-app"), NEW_PW).unwrap();
    assert_eq!((made.originals, made.originals_missing), (2, 1), "{made:?}");
    assert_eq!(n.read_file(&ids[0], "original").unwrap(), png(1), "the covered copy, not the replacement");
    assert!(n.read_file(&ids[3], "original").is_err(), "no original, as in the backup");
    assert_eq!(n.library().item(&ids[3]).unwrap().name, "y", "the document is there");
    // A damaged original is no original: nothing broken is put into the library.
    let (n2, _) = {
        let bytes = std::fs::read(&old).unwrap();
        let mut bad = bytes.clone();
        let k = bad.len() / 2;
        bad[k] ^= 0xff;
        std::fs::write(&old, bad).unwrap();
        make(&Source::from_backup(None, &dest, None, PW).unwrap(), &t.lib("new2"), &t.lib("new-app2"), NEW_PW).unwrap()
    };
    assert!(n2.read_file(&ids[0], "original").is_err());
    assert!(!n2.store().has_blob(&ids[0], gleanash_store::BlobKind::Original), "a file that fails its key is not kept");
}

#[test]
fn a_backup_of_the_old_format_opens_with_the_library_password_and_is_not_changed() {
    let t = Tmp::new("nl-oldfmt");
    let (a, ids) = library(&t);
    let dest = t.lib("old-backup");
    old_format_backup(&a, &dest);
    let before: Vec<(String, u64)> = files_in(&dest).into_iter().map(|f| (f.clone(), std::fs::metadata(dest.join(&f)).unwrap().len())).collect();
    assert_eq!(Source::from_backup(None, &dest, None, "wrong password").err().as_deref(), Some("비밀번호가 틀렸습니다"));
    let src = Source::from_backup(None, &dest, None, PW).unwrap();
    assert_eq!(src.probe().items, 3);
    let (n, made) = make(&src, &t.lib("new"), &t.lib("new-app"), NEW_PW).unwrap();
    assert_eq!((made.items, made.originals), (3, 3), "{made:?}");
    assert_eq!(docs(&n), docs(&a));
    assert_ne!(n.lib_id(), a.lib_id());
    assert_eq!(n.read_file(&ids[0], "original").unwrap(), png(1));
    n.unlock_folder(&ids[2], "folder-pw").unwrap();
    assert_eq!(n.read_file(&ids[1], "original").unwrap(), png(2));
    // Nothing was written into the old backup (read-only), no room key was taken from it.
    let after: Vec<(String, u64)> = files_in(&dest).into_iter().map(|f| (f.clone(), std::fs::metadata(dest.join(&f)).unwrap().len())).collect();
    assert_eq!(before, after);
}

#[test]
fn the_open_library_moves_to_a_new_one_and_counts_the_originals_only_others_hold() {
    let t = Tmp::new("nl-move");
    let (a, ids) = library(&t);
    // Two records of another device arrive without their files (they stay on that device).
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), PW).unwrap();
    let r1 = b.add_file(&png(7), "far1.png", None, "").unwrap();
    let r2 = b.add_file(&png(8), "far2.png", None, "").unwrap();
    sync2(&b, &a);
    let src = Source::from_session(&a).unwrap();
    let p = src.probe();
    assert_eq!((p.items, p.originals, p.originals_here, p.originals_missing, p.locked_items), (5, 4, 2, 2, 1), "{p:?}");
    let (n, made) = make(&src, &t.lib("moved"), &t.lib("moved-app"), NEW_PW).unwrap();
    assert_eq!((made.items, made.originals, made.originals_missing), (5, 3, 2), "{made:?}");
    assert_eq!(docs(&n), docs(&a), "the same content, stamps included");
    assert_ne!(n.lib_id(), a.lib_id());
    assert_ne!(n.dk(), a.dk());
    assert_eq!(n.read_file(&ids[0], "original").unwrap(), png(1));
    assert!(n.read_file(&r1.id, "original").is_err() && n.library().item(&r2.id).is_some(), "the document is there, the file is on the other device");
    assert_eq!(n.missing_originals().len(), 2);
    n.unlock_folder(&ids[2], "folder-pw").unwrap();
    assert_eq!(n.read_file(&ids[1], "original").unwrap(), png(2));
    // The old library stays as it is, with its own devices.
    assert_eq!(docs(&a).len(), 7, "the old library is whole: five items, a folder, its lock setting");
    sync2(&a, &b);
    assert!(b.library().item(&ids[0]).is_some());
    // The new one has no device but this one.
    assert_eq!(n.info_devices().len(), 1);
}
