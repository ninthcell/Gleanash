//! The content-only backup at the session: what a
//! generation holds and what it never holds, the backup key and the password, a password change on
//! another device, a disconnect, and the old format's folder.

use crate::backup::{backup_keys, generations, open_dump, open_generation, open_generation_with_password, Dump};
use crate::crypto;
use crate::safety_tests::{offer_member, png, sync2, Tmp};
use crate::session::{ItemEdit, Session};
use std::path::Path;
use std::sync::Arc;

const PW: &str = "password1";

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn files_under(d: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn doc_of<'a>(d: &'a Dump, id: &str) -> &'a crate::backup::DumpDoc {
    d.docs.iter().find(|x| x.id == id).unwrap_or_else(|| panic!("{id} is in the dump"))
}

/// A library with a picture, a locked folder with one, a tag, and a deleted one.
fn library(t: &Tmp) -> (Arc<Session>, Vec<String>) {
    let a = Session::create(&t.lib("pc"), &t.app(), "My scrapbook", PW).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let f = a.create_folder("Secret", None).unwrap();
    let s = a.add_file(&png(2), "secret.png", Some(&f.id), "").unwrap();
    a.lock_folder(&f.id, "folder-pw").unwrap();
    let gone = a.add_file(&png(3), "gone.png", None, "").unwrap();
    a.edit(&[x.id.clone()], &ItemEdit { add_tags: vec!["blue".into()], star: Some(4), ..Default::default() }).unwrap();
    a.edit(&[gone.id.clone()], &ItemEdit { trash: Some(true), ..Default::default() }).unwrap();
    a.empty_trash().unwrap();
    (a, vec![x.id, s.id, f.id, gone.id])
}

#[test]
fn a_generation_holds_content_and_no_key_of_the_room() {
    let t = Tmp::new("bk-content");
    let (a, ids) = library(&t);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    let last = a.backup_now().unwrap();
    assert!(last.ok && last.copied == 3 && last.gen == today() && last.docs > 0 && last.skipped == 0, "{last:?}");
    assert!(!last.password_needed, "the key is under the password");
    // No room key, no store state.
    for f in ["keys.json", "keyring.json", "library.json", "journal.jsonl", "graves.json"] {
        assert!(!dest.join(f).exists(), "{f} is not in a backup");
    }
    assert_eq!(generations(&dest).len(), 1);
    // Open with the key a member knows.
    let bk = a.current_bk().expect("the backup key was made");
    let d = open_generation(&dest, &today(), &bk).unwrap();
    assert_eq!((d.lib.as_str(), d.name.as_str()), (a.lib_id().as_str(), "My scrapbook"));
    let x = doc_of(&d, &ids[0]).doc.as_ref().unwrap();
    assert_eq!((x["name"].as_str(), x["star"].as_u64()), (Some("x"), Some(4)));
    assert!(x["_h"]["name"].as_str().is_some_and(|s| !s.is_empty()), "field stamps are in the document");
    assert!(x["_tags"]["blue"].is_array() || x["_tags"]["blue"].is_object(), "{x}");
    // The locked folder's item: sealed bytes and the vault key id; no name.
    let sec = doc_of(&d, &ids[1]);
    assert!(sec.doc.is_none() && !sec.sealed.is_empty() && sec.sealed.iter().all(|v| v.k.is_some()));
    assert!(d.docs.iter().any(|x| x.kind == "v"), "the lock setting");
    assert!(d.docs.iter().any(|x| x.kind == "f" && x.id == ids[2]), "the folder");
    // "최근 삭제": the deleted one's last document.
    let r = d.recent.iter().find(|r| r.id == ids[3]).expect("recently deleted");
    assert_eq!(r.doc.as_ref().unwrap()["name"].as_str(), Some("gone"));
    assert!(!d.docs.iter().any(|x| x.id == ids[3]), "a deleted item is not a document");
    // Nothing of the room, the devices or the members: no dot, no vector, no device or member record.
    assert!(d.docs.iter().all(|x| ["i", "f", "v"].contains(&x.kind.as_str())));
    let json = serde_json::to_string(&d).unwrap();
    assert!(!json.contains("\"dot\"") && !json.contains("wrapped_dk") && !json.contains("\"keys\""), "{}", &json[..json.len().min(200)]);
    // The library key is nowhere in the backup folder, raw or in base64 (the dump, the manifest, any file).
    let dk = a.dk();
    let (raw, b64) = (dk.to_vec(), crypto::b64e(&dk).into_bytes());
    let mut all = vec![];
    files_under(&dest, &mut all);
    for p in &all {
        let bytes = std::fs::read(p).unwrap();
        assert!(!contains(&bytes, &raw) && !contains(&bytes, &b64), "the library key is in {}", p.display());
    }
    let mf = gleanash_store::backup::manifest(&dest).unwrap();
    assert!(!serde_json::to_string(&mf).unwrap().contains(&a.store().keys().unwrap().wrapped_dk), "wrapped_dk is not in the manifest");
    // A sealed dump of another library, or under another key, does not open.
    let bytes = gleanash_store::backup::read_gen(&dest, &today()).unwrap();
    assert!(open_dump(&bk, &a.lib_id(), &bytes).is_some());
    assert!(open_dump(&crypto::random(), &a.lib_id(), &bytes).is_none());
    assert!(open_dump(&bk, "someotherlibrary", &bytes).is_none());
    // The sealed bytes show no name.
    assert!(!contains(&bytes, b"secret") && !contains(&bytes, b"My scrapbook"));
}

#[test]
fn the_password_opens_a_backup_once_the_key_is_under_it() {
    let t = Tmp::new("bk-password");
    let (a, ids) = library(&t);
    let dest = t.lib("backup");
    a.set_backup(dest.to_str().unwrap(), "off").unwrap();
    assert!(a.backup_now().unwrap().password_needed);
    assert!(open_generation_with_password(&dest, &today(), PW).is_err(), "no password has wrapped the key");
    // Until one has, the old format's copy (which the password opens) stays beside the generation, current.
    assert!(dest.join("library.json").exists() && dest.join("keys.json").exists());
    // A wrong password given is refused and nothing changes.
    assert!(a.backup_now_with(Some("wrong-password")).is_err());
    assert!(gleanash_store::backup::manifest(&dest).unwrap().bk.is_empty());
    // The right one: the same day's generation is replaced, and now it opens with the password.
    let last = a.backup_now_with(Some(PW)).unwrap();
    assert!(last.ok && !last.password_needed && last.copied == 0, "{last:?}");
    for f in ["keys.json", "keyring.json", "library.json", "journal.jsonl", "graves.json"] {
        assert!(!dest.join(f).exists(), "{f} goes with the first backup whose key a password opens");
    }
    let d = open_generation_with_password(&dest, &today(), PW).unwrap();
    assert_eq!(doc_of(&d, &ids[0]).doc.as_ref().unwrap()["name"], "x");
    assert!(open_generation_with_password(&dest, &today(), "another one").is_err());
    assert_eq!(generations(&dest).len(), 1, "the same day: one generation");
    // The library still opens with its password as before (the bundle only gained two fields).
    let keys = a.store().keys().unwrap();
    assert_eq!(crypto::open_bundle(PW, &keys), Some(a.dk()));
    assert_eq!(crypto::open_bundle_bk(PW, &keys), a.current_bk());
    // A password given again changes nothing: the entry is there once.
    a.backup_now_with(Some(PW)).unwrap();
    assert_eq!(gleanash_store::backup::manifest(&dest).unwrap().bk.len(), 1);
}

/// The phone changes the password; the PC's next backup opens with the old and the new one.
#[test]
fn a_password_change_on_another_device_opens_the_next_backup_with_both() {
    let t = Tmp::new("bk-change");
    let a = Session::create(&t.lib("pc"), &t.app(), "L", PW).unwrap();
    a.add_file(&png(1), "x.png", None, "").unwrap();
    let phone = Session::create_joined(&t.lib("phone"), &t.lib("phone-app"), &offer_member(&a), PW).unwrap();
    sync2(&a, &phone);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    sync2(&a, &phone);
    sync2(&a, &phone);
    assert!(!a.backup_now().unwrap().password_needed);
    assert!(open_generation_with_password(&dest, &today(), PW).is_ok());
    // The phone gets the bundle with the key, and changes the password: the key is wrapped under the new one, the same key.
    let bk = a.current_bk().unwrap();
    assert_eq!(phone.current_bk(), Some(bk), "the phone knows the key from the synced bundle");
    phone.change_password(PW, "a new password").unwrap();
    assert_eq!(phone.current_bk(), Some(bk));
    sync2(&phone, &a);
    sync2(&phone, &a);
    assert_eq!(crypto::open_bundle_bk("a new password", &a.store().keys().unwrap()), Some(bk), "the PC has the new bundle");
    // Until the PC backs up, the folder opens with the old password only.
    assert!(open_generation_with_password(&dest, &today(), "a new password").is_err());
    let last = a.backup_now().unwrap();
    assert!(last.ok && !last.password_needed, "{last:?}");
    assert_eq!(backup_keys(&dest, PW), vec![bk]);
    assert_eq!(backup_keys(&dest, "a new password"), vec![bk]);
    for pw in [PW, "a new password"] {
        assert!(open_generation_with_password(&dest, &today(), pw).is_ok(), "{pw}");
    }
    assert_eq!(gleanash_store::backup::manifest(&dest).unwrap().bk.len(), 2, "both entries, none removed");
    assert!(open_generation_with_password(&dest, &today(), "third").is_err());
    // The library itself opens with the new password and not the old.
    let keys = a.store().keys().unwrap();
    assert_eq!(crypto::open_bundle("a new password", &keys), Some(a.dk()));
    assert!(crypto::open_bundle(PW, &keys).is_none());
}

/// A disconnect gives the new generation a new key; the disconnected device knew the old one.
#[test]
fn a_disconnect_gives_the_new_generation_a_new_backup_key() {
    let t = Tmp::new("bk-disconnect");
    let a = Session::create(&t.lib("pc"), &t.app(), "L", PW).unwrap();
    a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), PW).unwrap();
    sync2(&a, &b);
    sync2(&a, &b);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    let bk0 = a.current_bk().unwrap();
    assert!(a.backup_now().unwrap().ok);
    sync2(&a, &b);
    sync2(&a, &b);
    assert_eq!(b.current_bk(), Some(bk0), "the device to be disconnected knows it");
    a.disconnect(a.removal_targets(&b.member_file().me(), false)).unwrap();
    assert_eq!(a.epoch_id().n, 1);
    let bk1 = a.current_bk().expect("the new generation has a key");
    assert_ne!(bk0, bk1);
    // The record that holds it is sealed under the new library key: the old key does not open it.
    let at = a.epoch_id();
    let sealed = a.library_doc().unwrap().get(&crypto::bk_field(&at.id)).and_then(|v| v.as_str().map(String::from)).unwrap();
    assert!(crypto::open_bk(&a.data_key()[0], &sealed).is_none() && crypto::open_bk(&a.data_key()[1], &sealed) == Some(bk1));
    // The next backup (the same day: the generation is replaced) is under the new key; no password wraps it yet.
    let last = a.backup_now().unwrap();
    assert!(last.ok && last.password_needed, "{last:?}");
    assert!(open_generation(&dest, &today(), &bk0).is_err(), "not under the old key");
    assert!(open_generation(&dest, &today(), &bk1).is_ok());
    // The password given puts it under the password too, and the old entry stays: every generation opens.
    let last = a.backup_now_with(Some(PW)).unwrap();
    assert!(last.ok && !last.password_needed, "{last:?}");
    assert_eq!(backup_keys(&dest, PW).len(), 2);
    assert!(open_generation_with_password(&dest, &today(), PW).is_ok());
    assert_eq!(a.current_bk(), Some(bk1));
    // The password change after it carries the key of this epoch.
    a.change_password(PW, "another password").unwrap();
    assert_eq!(a.current_bk(), Some(bk1));
    assert_eq!(crypto::open_bundle_bk("another password", &a.store().keys().unwrap()), Some(bk1));
}

/// A backup folder of the old format (what the earlier versions made: a copy of the store folder), for the tests
/// of the first new backup over it and of a new library made from it.
pub(crate) fn old_format_backup(a: &Session, dest: &Path) {
    a.set_backup(dest.to_str().unwrap(), "off").unwrap();
    assert!(a.backup_now_legacy().unwrap().ok);
}

/// An update from a version whose backup a password opened: the first backup of this one must not take that away
/// before a password opens the new generations too.
#[test]
fn an_old_format_folder_keeps_its_files_until_a_password_opens_the_new_backup() {
    let t = Tmp::new("bk-old");
    let (a, ids) = library(&t);
    let dest = t.lib("backup");
    a.set_backup(dest.to_str().unwrap(), "off").unwrap();
    old_format_backup(&a, &dest);
    for f in ["keys.json", "library.json"] {
        assert!(dest.join(f).exists());
    }
    // It is a source of a new library (the library's password opens it) ...
    let src = crate::newlib::Source::from_backup(None, &dest, None, PW).unwrap();
    assert!(src.docs.iter().any(|d| d.id == ids[0]) && src.gen.is_empty());
    // ... and after a new backup with no password given, still, and with what the library has now.
    let late = a.add_file(&png(9), "late.png", None, "").unwrap();
    let last = a.backup_now().unwrap();
    assert!(last.ok && last.copied == 1 && last.password_needed, "{last:?}");
    for f in ["keys.json", "library.json"] {
        assert!(dest.join(f).exists(), "{f} stays: no password opens the new generation");
    }
    // A new library made from it takes the old copy (no generation opens without the password): as of this backup.
    let src = crate::newlib::Source::from_backup(None, &dest, None, PW).unwrap();
    assert!(src.docs.iter().any(|d| d.id == late.id) && src.docs.iter().any(|d| d.id == ids[0]), "the old copy is as of this backup");
    assert!(crate::newlib::Source::from_backup(None, &dest, Some(&today()), PW).is_err(), "a day that was asked for is not the old copy");
    // The password given: the next backup (a verified one of a key the password opens) removes them.
    let last = a.backup_now_with(Some(PW)).unwrap();
    assert!(last.ok && !last.password_needed, "{last:?}");
    for f in ["keys.json", "keys.json.bak", "keyring.json", "library.json", "journal.jsonl", "graves.json"] {
        assert!(!dest.join(f).exists(), "{f} is gone after the first backup of the new format with a password");
    }
    assert!(open_generation_with_password(&dest, &today(), PW).is_ok());
    // ... and now the generation is the source.
    let src = crate::newlib::Source::from_backup(None, &dest, None, PW).unwrap();
    assert_eq!(src.gen, today());
    // Another library's backup folder is not taken over; neither is a folder of something else.
    let b = Session::create(&t.lib("other"), &t.lib("other-app"), "O", PW).unwrap();
    assert!(b.set_backup(dest.to_str().unwrap(), "off").is_err());
    assert!(b.backup_now().is_err() || !b.backup_config().last.is_some_and(|l| l.ok));
}

/// A new backup folder, no password given: the old format's files are written too, so a password opens it.
#[test]
fn a_new_folder_without_a_password_has_the_old_files_too() {
    let t = Tmp::new("bk-new-nopw");
    let (a, _) = library(&t);
    let dest = t.lib("backup");
    a.set_backup(dest.to_str().unwrap(), "off").unwrap();
    let last = a.backup_now().unwrap();
    assert!(last.ok && last.password_needed, "{last:?}");
    for f in ["keys.json", "library.json"] {
        assert!(dest.join(f).exists(), "{f}");
    }
    // No generation opens with the password, the old copy does: it is a source of a new library.
    assert!(crate::newlib::Source::from_backup(None, &dest, None, PW).is_ok());
}

/// A session opened with the password (a library made with it, then opened again) puts the backup key under it:
/// the next backup opens with the password and the old files are not kept.
#[test]
fn opening_with_the_password_puts_the_backup_key_under_it() {
    use crate::open::{create, open, Opened};
    let t = Tmp::new("bk-open");
    let dir = t.lib("pc");
    // Made with the password through the window's path: the key is under it from the start.
    let a = match create(&t.app(), &dir, "L", PW, None, None) {
        Opened::Ready(s) => s,
        _ => panic!("created"),
    };
    assert!(a.bk_entry(0).is_some());
    let dest = t.lib("backup");
    a.set_backup(dest.to_str().unwrap(), "off").unwrap();
    let last = a.backup_now().unwrap();
    assert!(last.ok && !last.password_needed, "{last:?}");
    assert!(!dest.join("library.json").exists() && open_generation_with_password(&dest, &today(), PW).is_ok());
    // A library of an older version (no backup key anywhere) opened with the password: the same.
    let old = Session::create(&t.lib("old"), &t.lib("old-app"), "O", PW).unwrap();
    assert!(old.bk_entry(0).is_none());
    drop(old);
    let s = (0..40)
        .find_map(|_| match open(&t.lib("old-app"), &t.lib("old"), PW, None, None, true) {
            Opened::Ready(s) => Some(s),
            _ => {
                std::thread::sleep(std::time::Duration::from_millis(100));
                None
            }
        })
        .expect("opened again");
    let kb = s.store().keys().unwrap();
    assert!(s.bk_entry(0).is_some() && !kb.wrapped_bk.is_empty() && !kb.bk.is_empty());
    assert_eq!(crypto::open_bundle(PW, &kb), Some(s.dk()), "the password opens the library as before");
    assert_eq!(crypto::open_bundle_bk(PW, &kb), s.current_bk());
    let dest2 = t.lib("backup2");
    s.set_backup(dest2.to_str().unwrap(), "off").unwrap();
    let last = s.backup_now().unwrap();
    assert!(last.ok && !last.password_needed, "{last:?}");
    assert_eq!(gleanash_store::backup::manifest(&dest2).unwrap().bk.len(), 1);
    assert!(!dest2.join("keys.json").exists() && open_generation_with_password(&dest2, &today(), PW).is_ok());
}

// ---------------------------------------------------------------- mass change pins, the seal of the key

const DAY_MS: u64 = 24 * 3600 * 1000;

/// A local day number (days since 1970-01-01) as `YYYY-MM-DD`, and noon of it in ms.
fn day(n: i64) -> String {
    gleanash_store::gens::day_name(n)
}
fn noon(n: i64) -> u64 {
    n as u64 * DAY_MS + DAY_MS / 2
}

/// What a thief's phone does to an original: another file under the same id, sealed with the same file key.
fn overwrite_original(a: &Session, id: &str) {
    let fk = crypto::key_from(&crypto::b64d(&a.item_of(id).unwrap().fk).unwrap()).unwrap();
    a.store().put_original(id, &mut &crypto::seal_file(&fk, id, "original", b"overwritten")[..]).unwrap();
}

#[test]
fn a_mass_replacement_pins_the_generation_before_and_says_so() {
    let t = Tmp::new("bk-pin");
    let a = Session::create(&t.lib("pc"), &t.app(), "L", PW).unwrap();
    let ids: Vec<String> = (0..101u8).map(|i| a.add_file(&png(i), &format!("p{i}.png"), None, "").unwrap().id).collect();
    let dest = t.lib("backup");
    a.set_backup(dest.to_str().unwrap(), "off").unwrap();
    let base = 20_500;
    assert!(a.backup_on(&day(base), noon(base), Some(PW)).unwrap().ok);
    // Ten ordinary edits: nothing is pinned, and the text is the ordinary one.
    a.edit(&ids[..10], &ItemEdit { add_tags: vec!["blue".into()], ..Default::default() }).unwrap();
    let last = a.backup_on(&day(base + 1), noon(base + 1), None).unwrap();
    assert!(last.ok && last.pinned.is_empty() && last.changed == 10 && !last.text.contains("따로 남겨"), "{last:?}");
    assert!(gleanash_store::backup::manifest(&dest).unwrap().pinned.is_empty());
    // Every original replaced (101 > 100): the generation before this backup is pinned for 90 days.
    std::thread::sleep(std::time::Duration::from_millis(20));
    for id in &ids {
        overwrite_original(&a, id);
    }
    let last = a.backup_on(&day(base + 2), noon(base + 2), None).unwrap();
    assert!(last.ok && last.pinned == day(base + 1), "{last:?}");
    assert!(last.text.contains("많은 항목이 바뀌었습니다") && last.text.contains(&format!("({})", day(base + 1))), "{}", last.text);
    let pins = gleanash_store::backup::manifest(&dest).unwrap().pinned;
    assert_eq!(pins, std::collections::BTreeMap::from([(day(base + 1), noon(base + 2) + 90 * DAY_MS)]));
    // A person releases it and pins another day; a day with no generation is refused.
    assert_eq!(a.backup_pin(&day(base + 1), false).unwrap(), crate::backup::PinState { day: day(base + 1), pinned: false, until: 0 });
    assert!(gleanash_store::backup::manifest(&dest).unwrap().pinned.is_empty());
    assert_eq!(a.backup_pin(&day(base), true).unwrap(), crate::backup::PinState { day: day(base), pinned: true, until: 0 });
    assert!(a.backup_pin(&day(base - 100), true).is_err());
    assert!(a.backup_pin("not a day", true).is_err());
    // The pinned day opens with the password, and holds the state before the overwrite.
    let d = open_generation_with_password(&dest, &day(base), PW).unwrap();
    assert!(d.docs.iter().filter(|x| x.kind == "i").all(|x| x.doc.as_ref().unwrap()["_tags"]["blue"].is_null()), "the pinned day is the state before the tags");
    // The setting: no backup folder, no pin.
    let t2 = Tmp::new("bk-pin2");
    let b = Session::create(&t2.lib("pc"), &t2.app(), "L", PW).unwrap();
    assert!(b.backup_pin(&day(base), true).is_err());
}

/// Two devices make a first backup key at the same time: the library record keeps one of them. A generation
/// sealed with the other opens with the library keys all the same: its manifest holds `seal(DK, BK)`.
#[test]
fn a_generation_under_the_losing_key_opens_with_the_library_keys() {
    let t = Tmp::new("bk-race");
    let a = Session::create(&t.lib("pc"), &t.app(), "L", PW).unwrap();
    a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), PW).unwrap();
    sync2(&a, &b);
    sync2(&a, &b);
    // Neither has a key; each makes its own and backs up with it before they meet.
    let (ka, kb) = (a.ensure_bk().unwrap(), b.ensure_bk().unwrap());
    assert_ne!(ka, kb);
    let (da, db) = (t.lib("backup-a"), t.lib("backup-b"));
    a.set_backup(da.to_str().unwrap(), "off").unwrap();
    b.set_backup(db.to_str().unwrap(), "off").unwrap();
    assert!(a.backup_on(&day(20_600), noon(20_600), None).unwrap().ok);
    assert!(b.backup_on(&day(20_600), noon(20_600), None).unwrap().ok);
    for _ in 0..3 {
        sync2(&a, &b);
    }
    let winner = a.current_bk().unwrap();
    assert_eq!(b.current_bk(), Some(winner), "the library record keeps one key");
    let (loser, dl, dw, from_loser) = if winner == ka { (kb, &db, &da, &b) } else { (ka, &da, &db, &a) };
    assert_ne!(winner, loser);
    // The generation sealed with the lost key: no library record has its key, and the winner's key does not open it.
    assert!(!a.known_bks().contains(&loser) && !b.known_bks().contains(&loser));
    assert!(open_generation(dl, &day(20_600), &winner).is_err());
    assert!(open_generation(dl, &day(20_600), &loser).is_ok());
    // Both devices open it, by the manifest's seal, with no password; the other folder opens by the library record.
    for s in [&a, &b] {
        let d = s.open_backup_generation(dl, &day(20_600), None).unwrap();
        assert_eq!(d.lib, s.lib_id());
        assert!(s.open_backup_generation(dw, &day(20_600), None).is_ok());
    }
    let _ = from_loser;
    // A folder of another library, and a generation that is not there, do not open.
    let other = Session::create(&t.lib("other"), &t.lib("other-app"), "O", PW).unwrap();
    assert!(other.open_backup_generation(dl, &day(20_600), None).is_err());
    assert!(a.open_backup_generation(dl, &day(20_601), None).is_err());
    // The seal is of no use to someone with the drive only: no library key (nor a wrapped one) is in the folder,
    // and the seal is a key's sealed bytes, not a key.
    let mf = gleanash_store::backup::manifest(dl).unwrap();
    let seal = mf.gens[&day(20_600)].seal.clone().expect("the generation has its seal");
    assert_eq!((seal.n, seal.eid.as_str()), (0, ""));
    assert!(crypto::open_bk(&a.dk(), &seal.sealed).is_none(), "bound to its epoch: not a bare sealed key");
    assert_eq!(crypto::open_bk_for(&a.dk(), &seal.eid, &seal.sealed), Some(loser));
    assert!(crypto::open_bk_for(&crypto::random(), &seal.eid, &seal.sealed).is_none() && crypto::open_bk_for(&a.dk(), "another epoch", &seal.sealed).is_none());
    let (raw, b64) = (a.dk().to_vec(), crypto::b64e(&a.dk()).into_bytes());
    let mut all = vec![];
    files_under(dl, &mut all);
    for p in &all {
        let bytes = std::fs::read(p).unwrap();
        assert!(!contains(&bytes, &raw) && !contains(&bytes, &b64), "the library key is in {}", p.display());
    }
}

/// The order of what opens a generation: the library record's key, the manifest's seal, then the password.
#[test]
fn a_generation_opens_with_the_library_key_without_a_seal_and_with_the_password() {
    let t = Tmp::new("bk-order");
    let (a, ids) = library(&t);
    let dest = t.lib("backup");
    a.set_backup_with(dest.to_str().unwrap(), "off", Some(PW)).unwrap();
    assert!(a.backup_on(&day(20_700), noon(20_700), None).unwrap().ok);
    let mf = gleanash_store::backup::manifest(&dest).unwrap();
    assert!(mf.gens[&day(20_700)].seal.is_some());
    let d = a.open_backup_generation(&dest, &day(20_700), None).unwrap();
    assert_eq!(doc_of(&d, &ids[0]).doc.as_ref().unwrap()["name"], "x");
    // Without the seal (an older manifest): the library record's key still opens it.
    let mut m = mf.clone();
    m.gens.get_mut(&day(20_700)).unwrap().seal = None;
    std::fs::write(dest.join("backup.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    assert!(a.open_backup_generation(&dest, &day(20_700), None).is_ok());
    // The password opens it too (the way a new library, or a device with no key of the library, comes by it).
    let d = open_generation_with_password(&dest, &day(20_700), PW).unwrap();
    assert!(d.docs.len() >= 3);
    assert!(a.open_backup_generation(&dest, &day(20_700), Some("not the password")).is_ok(), "the library's own key is tried first");
}
