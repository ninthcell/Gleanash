//! The local library without a window: create, edit, lock, restart, two
//! devices exchanging deltas through the session seam, password changes,
//! old folder passwords, address-only items.

use crate::backend::Reply;
use crate::fetch::Page;
use crate::pairing::JoinOffer;
use crate::session::{Locked, Session};
use gleanash_core::merge::{kind, DeviceDoc, MetaDoc};
use gleanash_core::wire::Role;
use gleanash_shared::{BatchRequest, FolderRequest, ItemPatch};
use gleanash_store::BlobKind;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join("gleanash-p2b-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    fn lib(&self, n: &str) -> PathBuf {
        self.0.join(n)
    }
    fn app(&self) -> PathBuf {
        self.0.join("appdata")
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn png(r: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(40, 30, |x, y| image::Rgb([r, (x * 6) as u8, (y * 8) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn reopen(dir: &Path, app: &Path, pw: &str) -> Arc<Session> {
    let l = Locked::open(dir, app).unwrap();
    let k = l.key_for(pw).unwrap();
    l.unlock(k).unwrap()
}

/// The device list is one row per logical device: a stale `kind` on the
/// current record is repaired, and an old record of the same member (a
/// rotation) is removed on the next open. Records of other members stay.
#[test]
fn device_records_are_one_per_logical_device() {
    let t = Tmp::new("device-records");
    let pw = "pass-word-1";
    let s = Session::create(&t.lib("a"), &t.app(), "Devices", pw).unwrap();
    let dev = s.store().device();
    let me = s.member_file().me();
    let ident = s.identity().unwrap();
    // A record that says this desktop is a web client.
    s.edit_meta_pub(&dev, kind::DEVICE, &mut |m, c, now| {
        let mut d = DeviceDoc::from_meta(m);
        d.kind = "web".into();
        *m = d.to_meta(m, c, now);
        Ok(())
    })
    .unwrap();
    // An old device id of the same logical device, with our member and msig.
    let old = "olddeviceid";
    let msig = ident.sign(&gleanash_core::member::device_input(&s.lib_id(), old, &me));
    s.edit_meta_pub(old, kind::DEVICE, &mut |m, c, now| {
        let d = DeviceDoc { name: "Old PC".into(), kind: "desktop".into(), role: gleanash_core::wire::Role::Archive, created: 1, temp: 0 };
        *m = d.to_meta(&MetaDoc::default(), c, now);
        m.set("member", me.clone().into(), c, now);
        m.set("msig", msig.clone().into(), c, now);
        Ok(())
    })
    .unwrap();
    s.refresh();
    assert!(s.info().devices.iter().any(|d| d.id == old), "the old record exists before reopen");
    assert_eq!(s.info().devices.iter().find(|d| d.id == dev).unwrap().doc.kind, "web");
    let dir = s.dir();
    s.detach();
    drop(s);

    let s2 = reopen(&dir, &t.app(), pw);
    let devs = s2.info().devices;
    assert!(!devs.iter().any(|d| d.id == old), "the old record of this member is gone: {devs:?}");
    let me_row = devs.iter().find(|d| d.id == s2.store().device()).unwrap();
    assert_eq!(me_row.doc.kind, "desktop", "the local platform wins");
}

/// Manual delta exchange without the engine. The engine applies straight to
/// the store; the watcher re-merges after `Event::Applied`.
impl Session {
    pub fn apply_delta(&self, d: &gleanash_core::Delta) -> Result<gleanash_core::Applied, String> {
        let ap = self.store().apply_delta(d).map_err(|e| e.to_string())?;
        if !ap.changed.is_empty() {
            self.refresh();
        }
        Ok(ap)
    }
}

fn offer(s: &Session) -> JoinOffer {
    JoinOffer { lib: s.lib_id(), relay: String::new(), keys: s.store().keys().unwrap(), ..Default::default() }
}

/// Everything `from` has that `to` lacks, through the seam.
fn sync(from: &Session, to: &Session) {
    let d = from.store().delta_for(&to.store().hello().v).unwrap();
    to.apply_delta(&d).unwrap();
    to.store().flush_now().unwrap(); // as the engine before it acks (A1): the hello shows it then
}
fn sync2(a: &Session, b: &Session) {
    sync(a, b);
    sync(b, a);
}

#[test]
fn create_add_edit_lock_restart() {
    let t = Tmp::new("restart");
    let (dir, app) = (t.lib("lib"), t.app());
    let s = Session::create(&dir, &app, "Test", "password1").unwrap();
    assert_eq!(s.library().name, "Test");
    let bytes = png(10);
    let a = s.add_file(&bytes, "sunset.png", None, "").unwrap();
    let b = s.add_file(&png(200), "other.png", None, "").unwrap();
    assert!(a.has_thumb && a.width == 40 && a.ext == "png" && !a.fk.is_empty());
    s.patch(&a.id, &ItemPatch { name: Some("Sunset".into()), tags: Some(vec!["sky".into(), "#red".into()]), annotation: Some("note".into()), star: Some(4), url: Some("https://ex.com".into()), ..Default::default() }).unwrap();
    let trips = s.create_folder("Trips", None).unwrap();
    let sub = s.create_folder("Alps", Some(&trips.id)).unwrap();
    s.batch(&BatchRequest { ids: vec![a.id.clone()], action: "add_folder".into(), folder: Some(sub.id.clone()), ..Default::default() }).unwrap();
    s.update_folder(&trips.id, &FolderRequest { color: Some("#ff0000".into()), ..Default::default() }).unwrap();
    assert!(s.update_folder(&trips.id, &FolderRequest { parent: Some(Some(sub.id.clone())), ..Default::default() }).is_err(), "no folder inside itself");
    s.batch(&BatchRequest { ids: vec![b.id.clone()], action: "trash".into(), ..Default::default() }).unwrap();
    s.rename_library("Renamed").unwrap();
    s.lock_folder(&trips.id, "folderpw").unwrap();
    // The item in the sub-folder is now sealed with the folder password's key.
    let kid = s.library().folder(&trips.id).unwrap().lock.clone().map(|_| s.view().tree.folders[&trips.id].lock.clone().unwrap()).unwrap();
    assert_eq!(s.store().with(|r| r.record(&a.id).unwrap().vers[0].k.clone()), Some(kid.clone()));
    assert!(s.library().item(&a.id).is_some(), "still open in this session");
    let lib = s.library();
    assert!(lib.item(&b.id).unwrap().deleted);
    drop(lib);
    drop(s);

    // Restart.
    assert!(Locked::open(&dir, &app).unwrap().key_for("wrong").is_err());
    let s = reopen(&dir, &app, "password1");
    let lib = s.library();
    assert_eq!(lib.name, "Renamed");
    assert!(lib.item(&a.id).is_none(), "locked folder closed after a restart");
    assert_eq!(s.info().hidden, 1);
    assert_eq!(lib.folder(&trips.id).unwrap().color, "#ff0000");
    assert!(lib.folder(&trips.id).unwrap().lock.is_some());
    assert!(s.unlock_folder(&trips.id, "nope").is_err());
    s.unlock_folder(&trips.id, "folderpw").unwrap();
    let it = s.library().item(&a.id).cloned().unwrap();
    assert_eq!((it.name.as_str(), it.star, it.annotation.as_str(), it.url.as_str()), ("Sunset", 4, "note", "https://ex.com"));
    assert_eq!(it.tags, ["red", "sky"]);
    assert_eq!(it.folders, [sub.id.clone()]);
    assert_eq!(it.vault.as_deref(), Some(trips.id.as_str()));
    assert_eq!(s.read_file(&a.id, "original").unwrap(), bytes);
    assert!(image::load_from_memory(&s.read_file(&a.id, "thumb").unwrap()).is_ok());
    assert!(s.info().unlocked.contains(&trips.id));
    // Lock again, then remove the password: the item goes back to the library key.
    s.relock(&trips.id);
    assert!(s.library().item(&a.id).is_none());
    assert!(s.remove_lock(&trips.id).is_err(), "must be open");
    s.unlock_folder(&trips.id, "folderpw").unwrap();
    s.remove_lock(&trips.id).unwrap();
    assert_eq!(s.store().with(|r| r.record(&a.id).unwrap().vers[0].k.clone()), None);
    // Delete the parent: the sub-folder moves up, the picture stays.
    s.delete_folder(&trips.id).unwrap();
    let lib = s.library();
    assert_eq!(lib.folder(&sub.id).unwrap().parent, None);
    assert!(lib.item(&a.id).is_some());
    // Empty the trash: deleted for good.
    s.empty_trash().unwrap();
    assert!(s.library().item(&b.id).is_none());
    assert_eq!(s.info().devices.len(), 1, "this device registered itself");
    assert!(s.info().devices[0].this);
}

#[test]
fn password_change_reaches_the_other_device() {
    let t = Tmp::new("pw");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "first-pass").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.app(), &offer(&a), "first-pass").unwrap();
    assert!(Session::create_joined(&t.lib("c"), &t.app(), &offer(&a), "wrong-pass").is_err());
    sync2(&a, &b);
    assert!(a.change_password("nope", "second-pass").is_err());
    a.change_password("first-pass", "second-pass").unwrap();
    sync(&a, &b);
    assert_eq!(b.store().keys().unwrap(), a.store().keys().unwrap(), "B adopted the new bundle");
    let (adir, bdir) = (a.dir(), b.dir());
    drop((a, b));
    for d in [&adir, &bdir] {
        let l = Locked::open(d, &t.app()).unwrap();
        assert!(l.key_for("first-pass").is_err());
        assert!(l.key_for("second-pass").is_ok());
    }
}

/// A password change while refreshes go on (the merging thread wakes on the
/// change's own commit) neither fails nor takes its own bundle for one left
/// half done or sent by another device.
#[test]
fn password_change_while_the_window_refreshes() {
    let t = Tmp::new("pw-refresh");
    let s = Session::create(&t.lib("a"), &t.app(), "L", "pass-word-0").unwrap();
    let said = Arc::new(Mutex::new(Vec::new()));
    let g = said.clone();
    s.attach(Box::new(move |r| g.lock().unwrap().push(r)));
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (s2, d2) = (s.clone(), done.clone());
    let refreshing = std::thread::spawn(move || {
        while !d2.load(std::sync::atomic::Ordering::Relaxed) {
            s2.refresh();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    });
    let changed: Vec<_> = (0..3).map(|i| s.change_password(&format!("pass-word-{i}"), &format!("pass-word-{}", i + 1))).collect();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    refreshing.join().unwrap();
    assert!(changed.iter().all(|r| r.is_ok()), "{changed:?}");
    let wrong = [
        "끝나지 않았던 비밀번호 변경을 마쳤습니다. 다음에 열 때는 새 비밀번호를 쓰세요",
        "다른 기기에서 스크랩북 비밀번호를 바꿨습니다. 다음에 열 때는 새 비밀번호를 쓰세요",
    ]
    .map(crate::i18n::tr);
    let told = said.lock().unwrap().iter().any(|r| matches!(r, Reply::Notice(n) if wrong.iter().any(|w| n == w)));
    assert!(!told, "its own change was taken for one half done, or another device's");
}

#[test]
fn two_devices_merge_siblings_and_the_window_follows() {
    let t = Tmp::new("two");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.app(), &offer(&a), "password1").unwrap();
    let got: Arc<Mutex<Vec<Reply>>> = Arc::default();
    let g = got.clone();
    b.attach(Box::new(move |r| g.lock().unwrap().push(r)));
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    a.create_folder("F", None).unwrap();
    sync2(&a, &b);
    assert_eq!(b.library().name, "L");
    assert!(b.library().item(&x.id).is_some());
    let updates: Vec<(bool, Vec<String>)> = got.lock().unwrap().iter().filter_map(|r| if let Reply::Update(u) = r { Some((u.full, u.items.iter().map(|i| i.id.clone()).collect())) } else { None }).collect();
    assert!(updates.iter().any(|(full, ids)| !full && ids.contains(&x.id)), "the window got the new item as a change: {updates:?}");
    assert_eq!(b.info().devices.len(), 2);
    // Concurrent edits of one item: A renames, B rates.
    a.patch(&x.id, &ItemPatch { name: Some("from A".into()), ..Default::default() }).unwrap();
    b.patch(&x.id, &ItemPatch { star: Some(5), tags: Some(vec!["b".into()]), ..Default::default() }).unwrap();
    sync2(&a, &b);
    for s in [&a, &b] {
        let it = s.library().item(&x.id).cloned().unwrap();
        assert_eq!((it.name.as_str(), it.star, it.tags.clone()), ("from A", 5, vec!["b".to_string()]));
        assert_eq!(s.info().siblings.get(&x.id), Some(&2), "two sibling versions shown merged");
    }
    assert_eq!(a.store().hello().digest, b.store().hello().digest);
    // The next edit joins them.
    a.patch(&x.id, &ItemPatch { annotation: Some("joined".into()), ..Default::default() }).unwrap();
    sync2(&a, &b);
    assert!(b.info().siblings.is_empty());
    assert_eq!(b.library().item(&x.id).unwrap().annotation, "joined");
    // Folders moved into each other on both sides: one is lifted, no cycle.
    let (p, q) = (a.create_folder("P", None).unwrap(), a.create_folder("Q", None).unwrap());
    sync2(&a, &b);
    a.update_folder(&p.id, &FolderRequest { parent: Some(Some(q.id.clone())), ..Default::default() }).unwrap();
    b.update_folder(&q.id, &FolderRequest { parent: Some(Some(p.id.clone())), ..Default::default() }).unwrap();
    sync2(&a, &b);
    assert_eq!(b.view().tree.lifted.len(), 1);
    let lib = b.library();
    assert!(lib.folder(&p.id).unwrap().parent.is_none() || lib.folder(&q.id).unwrap().parent.is_none());
    assert!(got.lock().unwrap().iter().any(|r| matches!(r, Reply::Notice(_))), "the lift is told once");
    // Delete on A while B edits: the edit wins.
    a.batch(&BatchRequest { ids: vec![x.id.clone()], action: "delete".into(), ..Default::default() }).unwrap();
    b.patch(&x.id, &ItemPatch { name: Some("kept".into()), ..Default::default() }).unwrap();
    sync2(&a, &b);
    assert_eq!(a.library().item(&x.id).unwrap().name, "kept");
    b.detach();
}

#[test]
fn old_folder_password_and_reseal() {
    let t = Tmp::new("oldkey");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.app(), &offer(&a), "password1").unwrap();
    let f = a.create_folder("Secret", None).unwrap();
    let x = a.add_file(&png(5), "x.png", Some(&f.id), "").unwrap();
    a.lock_folder(&f.id, "old-folder").unwrap();
    sync2(&a, &b);
    assert!(b.library().item(&x.id).is_none(), "hidden on B until opened");
    b.unlock_folder(&f.id, "old-folder").unwrap();
    // A changes the folder password; B, not knowing, edits x with the old key.
    a.lock_folder(&f.id, "new-folder").unwrap();
    b.patch(&x.id, &ItemPatch { name: Some("edited on B".into()), ..Default::default() }).unwrap();
    sync(&a, &b);
    assert!(b.library().item(&x.id).is_none(), "B lacks the new password: the lock wins");
    // A restarts and opens the folder with the new password only, then gets B's edit.
    let adir = a.dir();
    drop(a);
    let a = reopen(&adir, &t.app(), "password1");
    a.unlock_folder(&f.id, "new-folder").unwrap();
    sync(&b, &a);
    let info = a.info();
    assert_eq!(info.needs_key.len(), 1, "{info:?}");
    let old = info.needs_key[0].clone();
    assert_eq!((old.folder.as_str(), old.folder_name.as_str(), old.items), (f.id.as_str(), "Secret", 1));
    assert!(a.library().item(&x.id).is_none());
    assert!(a.open_old_key(&old.kid, "new-folder").is_err());
    a.open_old_key(&old.kid, "old-folder").unwrap();
    let it = a.library().item(&x.id).cloned().unwrap();
    assert_eq!(it.name, "edited on B");
    let cur = a.view().tree.folders[&f.id].lock.clone();
    assert!(a.store().with(|r| r.record(&x.id).unwrap().vers.iter().all(|v| v.k == cur)), "re-sealed once with the current key");
    assert!(a.info().needs_key.is_empty());
}

#[test]
fn address_only_item_is_filled_later() {
    let t = Tmp::new("addr");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.app(), &offer(&a), "password1").unwrap();
    sync2(&a, &b);
    // B (a phone, say) saves only the address.
    let x = b.add_address("https://example.com/pics/cat.png", None).unwrap();
    assert_eq!(x.ext, "url");
    sync(&b, &a);
    assert_eq!(a.library().item(&x.id).unwrap().ext, "url");
    *a.fetcher.lock().unwrap() = Arc::new(|u: &str, _| if u.ends_with("cat.png") { Ok(Page::Media(png(77), "cat.png".into())) } else { Err("no".into()) });
    assert_eq!(a.fill_address_items(), 1);
    assert_eq!(a.fill_address_items(), 0, "tried once");
    let it = a.library().item(&x.id).cloned().unwrap();
    assert_eq!((it.ext.as_str(), it.has_thumb, it.width), ("png", true, 40));
    assert_eq!(a.read_file(&x.id, "original").unwrap(), png(77));
    assert!(a.store().has_blob(&x.id, BlobKind::Thumb));
    sync(&a, &b);
    let on_b = b.library().item(&x.id).cloned().unwrap();
    assert_eq!((on_b.ext.as_str(), on_b.url.as_str()), ("png", "https://example.com/pics/cat.png"));
    assert!(b.read_file(&x.id, "original").is_err(), "the original itself comes with the blob transfer");
}

/// Live check helper (not run by default): fills the library folder
/// `$GLEANASH_LIVE_DIR` (password `$GLEANASH_LIVE_PW`) with pictures,
/// folders, a locked folder, an address-only item and concurrent edits from a
/// second device, for the app to show after a restart.
#[test]
#[ignore]
fn live_fill() {
    let dir = PathBuf::from(std::env::var("GLEANASH_LIVE_DIR").unwrap());
    let pw = std::env::var("GLEANASH_LIVE_PW").unwrap();
    let app = crate::dpapi::app_dir().unwrap();
    let a = reopen(&dir, &app, &pw);
    let pic = |w: u32, h: u32, c: [u8; 3]| {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let t = (x + y) as f32 / (w + h) as f32;
            image::Rgb([(c[0] as f32 * (1.0 - t) + 255.0 * t * 0.3) as u8, (c[1] as f32 * (1.0 - t * 0.5)) as u8, (c[2] as f32 * (0.6 + t * 0.4)) as u8])
        });
        let mut out = vec![];
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg).unwrap();
        out
    };
    let trips = a.create_folder("Trips", None).unwrap();
    let alps = a.create_folder("Alps", Some(&trips.id)).unwrap();
    let private = a.create_folder("Private", None).unwrap();
    let names = [("Lake", 1600, 1000, [40, 120, 200]), ("Peak", 900, 1300, [90, 90, 160]), ("Field", 1400, 1400, [60, 170, 80]), ("Dusk", 2000, 900, [220, 110, 60]), ("Forest", 1200, 800, [30, 110, 60]), ("Sea", 1000, 1000, [20, 90, 170])];
    let mut ids = vec![];
    for (n, w, h, c) in names {
        ids.push(a.add_file(&pic(w, h, c), &format!("{n}.jpg"), None, "").unwrap().id);
    }
    a.batch(&BatchRequest { ids: ids[..2].to_vec(), action: "add_folder".into(), folder: Some(alps.id.clone()), ..Default::default() }).unwrap();
    a.batch(&BatchRequest { ids: ids[..3].to_vec(), action: "add_tags".into(), tags: vec!["travel".into()], ..Default::default() }).unwrap();
    a.batch(&BatchRequest { ids: vec![ids[4].clone()], action: "add_folder".into(), folder: Some(private.id.clone()), ..Default::default() }).unwrap();
    a.batch(&BatchRequest { ids: vec![ids[5].clone()], action: "trash".into(), ..Default::default() }).unwrap();
    a.patch(&ids[0], &ItemPatch { star: Some(4), annotation: Some("Morning light".into()), ..Default::default() }).unwrap();
    a.update_folder(&trips.id, &FolderRequest { color: Some("#e0a030".into()), ..Default::default() }).unwrap();
    a.lock_folder(&private.id, "folderpw").unwrap();
    a.add_address("https://example.invalid/pictures/cat.jpg", None).unwrap();
    // A second device edits the same picture concurrently.
    let b = Session::create_joined(&dir.with_file_name(format!("{}-other", dir.file_name().unwrap().to_string_lossy())), &app, &offer(&a), &pw).unwrap();
    sync2(&a, &b);
    a.patch(&ids[2], &ItemPatch { name: Some("Field at noon".into()), ..Default::default() }).unwrap();
    b.patch(&ids[2], &ItemPatch { star: Some(5), ..Default::default() }).unwrap();
    sync2(&a, &b);
    assert_eq!(a.info().siblings.get(&ids[2]), Some(&2));
    a.store().flush_now().unwrap();
}

/// Live check helper (not run by default): reads every preview of `$GLEANASH_LIVE_DIR`.
#[test]
#[ignore]
fn live_check() {
    let dir = PathBuf::from(std::env::var("GLEANASH_LIVE_DIR").unwrap());
    let s = reopen(&dir, &crate::dpapi::app_dir().unwrap(), &std::env::var("GLEANASH_LIVE_PW").unwrap());
    for it in s.library().items {
        println!("{} {} thumb={:?} status={:?}", it.id, it.name, s.read_file(&it.id, "thumb").map(|b| b.len()), s.store().status());
    }
}

/// Live check helper (not run by default): an offline edit of
/// `$GLEANASH_LIVE_DIR` as device "a" (rename "Lake") or "b" (star "Dusk",
/// add a picture), for the running apps to sync.
#[test]
#[ignore]
fn live_edit() {
    let dir = PathBuf::from(std::env::var("GLEANASH_LIVE_DIR").unwrap());
    let s = reopen(&dir, &crate::dpapi::app_dir().unwrap(), &std::env::var("GLEANASH_LIVE_PW").unwrap());
    let find = |n: &str| s.library().items.iter().find(|i| i.name == n).map(|i| i.id.clone()).unwrap_or_else(|| panic!("no item {n}"));
    match std::env::var("GLEANASH_LIVE_SIDE").unwrap().as_str() {
        "a" => s.patch(&find("Lake"), &ItemPatch { name: Some("Lake (edited on A)".into()), ..Default::default() }).unwrap(),
        _ => {
            s.patch(&find("Dusk"), &ItemPatch { star: Some(5), tags: Some(vec!["from-b".into()]), ..Default::default() }).unwrap();
            let img = image::RgbImage::from_fn(900, 600, |x, y| image::Rgb([(x / 4) as u8, 40, (y / 3) as u8]));
            let mut out = vec![];
            img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg).unwrap();
            s.add_file(&out, "Added on B.jpg", None, "").unwrap();
        }
    }
    s.store().flush_now().unwrap();
}

/// Pairing with membership (§13.7), without a relay: the joiner's keys, the
/// certificate A signs for them, the documents.
fn offer_member(a: &Session) -> JoinOffer {
    let id = crate::member::Ident::generate();
    let mut hello = crate::member::hello_keys(&id);
    hello.insert("t".into(), "pair_hello".into());
    let hello = serde_json::Value::Object(hello);
    let extra = a.pair_member(&hello).unwrap();
    let keys = a.store().keys().unwrap();
    JoinOffer { lib: a.lib_id(), relay: String::new(), keys, extra, ident: Some(id.stored().to_vec()) }
}

/// 모두 연결 끊기: two temporary devices leave
/// with one rekey. Their records' `temp` is read here; a device without it is
/// an ordinary one and stays.
#[test]
fn two_temporary_devices_leave_with_one_rekey() {
    let t = Tmp::new("temp-devices");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    let d = Session::create_joined(&t.lib("d"), &t.lib("d-app"), &offer_member(&a), pw).unwrap();
    // B and C mark their own records, as the web's `setDeviceTemp` does.
    for (s, at) in [(&b, 1000_i64), (&c, 2000)] {
        let dev = s.store().device();
        s.edit_meta_pub(&dev, kind::DEVICE, &mut |m, clock, now| {
            m.set("temp", serde_json::json!(at), clock, now);
            Ok(())
        })
        .unwrap();
    }
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
        sync2(&a, &d);
    }
    a.refresh();
    assert_eq!(a.members().len(), 4);
    let rows = a.info().devices;
    let temps: BTreeMap<_, _> = rows.iter().map(|r| (r.member.clone().unwrap_or_default(), r.doc.temp)).collect();
    let (bm, cm, dm) = (b.member_file().me(), c.member_file().me(), d.member_file().me());
    assert_eq!((temps[&bm], temps[&cm], temps[&dm], temps[&a.member_file().me()]), (1000, 2000, 0, 0), "{rows:?}");
    assert_eq!(a.epoch_id().n, 0);
    a.disconnect([bm.clone(), cm.clone()].into_iter().collect()).unwrap();
    assert_eq!(a.epoch_id().n, 1, "one rekey for both");
    let gone = a.removed_members();
    assert!(gone.contains(&bm) && gone.contains(&cm) && !gone.contains(&dm), "{gone:?}");
    assert_eq!(a.members().len(), 2, "{:?}", a.member_rows());
}

/// 연결 끊기 through the session seam (deltas by hand, documents by hand):
/// A removes C; B, which had an unsynced rename, follows: fresh replica in
/// epoch 1 (its files kept), the base from A, the rename replayed; C's later
/// writes are refused; A and B reopen with the password across the epoch.
#[test]
fn disconnect_follow_and_reopen() {
    use gleanash_core::member::{decide, Decision};
    let t = Tmp::new("disconnect");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    let q = a.add_file(&png(2), "q.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
        sync2(&b, &c);
    }
    assert_eq!(a.members().len(), 3, "A, B and C are members: {:?}", a.member_rows());
    let rows = a.member_rows();
    assert!(rows.iter().filter(|r| !r.this).all(|r| r.introduced_by.is_some()), "who introduced whom");
    // B's device entry (it must survive the follow).
    let b_old = b.store().device();
    let b_doc = b.info().devices.into_iter().find(|d| d.this).unwrap().doc;
    assert!(!b_doc.name.is_empty() && b_doc.role == Role::Archive);
    // B renames p and does not sync; C edits q and syncs with A.
    b.patch(&p.id, &ItemPatch { name: Some("p by B".into()), ..Default::default() }).unwrap();
    let r = b.add_file(&png(3), "r.png", None, "").unwrap(); // only on B: its creation is replayed
    c.patch(&q.id, &ItemPatch { star: Some(4), ..Default::default() }).unwrap();
    sync2(&a, &c);
    let c_id = c.member_file().me();
    let targets = a.removal_targets(&c_id, true);
    assert_eq!(targets.len(), 1);
    let rid = a.disconnect(targets).unwrap();
    let e1 = a.epoch_id();
    assert_eq!((e1.n, e1.id.as_str()), (1, rid.as_str()));
    assert!(a.removed_members().contains(&c_id), "the disconnected member is known as removed");
    assert!(!a.removed_members().contains(&b.member_file().me()), "a remaining member is not removed");
    assert_eq!(gleanash_core::id_epoch(&a.store().device()), 1, "the issuer writes under an id of epoch 1");
    // C (removed) writes on; B hears of the rekey (as in the old room).
    c.patch(&q.id, &ItemPatch { name: Some("C after the cut".into()), ..Default::default() }).unwrap();
    let docs = a.member_file();
    b.docs_arrived(docs.rekeys.clone(), docs.admits.clone());
    let mf = b.member_file();
    let d = decide(&mf.tree(), &mf.me(), &mf.chain, &b.epoch_id(), &Default::default());
    assert!(matches!(d, Decision::Follow { .. }), "{d:?}");
    b.decided(d);
    let t0 = std::time::Instant::now();
    while b.epoch_id() != e1 || !reset_done(&b) {
        assert!(t0.elapsed().as_secs() < 20, "B did not follow");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(b.store().has_blob(&r.id, BlobKind::Thumb) && b.store().has_blob(&r.id, BlobKind::Original), "files stay across the follow");
    assert_eq!(gleanash_core::id_epoch(&b.store().device()), 1);
    sync(&a, &b);
    b.base_ready();
    sync2(&a, &b);
    let name_of = |s: &Session, id: &str| s.library().items.iter().find(|i| i.id == id).map(|i| i.name.clone());
    assert_eq!(name_of(&a, &p.id).as_deref(), Some("p by B"), "B's unsynced rename survived the follow");
    assert!(name_of(&a, &r.id).is_some(), "B's unsynced new item survived the follow");
    // B's device entry moved to its new id with its name and role, and the
    // old one is gone, all within the follow (before: the store watcher did
    // it whenever it ran, racing with the base: a blank entry of role cache,
    // or a late delete of the old one after this sync).
    let rows = b.info().devices;
    let me_row = rows.iter().find(|d| d.this).expect("B's entry under its new id");
    assert_eq!(me_row.doc, b_doc, "{rows:?}");
    assert!(!rows.iter().any(|d| d.id == b_old), "B's old entry is gone: {rows:?}");
    assert_eq!(b.my_role(), Role::Archive);
    assert_eq!(a.store().with(|r| (r.vector().clone(), r.digest())), b.store().with(|r| (r.vector().clone(), r.digest())));
    assert!(b.member_file().follow.is_none(), "the follow is done");
    // C's writes after the cut are refused whole.
    let dc = c.store().delta_for(&a.store().hello().v);
    assert!(dc.map_or(true, |d| a.store().apply_delta(&d).is_err()), "C's post-cut delta is refused");
    assert_ne!(name_of(&a, &q.id).as_deref(), Some("C after the cut"));
    let cf = c.member_file();
    let mut ct = cf.clone();
    ct.rekeys = docs.rekeys.clone();
    match decide(&ct.tree(), &cf.me(), &cf.chain, &gleanash_core::member::EpochId::genesis(), &Default::default()) {
        Decision::Removed { by, outvoted: false, .. } => assert_eq!(by, vec![a.member_file().me()]),
        x => panic!("C decides {x:?}"),
    }
    // Reopen both with the password: the ring and the links of keyring.json.
    let (ad, bd) = (a.dir(), b.dir());
    a.detach();
    b.detach();
    drop((a, b, c));
    let a2 = reopen(&ad, &t.app(), pw);
    assert_eq!(a2.epoch_id(), e1);
    assert!(a2.removed_members().contains(&c_id), "the removed member survives reopen");
    assert_eq!(name_of(&a2, &p.id).as_deref(), Some("p by B"));
    let b2 = reopen(&bd, &t.lib("b-app"), pw);
    assert_eq!(b2.data_key().len(), 2, "epochs 0 and 1");
    assert_eq!(name_of(&b2, &q.id).map(|n| n != "C after the cut"), Some(true));
    // A password change at epoch 1: the bundle's base moves up; it still opens.
    a2.change_password(pw, "second-pass-2").unwrap();
    let ad2 = a2.dir();
    a2.detach();
    drop(a2);
    let a3 = reopen(&ad2, &t.app(), "second-pass-2");
    assert_eq!(a3.store().keys().unwrap().e, 1);
    assert_eq!(name_of(&a3, &p.id).as_deref(), Some("p by B"));
}

/// Past epoch 0 a password change moves the bundle's base up, and a
/// new desktop still joins with the new password (`open::join`, as the app
/// does it; the offer is already fetched, so no relay).
#[test]
fn join_after_a_password_change_past_epoch_0() {
    use crate::open::{join, Opened};
    let t = Tmp::new("join-epoch1");
    let (old_pw, new_pw) = ("pass-word-1", "pass-word-2");
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", old_pw).unwrap();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), old_pw).unwrap();
    sync2(&a, &c);
    a.disconnect(a.removal_targets(&c.member_file().me(), true)).unwrap();
    a.change_password(old_pw, new_pw).unwrap();
    assert_eq!(a.store().keys().unwrap().e, 1, "the bundle's base is epoch 1");
    let try_join = |pw: &str| join(&t.lib("b-app"), &t.lib("b"), "", false, "AAAA-BBBB-CCCC", pw, None, Some(offer_member(&a)), None);
    assert!(matches!(try_join(old_pw), Opened::JoinPassword(..)), "the old password is refused");
    let b = match try_join(new_pw) {
        Opened::Ready(b) => b,
        Opened::JoinPassword(_, _, e) | Opened::Failed(e) => panic!("the new password does not join: {e}"),
        Opened::NeedPassword(..) => panic!("a join asks for no folder password"),
    };
    assert_eq!(b.data_key(), a.data_key());
    sync2(&a, &b);
    assert!(b.library().items.iter().any(|i| i.id == p.id));
}

/// The follow thread has reset the store (a test then feeds the base by hand).
fn reset_done(s: &Session) -> bool {
    s.member_file().follow.as_ref().map_or(true, |f| f.reset) && s.member_idle()
}
fn settled_in(s: &Session, e: &gleanash_core::member::EpochId) -> bool {
    s.epoch_id() == *e && reset_done(s)
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t0 = std::time::Instant::now();
    while !f() {
        assert!(t0.elapsed().as_secs() < 30, "timed out: {what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// What the engine would decide, then do it (the documents given by hand).
fn hear(from: &Session, to: &Arc<Session>) {
    let mf = from.member_file();
    to.docs_arrived(mf.rekeys, mf.admits);
    let m = to.member_file();
    to.decided(gleanash_core::member::decide(&m.tree(), &m.me(), &m.chain, &to.epoch_id(), &Default::default()));
}

/// §13.9: a library made before §13 (random id, no identities). Every
/// device's first open makes a self-signed card (a root there), and a
/// removal works between them.
#[test]
fn legacy_library_upgrade_and_removal() {
    let t = Tmp::new("legacy");
    let pw = "pass-word-1";
    let a = Session::create_legacy(&t.lib("a"), &t.app(), "Old", pw).unwrap();
    assert!(!gleanash_core::member::is_bound(&a.lib_id()));
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    // B joined through an older pairing: no keys, no certificate.
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer(&a), pw).unwrap();
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
        sync2(&b, &c);
    }
    assert_eq!(a.members().len(), 3, "every legacy device is a root");
    assert!(a.member_rows().iter().all(|r| r.introduced_by.is_none()));
    let cid = c.member_file().me();
    a.disconnect(a.removal_targets(&cid, true)).unwrap();
    hear(&a, &b);
    wait_for("B follows", || b.epoch_id().n == 1 && reset_done(&b));
    sync(&a, &b);
    b.base_ready();
    sync2(&a, &b);
    assert!(b.library().items.iter().any(|i| i.id == p.id));
    assert_eq!(a.store().with(|r| r.digest()), b.store().with(|r| r.digest()));
}

/// §13.6: A (the root) removes D while C removes B from the same epoch. A's
/// rekey wins by seniority: C moves to A's branch (fresh replica, its log
/// replayed) and issues its removal of B again there; B, listed by A's rekey
/// and removed by C's second one, ends removed by C.
#[test]
fn concurrent_disconnects_resolve_by_seniority_and_the_loser_reissues() {
    use gleanash_core::member::Decision;
    let t = Tmp::new("concurrent");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    let mk = |n: &str| Session::create_joined(&t.lib(n), &t.lib(&format!("{n}-app")), &offer_member(&a), pw).unwrap();
    let (b, c, d) = (mk("b"), mk("c"), mk("d"));
    for _ in 0..2 {
        for x in [&b, &c, &d] {
            sync2(&a, x);
        }
        sync2(&b, &c);
        sync2(&c, &d);
    }
    assert_eq!(c.members().len(), 4);
    // C renames p (not synced), then both remove at once.
    c.patch(&p.id, &ItemPatch { name: Some("by C".into()), ..Default::default() }).unwrap();
    let (bid, did) = (b.member_file().me(), d.member_file().me());
    a.disconnect(a.removal_targets(&did, true)).unwrap();
    c.disconnect(c.removal_targets(&bid, true)).unwrap();
    let (ea, ec) = (a.epoch_id(), c.epoch_id());
    assert!(ea.n == 1 && ec.n == 1 && ea != ec, "two branches");
    // C hears of A's rekey: it moves to A's branch, carrying its rename.
    hear(&a, &c);
    wait_for("C moves to A's branch", || settled_in(&c, &ea));
    sync(&a, &c);
    c.base_ready();
    // C's intent is left: B is a member of A's epoch. It is issued again.
    wait_for("C re-issues its removal of B", || c.epoch_id().n == 2);
    assert!(c.member_file().intents.len() <= 1);
    let name_of = |s: &Session, id: &str| s.library().items.iter().find(|i| i.id == id).map(|i| i.name.clone());
    assert_eq!(name_of(&c, &p.id).as_deref(), Some("by C"), "C's edit survived the branch move");
    // A follows C's re-issued rekey; B ends removed, by C.
    hear(&c, &a);
    wait_for("A follows into epoch 2", || a.epoch_id().n == 2 && reset_done(&a));
    sync(&c, &a);
    a.base_ready();
    let mut docs = c.member_file();
    docs.rekeys.extend(a.member_file().rekeys);
    b.docs_arrived(docs.rekeys.clone(), docs.admits.clone());
    let mf = b.member_file();
    match gleanash_core::member::decide(&mf.tree(), &mf.me(), &mf.chain, &b.epoch_id(), &Default::default()) {
        Decision::Follow { to, .. } => assert_eq!(to, ea, "B first follows A's branch (it lists B)"),
        x => panic!("B decides {x:?}"),
    }
    let at1 = gleanash_core::member::decide(&mf.tree(), &mf.me(), &mf.chain, &ea, &Default::default());
    match at1 {
        Decision::Removed { by, .. } => assert_eq!(by, vec![c.member_file().me()]),
        x => panic!("B at A's epoch decides {x:?}"),
    }
}

/// K1 (VERIFY_FINDINGS K): two branches from concurrent removals; C sets a new
/// library password on its own branch, then follows A's more senior branch.
/// Before the base (and A's bundle) comes in, the library folder and either
/// password, without this computer's app data, must give A's ring.
fn k1_follow_after_password_change(t: &Tmp) -> (Arc<Session>, Arc<Session>, &'static str, &'static str) {
    let (old_pw, new_pw) = ("pass-word-1", "pass-word-2");
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", old_pw).unwrap();
    let mk = |n: &str| Session::create_joined(&t.lib(n), &t.lib(&format!("{n}-app")), &offer_member(&a), old_pw).unwrap();
    let (c, d) = (mk("c"), mk("d"));
    for _ in 0..2 {
        for x in [&c, &d] {
            sync2(&a, x);
        }
    }
    // Both remove D at once (so C has nothing left to issue again on A's branch).
    let did = d.member_file().me();
    a.disconnect(a.removal_targets(&did, true)).unwrap();
    c.disconnect(c.removal_targets(&did, true)).unwrap();
    let (ea, ec) = (a.epoch_id(), c.epoch_id());
    assert!(ea.n == 1 && ec.n == 1 && ea != ec, "two branches");
    c.change_password(old_pw, new_pw).unwrap();
    assert_eq!(c.store().keys().unwrap().eid, ec.id, "C's bundle has its base on C's branch");
    (a, c, old_pw, new_pw)
}

/// The passwords that open `dir` with a fresh app data folder (no remembered
/// ring, no membership file), and the ring each gives.
fn open_folder_only(dir: &Path, fresh_app: &Path, pws: &[&str]) -> Vec<(String, Result<crate::member::Ring, String>)> {
    let l = Locked::open(dir, fresh_app).unwrap();
    pws.iter().map(|pw| (pw.to_string(), l.key_for(pw))).collect()
}

/// The passwords of `got` that gave `ring`.
fn opened_with(got: &[(String, Result<crate::member::Ring, String>)], ring: &crate::member::Ring) -> Vec<String> {
    got.iter().filter(|(_, r)| r.as_ref().is_ok_and(|r| r == ring)).map(|(p, _)| p.clone()).collect()
}

#[test]
fn k1_folder_and_password_open_after_a_branch_move() {
    let t = Tmp::new("k1");
    let (a, c, old_pw, new_pw) = k1_follow_after_password_change(&t);
    let ea = a.epoch_id();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    hear(&a, &c);
    wait_for("C moves to A's branch", || settled_in(&c, &ea));
    let (cd, capp) = (c.dir(), t.lib("c-app"));
    c.detach();
    drop(c);
    // Before the base (and A's bundle) is in: C's own password, from C's
    // bundle (base on the branch it left) and the links of its new path.
    let got = open_folder_only(&cd, &t.lib("c-fresh-app"), &[old_pw, new_pw]);
    assert_eq!(opened_with(&got, &a.data_key()), vec![new_pw.to_string()], "C's password opens C's folder with A's ring: {got:?}");
    assert!(got.iter().all(|(pw, r)| pw == new_pw || r.is_err()), "{got:?}");
    // The base comes in: A's bundle replaces C's, and C is told it went back.
    let c = reopen(&cd, &capp, new_pw);
    let said = Arc::new(Mutex::new(vec![]));
    let g = said.clone();
    c.attach(Box::new(move |r| g.lock().unwrap().push(r)));
    sync(&a, &c);
    c.base_ready();
    sync2(&a, &c);
    assert!(c.library().items.iter().any(|i| i.id == p.id));
    assert_eq!(c.store().keys().unwrap(), a.store().keys().unwrap(), "A's bundle adopted");
    let back = crate::i18n::tr("다른 기기의 연결 끊기를 따르면서 스크랩북 비밀번호가 그 기기 쪽에서 쓰는 비밀번호로 돌아갔습니다. 다음에 열 때는 그 비밀번호를 쓰세요");
    let notes: Vec<String> = said.lock().unwrap().iter().filter_map(|r| if let Reply::Notice(n) = r { Some(n.clone()) } else { None }).collect();
    assert!(notes.iter().any(|n| n == back), "{notes:?}");
    assert!(!notes.iter().any(|n| n == crate::i18n::tr("다른 기기에서 스크랩북 비밀번호를 바꿨습니다. 다음에 열 때는 새 비밀번호를 쓰세요")), "{notes:?}");
    c.detach();
    drop(c);
    let got = open_folder_only(&cd, &t.lib("c-fresh-app-2"), &[old_pw, new_pw]);
    assert_eq!(opened_with(&got, &a.data_key()), vec![old_pw.to_string()], "then A's password: {got:?}");
    assert!(got.iter().all(|(pw, r)| pw == old_pw || r.is_err()), "{got:?}");
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

fn restore_tree(from: &Path, to: &Path) {
    let t0 = std::time::Instant::now();
    while to.exists() {
        // A session that just let go may hold a file for a moment.
        if std::fs::remove_dir_all(to).is_err() {
            assert!(t0.elapsed().as_secs() < 20, "cannot remove {to:?}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    copy_tree(from, to);
}

/// K1, crash safety: C's follow cut after each of its durable steps (and not
/// at all). Reopened with the folder and a password only (fresh app data),
/// exactly one of the two passwords opens it, `keyring.json`'s path ends at
/// the store's epoch, and the ring is that path's: C's own before the store
/// moved, A's after. Reopened with its app data, the follow completes.
#[test]
fn k1_follow_cut_anywhere_opens_with_folder_and_password() {
    use gleanash_core::member::{decide, Decision};
    let t = Tmp::new("k1crash");
    let (a, c, old_pw, new_pw) = k1_follow_after_password_change(&t);
    let (ea, ec) = (a.epoch_id(), c.epoch_id());
    let c_ring = c.data_key();
    let (cd, capp) = (c.dir(), t.lib("c-app"));
    c.detach();
    drop(c);
    // Wait until the dropped session's threads let go of the folder.
    let let_go = || drop(Locked::open(&cd, &t.lib("let-go")).unwrap());
    let_go();
    let (snap_d, snap_app) = (t.lib("snap-c"), t.lib("snap-c-app"));
    copy_tree(&cd, &snap_d);
    copy_tree(&capp, &snap_app);
    let docs = a.member_file();
    for (i, point) in [Some(0), Some(1), Some(2), Some(3), None].into_iter().enumerate() {
        eprintln!("crash point {point:?}");
        let_go();
        restore_tree(&snap_d, &cd);
        restore_tree(&snap_app, &capp);
        let c = reopen(&cd, &capp, new_pw);
        assert_eq!(c.epoch_id(), ec);
        *c.member.crash_at.lock().unwrap() = point;
        c.docs_arrived(docs.rekeys.clone(), docs.admits.clone());
        let m = c.member_file();
        let Decision::Follow { path, to, cut, cuts, .. } = decide(&m.tree(), &m.me(), &m.chain, &c.epoch_id(), &Default::default()) else { panic!("C follows A") };
        assert_eq!(to, ea);
        assert_eq!(c.follow(path, to, cut, cuts).is_err(), point.is_some(), "{point:?}");
        c.detach();
        drop(c);
        // The folder and a password only.
        let l = Locked::open(&cd, &t.lib(&format!("fresh-{i}"))).unwrap();
        let label = l.store.label();
        let kr = crate::member::KeyRing::load(&cd);
        assert!(crate::member::ends_at(&kr.path, &label), "{point:?}: path {:?} ends at the store's epoch {label:?}", kr.path);
        assert!(kr.prev.is_empty(), "{point:?}: settled");
        let moved = label.0 == 1 && kr.path.last() == Some(&ea);
        assert_eq!(moved, point.is_none_or(|p| p >= 2), "{point:?}: the store reset is the commit point");
        let got: Vec<_> = [old_pw, new_pw].iter().map(|pw| (pw.to_string(), l.key_for(pw))).collect();
        drop(l);
        let want = if moved { a.data_key() } else { c_ring.clone() };
        assert_eq!(opened_with(&got, &want), vec![new_pw.to_string()], "{point:?}: C's password opens the path in effect: {got:?}");
        assert!(got.iter().all(|(pw, r)| pw == new_pw || r.is_err()), "{point:?}: {got:?}");
        // With its app data, C finishes the follow.
        let c = reopen(&cd, &capp, new_pw);
        wait_for("the follow resumes", || c.member_idle() && settled_in(&c, &ea));
        assert_eq!(c.data_key(), a.data_key(), "{point:?}");
        assert!(crate::member::ends_at(&crate::member::KeyRing::load(&cd).path, &c.store().label()));
        c.detach();
        drop(c);
    }
}

/// §13.7: W is paired by C into epoch 0 after A's rekey (C had not heard of
/// it): the rekey does not list W, which waits; a member that meets it
/// admits it, and W follows.
/// [`offer_member`] by a device past a 연결 끊기: its code needs the library
/// password (§13.7).
fn offer_member_pw(a: &Session, pw: &str) -> JoinOffer {
    let id = crate::member::Ident::generate();
    let mut hello = crate::member::hello_keys(&id);
    hello.insert("t".into(), "pair_hello".into());
    let extra = a.pair_member_with(&serde_json::Value::Object(hello), a.pair_opts(Some(pw), false).unwrap()).unwrap();
    let keys = a.store().keys().unwrap();
    JoinOffer { lib: a.lib_id(), relay: String::new(), keys, extra, ident: Some(id.stored().to_vec()) }
}

/// A and B remove C at the same time; A's rekey wins by rank. E and F,
/// paired by B on its own branch, are unknown to it. They are told to wait, in
/// the room of epoch 0 too. B, moved to A's branch, admits E again (E's own
/// member record had reached it) and E follows with what only it had. F, whose
/// record B never got, re-pairs through A, whose code says it may take a
/// device it does not know ("처음 보는 기기 연결", §13.7).
#[test]
fn a_device_paired_on_a_losing_branch_is_admitted_again() {
    use gleanash_core::member::{Decision, EpochId};
    let t = Tmp::new("losing-branch");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    let mk = |n: &str, by: &Session| Session::create_joined(&t.lib(n), &t.lib(&format!("{n}-app")), &offer_member(by), pw).unwrap();
    let (b, c) = (mk("b", &a), mk("c", &a));
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
    }
    let cid = c.member_file().me();
    a.disconnect(a.removal_targets(&cid, true)).unwrap();
    b.disconnect(b.removal_targets(&cid, true)).unwrap();
    let (ea, eb) = (a.epoch_id(), b.epoch_id());
    assert!(ea.n == 1 && eb.n == 1 && ea != eb, "two branches");
    let mk_late = |n: &str| Session::create_joined(&t.lib(n), &t.lib(&format!("{n}-app")), &offer_member_pw(&b, pw), pw).unwrap();
    let e = mk_late("e");
    sync2(&b, &e);
    sync2(&b, &e);
    let f = mk_late("f");
    e.patch(&p.id, &ItemPatch { name: Some("by E".into()), ..Default::default() }).unwrap();
    // E hears of A's rekey: told to wait, not left on B's branch as if nothing.
    hear(&a, &e);
    assert!(matches!(e.member.decision.lock().unwrap().clone(), Some(Decision::Waiting { ref epoch }) if *epoch == EpochId::genesis()));
    let mf = e.member_file();
    assert_eq!(mf.waiting_at, Some(EpochId::genesis()));
    assert!(mf.lingers.iter().any(|(x, _)| *x == EpochId::genesis()), "it goes into that room: {:?}", mf.lingers);
    let st = e.compute_status();
    assert!(st.waiting && st.lost_branch && st.removed_by.is_none());
    assert!(!a.removed_members().contains(&mf.me()), "not a disconnected device");
    // B moves to A's branch and admits E again.
    hear(&a, &b);
    wait_for("B moves to A's branch", || settled_in(&b, &ea));
    sync(&a, &b);
    b.base_ready();
    let eid = mf.me();
    wait_for("B admits E again", || b.members().contains_key(&eid));
    assert!(!b.members().contains_key(&f.member_file().me()), "no record of F ever reached B: the code alone makes no member");
    sync2(&a, &b);
    hear(&b, &e);
    wait_for("E follows", || settled_in(&e, &ea));
    sync(&a, &e);
    e.base_ready();
    sync2(&a, &e);
    assert!(!e.compute_status().waiting);
    assert!(a.members().contains_key(&eid));
    assert_eq!(a.library().items.iter().find(|i| i.id == p.id).map(|i| i.name.clone()).as_deref(), Some("by E"));
    // F: told to wait too; 다시 연결 through A takes it there.
    hear(&a, &f);
    assert!(f.compute_status().lost_branch);
    let session = gleanash_net::pairing::PairSession { room: "r".into(), offer: "o".into(), join: "j".into() };
    let hello = f.repair_hello(&session).unwrap();
    assert_eq!(a.pair_member(&hello).unwrap_err(), crate::member::text_repair_unknown(), "A never heard of F");
    let extra = a.pair_member_with(&hello, crate::member::PairOpts { restored: true, ring: None }).unwrap();
    f.apply_repair(&f.lib_id(), &extra).unwrap();
    wait_for("F follows", || settled_in(&f, &ea));
    assert!(!f.compute_status().waiting);
}

#[test]
fn a_device_paired_after_the_cut_is_admitted() {
    use gleanash_core::member::Decision;
    let t = Tmp::new("admit");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
    }
    a.disconnect(a.removal_targets(&b.member_file().me(), true)).unwrap();
    let w = Session::create_joined(&t.lib("w"), &t.lib("w-app"), &offer_member(&c), pw).unwrap();
    sync2(&c, &w);
    hear(&a, &c);
    wait_for("C follows", || c.epoch_id().n == 1 && reset_done(&c));
    sync(&a, &c);
    c.base_ready();
    // W hears of the rekey: it was not listed, its introducer was: waiting.
    hear(&a, &w);
    assert!(matches!(w.member.decision.lock().unwrap().clone(), Some(Decision::Waiting { .. })));
    assert!(w.sync_status().waiting || w.member_file().waiting);
    assert!(!a.removed_members().contains(&w.member_file().me()), "a device waiting to be admitted is not a disconnected one");
    // A meets W in the old room: the engine says AdmitWanted.
    a.admit_wanted(w.member_file().chain.clone());
    hear(&a, &w);
    wait_for("W follows", || w.epoch_id().n == 1 && reset_done(&w));
    sync(&a, &w);
    w.base_ready();
    sync2(&a, &w);
    assert!(a.members().contains_key(&w.member_file().me()), "W is a member of epoch 1");
    assert!(w.library().items.iter().any(|i| i.id == p.id));
}

/// A follow interrupted anywhere: before the store reset (the plan is saved,
/// the store still old), and after it before the base came in. Reopening
/// resumes; the own-edit log and the files survive.
#[test]
fn an_interrupted_follow_resumes() {
    let t = Tmp::new("resume");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
    }
    b.patch(&p.id, &ItemPatch { name: Some("by B".into()), ..Default::default() }).unwrap();
    let r = b.add_file(&png(5), "r.png", None, "").unwrap();
    a.disconnect(a.removal_targets(&c.member_file().me(), true)).unwrap();
    let e1 = a.epoch_id();
    // Crash 1: B saved its follow plan (and the key ring file), then died
    // before resetting its store: the store files of before, the plan of after.
    b.store().flush_now().unwrap();
    let old: Vec<(&str, Vec<u8>)> = ["library.json", "journal.jsonl"].into_iter().map(|f| (f, std::fs::read(b.dir().join(f)).unwrap_or_default())).collect();
    hear(&a, &b);
    wait_for("B followed", || b.epoch_id() == e1 && b.member_file().follow.as_ref().is_some_and(|f| f.reset) && b.member_idle());
    let (bd, bapp) = (b.dir(), t.lib("b-app"));
    b.detach();
    drop(b);
    for (f, v) in &old {
        std::fs::write(bd.join(f), v).unwrap();
    }
    let mut mf = crate::member::MemberFile::load(&bapp, &bd);
    mf.follow.as_mut().unwrap().reset = false;
    mf.save(&bapp, &bd).unwrap();
    let b = reopen(&bd, &bapp, pw);
    assert_eq!(b.epoch_id(), e1);
    assert!(b.member_file().follow.as_ref().is_some_and(|f| f.reset && !f.based), "resumed: waiting for the base");
    assert!(b.store().has_blob(&r.id, BlobKind::Original), "files kept");
    // Crash 2: after the reset, before the base: reopen, then the base comes.
    b.detach();
    drop(b);
    let b = reopen(&bd, &bapp, pw);
    sync(&a, &b);
    b.base_ready();
    sync2(&a, &b);
    let name_of = |s: &Session, id: &str| s.library().items.iter().find(|i| i.id == id).map(|i| i.name.clone());
    assert_eq!(name_of(&a, &p.id).as_deref(), Some("by B"), "the log survived both crashes");
    assert!(name_of(&a, &r.id).is_some());
    assert!(b.member_file().follow.is_none());
}

/// D1: the relay is also in the (sealed, synced) library record, so the
/// library folder and its password find it on a computer without this app
/// data (before: only `sync/<hash>.json` in app data had it).
#[test]
fn relay_lives_in_the_library_record() {
    let t = Tmp::new("relay");
    let dir = t.lib("a");
    let s = Session::create(&dir, &t.app(), "L", "password1").unwrap();
    assert_eq!(s.library_relay(), None);
    s.set_library_relay("wss://relay.example").unwrap();
    assert_eq!(s.library_relay().as_deref(), Some("wss://relay.example"));
    drop(s);
    let other = t.lib("other-app");
    let s = reopen(&dir, &other, "password1");
    assert_eq!(s.library_relay().as_deref(), Some("wss://relay.example"), "folder + password suffice");
    let o = crate::sync::SyncOpts::for_library(&other, &dir, "wss://default.example", s.library_relay(), true, 20);
    assert_eq!(o.relay, "wss://relay.example", "the recorded relay over the setting");
    drop(s);
}

/// D2 (Keys.lean `crash_window`): a password change cut short between its
/// commit and keys.json. The next open takes only the old password, and the
/// prompt says why; once open, the new bundle is adopted and the note goes.
#[test]
fn interrupted_password_change_is_explained() {
    let t = Tmp::new("pwcrash");
    let dir = t.lib("a");
    let s = Session::create(&dir, &t.app(), "L", "old-pass").unwrap();
    let old = s.store().keys().unwrap();
    let nb = s.password_bundle_for("new-pass");
    s.change_password_commit(&nb).unwrap();
    drop(s);
    drop(Locked::open(&dir, &t.app()).unwrap()); // the session let go of the folder (its threads too)
    // The app died before keys.json changed (the session's refresh may have
    // adopted the bundle already: put the old one back, as on disk then).
    std::fs::write(dir.join("keys.json"), serde_json::to_vec(&old).unwrap()).unwrap();
    std::fs::write(dir.join("keys.json.new"), serde_json::to_vec(&nb).unwrap()).unwrap();
    let l = Locked::open(&dir, &t.app()).unwrap();
    let e = l.key_for("new-pass").unwrap_err();
    assert!(e.contains(crate::i18n::tr("이 기기에서 비밀번호를 바꾸던 중에 앱이 꺼졌습니다. 이번에는 예전 비밀번호로 여세요. 연 뒤에는 새 비밀번호가 쓰입니다")), "{e}");
    let k = l.key_for("old-pass").unwrap();
    let s = l.unlock(k).unwrap();
    assert_eq!(s.store().keys().unwrap(), nb, "the new bundle adopted");
    assert!(!dir.join("keys.json.new").exists(), "the note is gone");
    drop(s);
    let l = Locked::open(&dir, &t.app()).unwrap();
    assert!(l.key_for("new-pass").is_ok());
    let e = l.key_for("old-pass").unwrap_err();
    assert!(!e.contains(crate::i18n::tr("이 기기에서 비밀번호를 바꾸던 중에 앱이 꺼졌습니다. 이번에는 예전 비밀번호로 여세요. 연 뒤에는 새 비밀번호가 쓰입니다")));
}

/// What `s` tells the person: its notices, in order.
fn notices(s: &Session) -> Arc<Mutex<Vec<String>>> {
    let v = Arc::new(Mutex::new(vec![]));
    let v2 = v.clone();
    s.attach(Box::new(move |r| {
        if let Reply::Notice(t) = r {
            v2.lock().unwrap().push(t);
        }
    }));
    v
}

fn dead_opts(relay: &str) -> crate::sync::SyncOpts {
    let ms = std::time::Duration::from_millis;
    crate::sync::SyncOpts { relay: relay.into(), direct: false, tunnel_limit: 0, instance: gleanash_store::new_id(), state_path: None, stun: None, timeouts: Some(gleanash_net::Timeouts { leave_grace: ms(100), reconnect_min: ms(500), reconnect_max: ms(1000), ..Default::default() }) }
}

/// A move writes `relay` and `relay_old` in one
/// edit (one stamp), `relay_old` follows the list rule, the record's relay
/// beats the local cache, and the person is told once.
#[test]
fn relay_move_writes_both_fields_and_the_record_wins() {
    let t = Tmp::new("relay-move");
    let (dir, app) = (t.lib("a"), t.app());
    let s = Session::create(&dir, &app, "L", "password1").unwrap();
    let told = notices(&s);
    s.set_library_relay("wss://r1.example").unwrap();
    assert!(s.library_relay_old().is_empty(), "the first address is not a move");
    assert!(told.lock().unwrap().is_empty());
    let before = gleanash_store::now_ms();
    s.record_relay_move(&app, "wss://r2.example", "wss://r1.example").unwrap();
    assert_eq!(s.library_relay().as_deref(), Some("wss://r2.example"));
    let old = s.library_relay_old();
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].url, "wss://r1.example");
    assert!(old[0].until >= before + crate::relaymove::OLD_RELAY_MS && old[0].until <= gleanash_store::now_ms() + crate::relaymove::OLD_RELAY_MS);
    {
        let v = s.view();
        let h = &v.meta[gleanash_core::merge::LIBRARY].h;
        assert_eq!(h["relay"], h["relay_old"], "one edit, one stamp");
    }
    assert_eq!(told.lock().unwrap().len(), 1, "the change is told once: {:?}", told.lock().unwrap());
    // R2 -> R3: both old relays are kept, the newest first.
    s.record_relay_move(&app, "wss://r3.example", "wss://r2.example").unwrap();
    assert_eq!(s.library_relay_old().iter().map(|o| o.url.as_str()).collect::<Vec<_>>(), ["wss://r2.example", "wss://r1.example"]);
    // Back to R1: it leaves the list.
    s.record_relay_move(&app, "wss://r1.example", "wss://r3.example").unwrap();
    assert_eq!(s.library_relay_old().iter().map(|o| o.url.as_str()).collect::<Vec<_>>(), ["wss://r3.example", "wss://r2.example"]);
    // The cache says R1 but the record says R2: the record wins (§3.2).
    let l = crate::sync::LibSync::update(&app, &dir, |l| {
        l.relay = Some("wss://stale.example".into());
        l.clone()
    });
    assert_eq!(l.relay.as_deref(), Some("wss://stale.example"));
    let o = crate::sync::SyncOpts::for_library(&app, &dir, "wss://setting.example", s.library_relay(), true, 20);
    assert_eq!(o.relay, "wss://r1.example");
    let o = crate::sync::SyncOpts::for_library(&app, &dir, "wss://setting.example", None, true, 20);
    assert_eq!(o.relay, "wss://stale.example", "no record: the cache, then the setting");
    // Survives a reopen on a computer with no cache at all.
    drop(s);
    let s = reopen(&dir, &t.lib("other-app"), "password1");
    assert_eq!(s.library_relay().as_deref(), Some("wss://r1.example"));
    assert_eq!(s.library_relay_old().len(), 2);
}

/// §3.7: two devices change the relay at the same time (both offline, each
/// from its own address): after they meet, one value wins on both, with the
/// `relay_old` of the very edit that won; the winner says nothing, the loser
/// moves to the winner's relay and says why, once.
#[test]
fn two_devices_changing_the_relay_at_once_converge() {
    let t = Tmp::new("relay-race");
    let (da, db) = (t.lib("a"), t.lib("b"));
    let (aa, ba) = (t.app(), t.0.join("appdata-b"));
    let a = Session::create(&da, &aa, "L", "password1").unwrap();
    let b = Session::create_joined(&db, &ba, &offer(&a), "password1").unwrap();
    sync2(&a, &b);
    let (r1, ra, rb) = ("ws://127.0.0.1:1", "ws://127.0.0.1:2", "ws://127.0.0.1:3");
    a.set_library_relay(r1).unwrap();
    sync2(&a, &b);
    assert_eq!(b.library_relay().as_deref(), Some(r1));
    let (na, nb) = (notices(&a), notices(&b));
    // Offline, each from a different "current" relay so that the edits are told apart.
    a.record_relay_move(&aa, ra, r1).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    b.record_relay_move(&ba, rb, "ws://127.0.0.1:9").unwrap();
    sync2(&a, &b);
    let win = a.library_relay().unwrap();
    assert_eq!(b.library_relay().as_deref(), Some(win.as_str()), "both choose the same one");
    assert!(win == ra || win == rb);
    let want_old = if win == ra { r1 } else { "ws://127.0.0.1:9" };
    for s in [&a, &b] {
        let old = s.library_relay_old();
        assert_eq!(old.len(), 1, "{old:?}");
        assert_eq!(old[0].url, want_old, "relay and relay_old are of the same edit");
    }
    // The engines: the winner already runs on its own address, the loser has not moved yet.
    let (winner, loser, wl, ll) = if win == ra { (&a, &b, &na, &nb) } else { (&b, &a, &nb, &na) };
    for s in [&a, &b] {
        *s.live.relay_target.lock().unwrap() = None; // the engine move of `record_relay_move` is done
    }
    winner.start_sync(dead_opts(&win)).unwrap();
    loser.start_sync(dead_opts(if win == ra { rb } else { ra })).unwrap();
    let (nw0, nl0) = (wl.lock().unwrap().len(), ll.lock().unwrap().len());
    winner.follow_relay();
    loser.follow_relay();
    let t0 = std::time::Instant::now();
    while loser.sync_opts().map(|o| o.relay) != Some(win.clone()) {
        assert!(t0.elapsed() < std::time::Duration::from_secs(15), "the loser did not move");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(winner.sync_opts().map(|o| o.relay), Some(win.clone()));
    assert_eq!(wl.lock().unwrap().len(), nw0, "the winner says nothing: {:?}", wl.lock().unwrap());
    let said: Vec<String> = ll.lock().unwrap()[nl0..].to_vec();
    assert_eq!(said.len(), 1, "{said:?} all: {:?} / {:?}", ll.lock().unwrap(), wl.lock().unwrap());
    assert!(said[0].contains("같은 때에") && said[0].contains(win.trim_start_matches("ws://")), "{said:?}");
    // The same record merged again says nothing more.
    loser.follow_relay();
    loser.refresh_full();
    assert_eq!(ll.lock().unwrap().len(), nl0 + 1);
    // The loser keeps the address its own change had, to be found there for a while (§3.7).
    let mine = if win == ra { rb } else { ra };
    let lapp = if win == ra { &ba } else { &aa };
    let ldir = loser.dir();
    let prev = crate::sync::LibSync::load(lapp, &ldir).prev;
    assert!(prev.len() == 1 && prev[0].url == mine && prev[0].until > gleanash_store::now_ms(), "{prev:?}");
    winner.stop_sync();
    loser.stop_sync();
}

/// §13.6, §13.5 on the desktop: A and C remove each other. B, which heard of
/// both, stops: no device joins through it and it removes nobody. Its answer
/// is stored and takes it to that side; a re-pair through the other side
/// replaces the answer and takes it back, and no room of the left side that
/// would now be the main one is lingered in.
#[test]
fn a_contest_stops_the_device_until_it_answers_or_re_pairs() {
    use gleanash_core::member::{Decision, EpochId};
    let t = Tmp::new("contest");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    let mk = |n: &str| Session::create_joined(&t.lib(n), &t.lib(&format!("{n}-app")), &offer_member(&a), pw).unwrap();
    let (b, c) = (mk("b"), mk("c"));
    for _ in 0..2 {
        sync2(&a, &b);
        sync2(&a, &c);
        sync2(&b, &c);
    }
    let (aid, cid) = (a.member_file().me(), c.member_file().me());
    a.disconnect(a.removal_targets(&cid, false)).unwrap();
    c.disconnect(c.removal_targets(&aid, false)).unwrap();
    let (ea, ec) = (a.epoch_id(), c.epoch_id());
    // B gets both rekeys at once.
    let mut docs = a.member_file();
    docs.rekeys.extend(c.member_file().rekeys);
    b.docs_arrived(docs.rekeys.clone(), docs.admits.clone());
    let m = b.member_file();
    let d = gleanash_sync::decide_here(&m.tree(), &m.me(), &m.chain, &b.epoch_id(), &m.answers);
    assert!(matches!(d, Decision::Contested(_)), "{d:?}");
    b.decided(d);
    assert_eq!(b.epoch_id(), EpochId::genesis());
    assert!(b.stopped_on_contest());
    let views = b.compute_status().contested;
    assert_eq!(views.len(), 1);
    assert!(views[0].on.is_none() && !views[0].answered);
    assert_eq!(views[0].sides.iter().map(|s| (s.member.clone(), s.open, s.this)).collect::<std::collections::BTreeSet<_>>(), [(aid.clone(), true, false), (cid.clone(), true, false)].into());
    assert!(views[0].sides.iter().all(|s| !s.name.is_empty()));
    // It takes no device and removes nobody.
    let mut hello = crate::member::hello_keys(&crate::member::Ident::generate());
    hello.insert("t".into(), "pair_hello".into());
    assert!(b.pair_member(&serde_json::Value::Object(hello)).is_err());
    assert!(b.disconnect([cid.clone()].into()).is_err());
    assert!(b.member_file().intents.is_empty() && b.member_file().rekeys.len() == 2);
    // A, on its own side, is told, and has nothing to pick on the other.
    a.docs_arrived(c.member_file().rekeys, vec![]);
    assert!(!a.stopped_on_contest());
    let v = a.compute_status().contested;
    assert_eq!(v[0].on.as_deref(), Some(ea.id.as_str()));
    assert!(v[0].sides.iter().all(|s| s.open == (s.doc == ea.id)));
    assert!(a.answer_contest("", &ec.id).is_err());
    // B picks A's side.
    b.answer_contest("", &ea.id).unwrap();
    wait_for("B follows A", || settled_in(&b, &ea));
    assert_eq!(b.member_file().answers, [(String::new(), ea.id.clone())].into_iter().collect());
    sync(&a, &b);
    b.base_ready();
    sync2(&a, &b);
    assert!(b.library().items.iter().any(|i| i.id == p.id));
    assert!(b.compute_status().contested[0].answered);
    // Re-pairing through C: C's side is the answer now.
    c.docs_arrived(a.member_file().rekeys, vec![]);
    let session = gleanash_net::pairing::PairSession { room: "r".into(), offer: "o".into(), join: "j".into() };
    let extra = c.pair_member(&b.repair_hello(&session).unwrap()).unwrap();
    b.apply_repair(&b.lib_id(), &extra).unwrap();
    wait_for("B moves to C", || settled_in(&b, &ec));
    assert_eq!(b.member_file().answers, [(String::new(), ec.id.clone())].into_iter().collect());
    sync(&c, &b);
    b.base_ready();
    sync2(&c, &b);
    assert!(b.library().items.iter().any(|i| i.id == p.id));
    // A's epoch has the number of B's own now: B is in its room only with the
    // key kept with the replica it froze there, to hand the base out (§13.4).
    let dk = b.keys().dk;
    assert!(b.linger_rooms().iter().any(|(e, k, serve)| *e == ea && *serve && *k != dk));
}

/// §13.4 through the session: the replica of an epoch left is frozen and its
/// room served, it comes back on a return with what only it had, and it goes
/// once the epoch is closed off.
#[test]
fn a_left_epochs_replica_is_frozen_thawed_and_dropped() {
    let t = Tmp::new("frozen");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let p = a.add_file(&png(1), "p.png", None, "").unwrap();
    let mk = |n: &str| Session::create_joined(&t.lib(n), &t.lib(&format!("{n}-app")), &offer_member(&a), pw).unwrap();
    let (b, c, d) = (mk("b"), mk("c"), mk("d"));
    for _ in 0..2 {
        for x in [&b, &c, &d] {
            sync2(&a, x);
        }
    }
    let (aid, bid, cid) = (a.member_file().me(), b.member_file().me(), c.member_file().me());
    // A removes B, B removes C, C removes A: nobody wins in epoch 0.
    a.disconnect(a.removal_targets(&bid, false)).unwrap();
    b.disconnect(b.removal_targets(&cid, false)).unwrap();
    c.disconnect(c.removal_targets(&aid, false)).unwrap();
    let (ea, eb) = (a.epoch_id(), b.epoch_id());
    // Written in A's epoch, on no other device.
    let q = a.add_file(&png(2), "q.png", None, "").unwrap();
    a.store().flush_now().unwrap();
    let mut docs = b.member_file().rekeys;
    docs.extend(c.member_file().rekeys);
    a.docs_arrived(docs, vec![]);
    a.answer_contest("", &eb.id).unwrap();
    wait_for("A moves to B's side", || settled_in(&a, &eb));
    assert_eq!(a.member_file().frozen.iter().map(|f| f.epoch.clone()).collect::<Vec<_>>(), vec![ea.clone()]);
    let f = a.store().frozen_replica(&ea.id).unwrap();
    assert!([&p.id, &q.id].iter().all(|id| f.record(id).is_some()), "the base and what A wrote there");
    let dk = a.keys().dk;
    assert!(a.linger_rooms().iter().any(|(e, k, serve)| *e == ea && *serve && *k != dk), "served in its room");
    // D answers for A's side and takes the base from the frozen replica (as
    // the engine of that room hands it out).
    d.docs_arrived(a.member_file().rekeys, vec![]);
    d.answer_contest("", &ea.id).unwrap();
    wait_for("D follows A's side", || settled_in(&d, &ea));
    d.apply_delta(&f.delta_for(&d.store().hello().v).unwrap()).unwrap();
    d.store().flush_now().unwrap();
    d.base_ready();
    assert!(d.library().items.iter().any(|i| i.id == q.id));
    // A switches back: its replica again, under a new id, nothing to fetch.
    let before = a.store().device();
    a.answer_contest("", &ea.id).unwrap();
    wait_for("A is back", || settled_in(&a, &ea));
    assert!(a.member_file().follow.is_none(), "the base was here: no follow left open");
    assert!([&p.id, &q.id].iter().all(|id| a.library().items.iter().any(|i| i.id == **id)));
    assert!(a.store().with(|r| r.holds_base()) && a.store().device() != before && a.store().device() != f.device());
    assert!(a.member_file().frozen.is_empty() && a.store().frozen_ids().is_empty(), "back in it; nothing of B's side was held");
    assert_eq!(a.info_devices().iter().filter(|x| x.member.as_deref() == Some(aid.as_str())).count(), 1, "one entry of this device");

    // Closed off: D follows C's rekey, then A's, which bars it.
    let t = Tmp::new("closed-off");
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let mk = |n: &str| Session::create_joined(&t.lib(n), &t.lib(&format!("{n}-app")), &offer_member(&a), pw).unwrap();
    let (b, c, d) = (mk("b"), mk("c"), mk("d"));
    for _ in 0..2 {
        for x in [&b, &c, &d] {
            sync2(&a, x);
        }
    }
    c.disconnect(c.removal_targets(&b.member_file().me(), false)).unwrap();
    let ec = c.epoch_id();
    hear(&c, &d);
    wait_for("D follows C", || settled_in(&d, &ec));
    sync(&c, &d);
    d.base_ready();
    assert!(d.store().with(|r| r.holds_base()));
    a.disconnect(a.removal_targets(&c.member_file().me(), false)).unwrap();
    let ea = a.epoch_id();
    hear(&a, &d);
    wait_for("D follows A", || settled_in(&d, &ea));
    assert!(d.member_file().frozen.is_empty() && d.store().frozen_ids().is_empty(), "C's epoch is closed off");
}

/// §13.6: A and C remove each other. B takes A's side and removes D there;
/// taking C's side instead, which keeps D, drops that removal (it is not
/// issued again there) and tells the window.
#[test]
fn taking_the_other_side_drops_a_removal_it_overrules() {
    let t = Tmp::new("overruled");
    let pw = "pass-word-1";
    let a = Session::create(&t.lib("a"), &t.app(), "Shared", pw).unwrap();
    let mk = |n: &str| Session::create_joined(&t.lib(n), &t.lib(&format!("{n}-app")), &offer_member(&a), pw).unwrap();
    let (b, c, d) = (mk("b"), mk("c"), mk("d"));
    for _ in 0..2 {
        for x in [&b, &c, &d] {
            sync2(&a, x);
        }
    }
    let (aid, cid, did) = (a.member_file().me(), c.member_file().me(), d.member_file().me());
    a.disconnect(a.removal_targets(&cid, false)).unwrap();
    c.disconnect(c.removal_targets(&aid, false)).unwrap();
    let (ea, ec) = (a.epoch_id(), c.epoch_id());
    let mut rekeys = a.member_file().rekeys;
    rekeys.extend(c.member_file().rekeys);
    b.docs_arrived(rekeys, vec![]);
    b.answer_contest("", &ea.id).unwrap();
    wait_for("B follows A", || settled_in(&b, &ea));
    sync(&a, &b);
    b.base_ready();
    sync2(&a, &b);
    wait_for("B has the base", || b.member_file().follow.is_none());
    b.disconnect([did.clone()].into()).unwrap();
    assert_eq!(b.member_file().intents.len(), 1);
    let rekeys = b.member_file().rekeys.len();
    let said = notices(&b);
    b.answer_contest("", &ec.id).unwrap();
    assert!(b.member_file().intents.is_empty(), "{:?}", b.member_file().intents);
    assert!(said.lock().unwrap().iter().any(|n| n.contains("다시 하지 않습니다")), "{:?}", said.lock().unwrap());
    wait_for("B moves to C", || settled_in(&b, &ec));
    sync(&c, &b);
    b.base_ready();
    sync2(&c, &b);
    wait_for("B has C's base", || b.member_file().follow.is_none());
    assert_eq!((b.epoch_id(), b.member_file().rekeys.len()), (ec, rekeys), "no removal of D on C's side");
}
