//! The data-safety features at the session: recently deleted across two
//! devices, restore racing a concurrent edit and a concurrent delete,
//! locked folders; out of space (banner, refused edits, read-only open).

use crate::backend::Reply;
use crate::member::{hello_keys, Ident, PairOpts};
use crate::pairing::JoinOffer;
use crate::session::{ItemEdit, Locked, Session};
use gleanash_core::member::{cert_input, repair_input, Card, Cert, EpochId, Tree};
use gleanash_net::keys::{repair_proof, RoomSecrets};
use gleanash_net::pairing::PairSession;
use gleanash_store::{space, BlobKind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub(crate) struct Tmp(pub PathBuf);
impl Tmp {
    pub fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join("gleanash-safety-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    pub fn lib(&self, n: &str) -> PathBuf {
        self.0.join(n)
    }
    pub fn app(&self) -> PathBuf {
        self.0.join("appdata")
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn png(r: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(40, 30, |x, y| image::Rgb([r, (x * 6) as u8, (y * 8) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

pub(crate) fn offer(s: &Session) -> JoinOffer {
    JoinOffer { lib: s.lib_id(), relay: String::new(), keys: s.store().keys().unwrap(), ..Default::default() }
}

/// Everything `from` has that `to` lacks, through the seam (as the engine).
pub(crate) fn sync(from: &Session, to: &Session) {
    from.store().flush_now().unwrap();
    let d = from.store().delta_for(&to.store().hello().v).unwrap();
    let ap = to.store().apply_delta(&d).unwrap();
    if !ap.changed.is_empty() {
        to.refresh();
    }
    to.store().flush_now().unwrap();
}
pub(crate) fn sync2(a: &Session, b: &Session) {
    sync(a, b);
    sync(b, a);
}

fn trash(s: &Session, id: &str) {
    s.edit(&[id.to_string()], &ItemEdit { trash: Some(true), ..Default::default() }).unwrap();
}

pub(crate) fn live(s: &Session, id: &str) -> bool {
    s.library().item(id).is_some()
}

#[test]
fn empty_trash_on_one_device_restore_on_another() {
    let t = Tmp::new("undo2");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.app(), &offer(&a), "password1").unwrap();
    let x = a.add_file(&png(1), "keep-me.png", None, "").unwrap();
    let y = a.add_file(&png(2), "other.png", None, "").unwrap();
    sync2(&a, &b);
    trash(&a, &x.id);
    trash(&a, &y.id);
    a.empty_trash().unwrap();
    sync2(&a, &b);
    assert!(!live(&a, &x.id) && !live(&b, &x.id), "deleted everywhere");
    // Both devices keep it (the one that deleted and the one that received the delete).
    for s in [&a, &b] {
        let rows = s.recently_deleted();
        let r = rows.iter().find(|r| r.id == x.id).expect("kept");
        assert_eq!((r.name.as_str(), r.kind.as_str(), r.locked, r.days_left), ("keep-me", "item", false, 30));
    }
    // Restored on B: a new write that reaches A as an edit, out of the trash.
    assert_eq!(b.restore_deleted(&[x.id.clone()]).unwrap(), vec![x.id.clone()]);
    sync2(&a, &b);
    for s in [&a, &b] {
        let it = s.library().item(&x.id).cloned().expect("back");
        assert!(!it.deleted && it.name == "keep-me");
        assert!(!s.recently_deleted().iter().any(|r| r.id == x.id), "alive: not listed");
        assert!(s.recently_deleted().iter().any(|r| r.id == y.id), "the other one is still there");
    }
    // A's files were kept by the grace rule: the original opens.
    assert_eq!(a.read_file(&x.id, "original").unwrap(), png(1));
    assert!(a.store().has_blob(&x.id, BlobKind::Thumb));
    // "Delete now" on A: only A's list.
    assert_eq!(a.forget_deleted(&[y.id.clone()]).unwrap(), 1);
    assert!(!a.recently_deleted().iter().any(|r| r.id == y.id));
    assert!(b.recently_deleted().iter().any(|r| r.id == y.id));
    // A restore of something not kept does nothing.
    assert!(a.restore_deleted(&[y.id.clone()]).unwrap().is_empty());
}

/// The restore races an edit B made without seeing the delete: B's edit
/// already survives the delete, so the record is alive and not listed;
/// a restore then changes nothing. Then a restore racing a concurrent
/// delete: the restore's dot is not covered by the other delete, it stays.
#[test]
fn restore_races_a_concurrent_edit_and_a_concurrent_delete() {
    let t = Tmp::new("race");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.app(), &offer(&a), "password1").unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    sync2(&a, &b);
    trash(&a, &x.id);
    a.empty_trash().unwrap();
    b.edit(&[x.id.clone()], &ItemEdit { star: Some(4), ..Default::default() }).unwrap();
    assert!(a.recently_deleted().iter().any(|r| r.id == x.id));
    sync2(&a, &b);
    assert!(live(&a, &x.id) && live(&b, &x.id), "the unseen edit won over the delete");
    assert!(a.recently_deleted().is_empty(), "alive: nothing to restore");
    assert!(a.restore_deleted(&[x.id.clone()]).unwrap().is_empty());
    // Now both delete it, A restores while B, not having seen the restore,
    // deletes again (its own later delete of the version it holds).
    trash(&a, &x.id);
    a.empty_trash().unwrap();
    sync2(&a, &b);
    assert!(!live(&a, &x.id) && !live(&b, &x.id));
    assert_eq!(a.restore_deleted(&[x.id.clone()]).unwrap().len(), 1);
    let y = b.add_file(&png(3), "y.png", None, "").unwrap();
    b.edit(&[y.id.clone()], &ItemEdit { trash: Some(true), ..Default::default() }).unwrap();
    b.empty_trash().unwrap(); // B's delete of y, concurrent with A's restore of x
    sync2(&a, &b);
    sync2(&a, &b);
    assert!(live(&a, &x.id) && live(&b, &x.id), "the restore survives B's concurrent writes");
    assert_eq!(a.library().item(&x.id).unwrap().star, 4, "content as kept");
    assert!(!live(&a, &y.id));
}

#[test]
fn a_locked_folder_item_is_restorable_only_with_the_folder_open() {
    let t = Tmp::new("locked");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.app(), &offer(&a), "password1").unwrap();
    let f = a.create_folder("Secret", None).unwrap();
    let x = a.add_file(&png(5), "secret.png", Some(&f.id), "").unwrap();
    a.lock_folder(&f.id, "folder-pw").unwrap();
    sync2(&a, &b);
    trash(&a, &x.id);
    a.empty_trash().unwrap();
    sync2(&a, &b);
    // B never opened the folder: the row says nothing about the content.
    let row = b.recently_deleted().into_iter().find(|r| r.id == x.id).expect("kept as sealed bytes");
    assert!(row.locked && row.name.is_empty());
    assert!(b.restore_deleted(&[x.id.clone()]).is_err());
    b.unlock_folder(&f.id, "folder-pw").unwrap();
    assert_eq!(b.recently_deleted().into_iter().find(|r| r.id == x.id).unwrap().name, "secret");
    b.restore_deleted(&[x.id.clone()]).unwrap();
    sync2(&a, &b);
    let v = b.store().with(|r| r.record(&x.id).unwrap().vers.clone());
    assert!(v.iter().all(|v| v.k.as_deref().is_some()), "sealed with the folder key again");
    assert!(live(&a, &x.id));
}

// ---------------------------------------------------------------- out of space

#[test]
fn full_disk_banner_refusals_and_recovery() {
    let t = Tmp::new("full");
    let dir = t.lib("a");
    let a = Session::create(&dir, &t.app(), "L", "password1").unwrap();
    let got: Arc<Mutex<Vec<Reply>>> = Arc::default();
    let g = got.clone();
    a.attach(Box::new(move |r| g.lock().unwrap().push(r)));
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    a.store().flush_now().unwrap();
    space::limit(&dir, 20);
    // The first change that does not fit is kept in memory (unsaved), the
    // next is refused with the drive in the message.
    let _ = a.edit(&[x.id.clone()], &ItemEdit { star: Some(1), ..Default::default() });
    let e = a.edit(&[x.id.clone()], &ItemEdit { star: Some(2), ..Default::default() }).unwrap_err();
    let sp = a.space();
    assert!(sp.full.is_some() && sp.unsaved && !sp.read_only && !sp.text.is_empty(), "{sp:?}");
    assert!(e.contains(&sp.full.as_ref().unwrap().drive), "{e}");
    assert!(a.add_file(&png(2), "y.png", None, "").is_err(), "adding needs space too");
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let notices = |g: &Arc<Mutex<Vec<Reply>>>| g.lock().unwrap().iter().filter_map(|r| if let Reply::Notice(t) = r { Some(t.clone()) } else { None }).collect::<Vec<_>>();
    let n = notices(&got);
    assert_eq!(n.iter().filter(|t| t.contains(&sp.full.as_ref().unwrap().drive)).count(), 1, "told once: {n:?}");
    space::limit(&dir, u64::MAX);
    a.store().flush_now().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1200));
    assert!(a.space().full.is_none() && !a.space().unsaved);
    assert_eq!(notices(&got).len(), n.len() + 1, "told that it goes on");
    a.edit(&[x.id.clone()], &ItemEdit { star: Some(2), ..Default::default() }).unwrap();
}

#[test]
fn opening_on_a_full_disk_is_read_only() {
    let t = Tmp::new("ro");
    let dir = t.lib("a");
    let app = t.app();
    let a = Session::create(&dir, &app, "L", "password1").unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    a.store().flush_now().unwrap();
    let id = a.store().device();
    drop(a);
    // As after a kill or a copy: no clean marker, so the next open must write a new id.
    std::fs::remove_dir_all(app.join("devices")).unwrap();
    space::limit(&dir, 0);
    space::limit(&app, 0);
    let l = Locked::open(&dir, &app).unwrap();
    let k = l.key_for("password1").unwrap();
    let s = l.unlock(k).unwrap();
    assert!(s.space().read_only);
    assert_eq!(s.library().item(&x.id).unwrap().name, "x");
    assert_eq!(s.read_file(&x.id, "original").unwrap(), png(1));
    assert!(s.edit(&[x.id.clone()], &ItemEdit { star: Some(1), ..Default::default() }).is_err());
    assert!(s.start_sync(crate::sync::SyncOpts { relay: "wss://relay.invalid".into(), direct: false, tunnel_limit: 0, instance: String::new(), state_path: None, stun: None, timeouts: None }).is_err());
    drop(s);
    space::limit(&dir, u64::MAX);
    space::limit(&app, u64::MAX);
    let l = Locked::open(&dir, &app).unwrap();
    let k = l.key_for("password1").unwrap();
    let s = l.unlock(k).unwrap();
    assert!(!s.space().read_only);
    assert_ne!(s.store().device(), id, "no marker: a new id, as always");
}

// ---------------------------------------------------------------- folder copies, rejoin (§4.2)

/// A copy of the library folder as it is now: what a person makes by copying the folder to another PC (or
/// restoring a disk image). The store's own files; its lock and temporary files are not copied. App data
/// (device marker, identity) is not in the folder: the copy opens as a new device and a new member.
pub(crate) fn copy_library(a: &Session, to: &std::path::Path) {
    fn walk(from: &std::path::Path, to: &std::path::Path, top: bool) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let n = e.file_name();
            if top && (n == "lock" || n == "tmp") {
                continue;
            }
            let p = e.path();
            if p.is_dir() {
                walk(&p, &to.join(&n), false);
            } else {
                std::fs::copy(&p, to.join(&n)).unwrap();
            }
        }
    }
    a.store().flush_now().unwrap();
    walk(&a.dir(), to, true);
}

pub(crate) fn offer_member(a: &Session) -> JoinOffer {
    let id = crate::member::Ident::generate();
    let mut hello = crate::member::hello_keys(&id);
    hello.insert("t".into(), "pair_hello".into());
    let hello = serde_json::Value::Object(hello);
    let extra = a.pair_member(&hello).unwrap();
    JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), extra, ident: Some(id.stored().to_vec()) }
}

/// The PC's library folder is copied (a person copying it to another PC, or restoring a disk image: a
/// backup is no such copy any more), the phone goes on (a new item, a
/// delete), the PC dies with its app data; the copy on a new PC is a new device and a new member; it syncs
/// with the phone (newer records arrive, nothing deleted comes back), is admitted by the phone (as `다시 연결`
/// does), and can then disconnect the dead PC.
#[test]
fn a_copied_folder_on_a_new_pc_rejoins_the_phone() {
    let t = Tmp::new("restore");
    let pw = "password1";
    let a = Session::create(&t.lib("pc"), &t.app(), "L", pw).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let y = a.add_file(&png(2), "y.png", None, "").unwrap();
    let p = Session::create_joined(&t.lib("phone"), &t.lib("phone-app"), &offer_member(&a), pw).unwrap();
    sync2(&a, &p);
    sync2(&a, &p);
    copy_library(&a, &t.lib("pc-new"));
    sync2(&a, &p);
    let dev_a = a.store().device();
    let member_a = a.member_file().me();
    // After the backup: the phone adds z and deletes y; the PC gets it, then dies.
    let z = p.add_address("https://example.com/z.png", None).unwrap();
    p.edit(&[y.id.clone()], &ItemEdit { trash: Some(true), ..Default::default() }).unwrap();
    p.empty_trash().unwrap();
    sync2(&p, &a);
    drop(a);
    std::fs::remove_dir_all(t.lib("pc")).unwrap();
    std::fs::remove_dir_all(t.app()).unwrap();
    // New PC.
    let app2 = t.lib("app-new");
    let l = Locked::open(&t.lib("pc-new"), &app2).unwrap();
    let k = l.key_for(pw).unwrap();
    let r = l.unlock(k).unwrap();
    assert_ne!(r.store().device(), dev_a, "a new device id");
    assert_ne!(r.member_file().me(), member_a, "a new identity: identity keys are not in the folder");
    assert!(r.library().item(&y.id).is_some(), "the copy's state: y still there");
    sync2(&r, &p);
    sync2(&r, &p);
    assert!(r.library().item(&z.id).is_some(), "the phone's newer item arrived");
    assert!(r.library().item(&y.id).is_none() && p.library().item(&y.id).is_none(), "y, deleted after the backup, stays deleted");
    assert_eq!(r.read_file(&x.id, "original").unwrap(), png(1), "originals from the copy");
    assert!(r.store().with(|q| q.digest()) == p.store().with(|q| q.digest()));
    // Membership: not a member until a member admits it (the bound library's root key is gone).
    assert!(!p.members().contains_key(&r.member_file().me()));
    let extra = p.pair_member(&r.repair_hello(&pair_session(1)).unwrap()).unwrap();
    r.apply_repair(&r.lib_id(), &extra).unwrap();
    sync2(&r, &p);
    let mf = p.member_file();
    r.docs_arrived(mf.rekeys, mf.admits);
    assert!(p.members().contains_key(&r.member_file().me()) || r.members().contains_key(&r.member_file().me()), "admitted by the phone");
    // The dead PC's member can be disconnected from the restored one.
    let targets = r.removal_targets(&member_a, false);
    assert!(targets.contains(&member_a));
    r.disconnect(targets).unwrap();
    assert_eq!(r.epoch_id().n, 1, "a new key epoch without the dead PC");
}

// ---------------------------------------------------------------- restore across a disconnect (VERIFY_FINDINGS G8)

pub(crate) fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t0 = std::time::Instant::now();
    while !f() {
        assert!(t0.elapsed().as_secs() < 30, "timed out: {what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The follow thread has reset the store (the base is then fed by hand).
pub(crate) fn reset_done(s: &Session) -> bool {
    s.member_file().follow.as_ref().is_none_or(|f| f.reset) && s.member_idle()
}

/// `who` hears `from`'s membership documents and does what the engine decides.
pub(crate) fn hear(from: &Session, who: &Arc<Session>) {
    let mf = from.member_file();
    who.docs_arrived(mf.rekeys, mf.admits);
    let m = who.member_file();
    who.decided(gleanash_core::member::decide(&m.tree(), &m.me(), &m.chain, &who.epoch_id(), &Default::default()));
}

/// A follower that was told to follow: once its store is reset, the base
/// from `base`, then what the engine does after (base ready, more syncs).
pub(crate) fn follow_from(base: &Session, f: &Arc<Session>, to: &gleanash_core::member::EpochId) {
    wait_for("the follow resets the store", || f.epoch_id() == *to && reset_done(f));
    sync(base, f);
    f.base_ready();
    sync2(base, f);
    f.base_ready();
}

pub(crate) fn name_of(s: &Session, id: &str) -> Option<String> {
    s.library().item(id).map(|i| i.name.clone())
}

fn named(s: &Session, id: &str, n: &str) {
    s.edit(&[id.to_string()], &ItemEdit { name: Some(n.into()), ..Default::default() }).unwrap();
}

/// A checkpoint of `s`'s vector as it is now, dated `t`: a time in the past, as
/// `note_seen` would have taken it then. It goes into the list itself, in time
/// order, not through `Seen::record`: that skips a vector equal to the last
/// one noted, and the session's watcher notes the same vector a moment after
/// a delta was applied, so whenever the watcher came first no old checkpoint
/// was left and the follow carried nothing.
fn checkpoint_at(s: &Session, t: u64) -> gleanash_core::vclock::VClock {
    let v = s.store().with(|r| r.vector().clone());
    let mut mf = s.member.file.lock().unwrap();
    let i = mf.seen.0.partition_point(|(x, _)| *x <= t);
    mf.seen.0.insert(i, (t, v.clone()));
    v
}

/// The issuer of a disconnect: after it, nothing is left to replay, so it is
/// not "following" (the sidebar's "키를 바꾸는 중" is `following`).
#[test]
fn the_issuer_is_settled_after_a_disconnect() {
    let t = Tmp::new("issuer");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    sync2(&a, &b);
    sync2(&a, &b);
    // A's log: edits, a delete, a folder.
    named(&a, &x.id, "x by A");
    let y = a.add_file(&png(2), "y.png", None, "").unwrap();
    trash(&a, &y.id);
    a.empty_trash().unwrap();
    a.create_folder("F", None).unwrap();
    sync2(&a, &b);
    a.disconnect(a.removal_targets(&b.member_file().me(), true)).unwrap();
    assert_eq!(a.epoch_id().n, 1);
    assert!(a.member_file().follow.is_none(), "the issuer has nothing left to replay: {:?}", a.member_file().follow.map(|f| f.todo));
    assert!(a.compute_status().rekeying.is_none(), "not shown as following");
    assert_eq!(name_of(&a, &x.id).as_deref(), Some("x by A"));
    assert!(!live(&a, &y.id), "nothing deleted comes back");
}

/// A disconnects B, then D right after. A member (C) that followed
/// the first rekey writes in epoch 1; that write reaches A after A took the
/// second rekey's cut but before A's store moved to epoch 2 (the engine was
/// still running there). A's replica, the base of epoch 2, must not hold it:
/// it is an epoch-1 write beyond the closing cut, and every follower's guard
/// would refuse A whole ("sent 1 writes of a closed key epoch"). C's edit
/// still arrives: its own replay in epoch 2.
#[test]
fn a_write_arriving_between_the_cut_and_the_epoch_switch_stays_out_of_the_base() {
    let t = Tmp::new("cut-race");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    let d = Session::create_joined(&t.lib("d"), &t.lib("d-app"), &offer_member(&a), pw).unwrap();
    for s in [&b, &c, &d] {
        sync2(&a, s);
    }
    for s in [&b, &c, &d] {
        sync2(&a, s);
    }
    a.disconnect(a.removal_targets(&b.member_file().me(), false)).unwrap();
    assert_eq!(a.epoch_id().n, 1);
    hear(&a, &c);
    follow_from(&a, &c, &a.epoch_id());
    sync2(&a, &c);
    // C writes in epoch 1; A has not seen it.
    named(&c, &x.id, "x by C");
    c.store().flush_now().unwrap();
    // Between A's cut and its epoch switch, C's write is sent to A (on
    // another thread, as the engine). Waits up to a second for it.
    let (a2, c2) = (a.clone(), c.clone());
    *a.member.issue_hook.lock().unwrap() = Some(Box::new(move || {
        let (a3, c3) = (a2.clone(), c2.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(delta) = c3.store().delta_for(&a3.store().hello().v) {
                let _ = a3.store().apply_delta(&delta);
            }
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(std::time::Duration::from_secs(1));
    }));
    a.disconnect(a.removal_targets(&d.member_file().me(), false)).unwrap();
    *a.member.issue_hook.lock().unwrap() = None;
    assert_eq!(a.epoch_id().n, 2);
    let bad: Vec<_> = a.store().with(|r| r.records().flat_map(|rec| rec.vers.iter().filter(|v| !r.admissible(v)).map(|v| v.dot.clone()).collect::<Vec<_>>()).collect());
    assert!(bad.is_empty(), "A's base holds closed-epoch writes beyond the cut: {bad:?}");
    // C follows epoch 2 from A: A is not refused, and C's edit is replayed.
    hear(&a, &c);
    follow_from(&a, &c, &a.epoch_id());
    sync2(&a, &c);
    assert_eq!(name_of(&c, &x.id).as_deref(), Some("x by C"));
    assert_eq!(name_of(&a, &x.id).as_deref(), Some("x by C"));
}

/// A adds a photo and syncs it to B and D, not to C. C
/// disconnects A; B and D follow C, whose replica (the base) lacks the photo.
/// B holds a checkpoint from before the rekey (`at` − 10 min) that covers the
/// photo, so its follow carries it into the new epoch ([`carry::adopt`]); D
/// has no checkpoint old enough and carries nothing. What A writes after it
/// was cut off reaches B and D before they hear of the rekey: neither takes
/// it into the new epoch (B's checkpoint predates it).
#[test]
fn a_photo_synced_to_a_follower_but_not_to_the_issuer_is_carried() {
    let t = Tmp::new("carry");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    let d = Session::create_joined(&t.lib("d"), &t.lib("d-app"), &offer_member(&a), pw).unwrap();
    for _ in 0..2 {
        for s in [&b, &c, &d] {
            sync2(&a, s);
        }
    }
    // A adds a photo; B and D get it, C does not.
    let p = a.add_file(&png(7), "p.png", None, "").unwrap();
    sync(&a, &b);
    sync(&a, &d);
    assert!(live(&b, &p.id) && live(&d, &p.id) && !live(&c, &p.id));
    // B's checkpoint, 20 minutes old, covers the photo (as `note_seen` would
    // have taken it then). D's (taken by the session as remote changes
    // arrive) are all recent.
    let old = gleanash_store::now_ms() - 20 * 60 * 1000;
    checkpoint_at(&b, old);
    assert!(d.member_file().seen.0.iter().all(|(t, _)| *t > old + 60 * 1000));
    // C disconnects A.
    c.disconnect(c.removal_targets(&a.member_file().me(), false)).unwrap();
    assert_eq!(c.epoch_id().n, 1);
    assert!(!live(&c, &p.id), "the base lacks the photo");
    // A, not knowing yet, writes a new item; B and D get it (and take fresh
    // checkpoints, too recent to count). (An edit of the photo by A now would
    // replace its pre-cut version in B's replica: then nothing of it is
    // carried, as `carry::adopt` says.)
    let z = a.add_address("https://example.com/after-cut.png", None).unwrap();
    sync(&a, &b);
    sync(&a, &d);
    b.note_seen();
    d.note_seen();
    assert!(live(&b, &z.id));
    // D, then B, hear the rekey and follow C (D first: B's follow sends what
    // it carried to C).
    let to = c.epoch_id();
    for f in [&d, &b] {
        hear(&c, f);
        follow_from(&c, f, &to);
        wait_for("the follow settles", || f.member_idle() && f.member_file().follow.is_none());
        assert_eq!(f.epoch_id(), to);
        assert!(!live(f, &z.id), "A's post-cut item stays out of the new epoch");
        if Arc::ptr_eq(f, &d) {
                }
    }
    // B carried the photo; D did not.
    assert!(live(&b, &p.id), "B's follow carries the photo the base lacked");
    assert_eq!(name_of(&b, &p.id), name_of(&a, &p.id));
    // The photo reaches C and D through B, in the new epoch.
    sync2(&b, &c);
    sync2(&c, &d);
    assert!(live(&c, &p.id) && live(&d, &p.id));
    assert!(!live(&c, &z.id) && !live(&d, &z.id));
    assert!(b.store().with(|q| q.digest()) == c.store().with(|q| q.digest()));
    assert!(live(&b, &x.id));
}

/// B follows C's rekey but the base has not come yet (its replay
/// has not run), and D's rekey from that epoch arrives: B follows again. The
/// photo B's first follow carried (A's, which C's base lacks) is only in that
/// follow's entries until a replay commits it, so the second follow must keep
/// them. Before, it started from the log alone and the photo was gone.
#[test]
fn a_second_follow_before_the_base_keeps_what_the_first_carried() {
    let t = Tmp::new("carry-twice");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    let d = Session::create_joined(&t.lib("d"), &t.lib("d-app"), &offer_member(&a), pw).unwrap();
    for _ in 0..2 {
        for s in [&b, &c, &d] {
            sync2(&a, s);
        }
    }
    // A adds a photo; only B gets it.
    let p = a.add_file(&png(7), "p.png", None, "").unwrap();
    sync(&a, &b);
    assert!(live(&b, &p.id) && !live(&c, &p.id) && !live(&d, &p.id));
    let old = gleanash_store::now_ms() - 20 * 60 * 1000;
    checkpoint_at(&b, old);
    // C disconnects A; D follows C and disconnects C.
    c.disconnect(c.removal_targets(&a.member_file().me(), false)).unwrap();
    let e1 = c.epoch_id();
    hear(&c, &d);
    follow_from(&c, &d, &e1);
    wait_for("D settles", || d.member_idle() && d.member_file().follow.is_none());
    d.disconnect(d.removal_targets(&c.member_file().me(), false)).unwrap();
    let e2 = d.epoch_id();
    assert_eq!(e2.n, 2);
    // B hears C's rekey and resets its store, but the base is not fed.
    hear(&c, &b);
    wait_for("B's first follow resets the store", || b.epoch_id() == e1 && reset_done(&b));
    assert!(b.member_file().follow.as_ref().is_some_and(|f| !f.based));
    assert!(!live(&b, &p.id), "the photo is only in the follow's entries now");
    // D's rekey arrives: B follows again, then gets D's base.
    hear(&d, &b);
    follow_from(&d, &b, &e2);
    wait_for("B settles", || b.member_idle() && b.member_file().follow.is_none());
    assert_eq!(b.epoch_id(), e2);
    assert!(live(&b, &p.id), "the photo the first follow carried survives the second");
}

/// The issuer replays its own log into its own replica, which is
/// the base. A record it created and erased has a tomb in it (so has the old
/// device entry the issue moves), so its entries are dropped, not held for a
/// concurrent edit that can never come: nothing is left pending after the
/// disconnect, and `pending_edits` can reach 0.
#[test]
fn the_issuer_holds_nothing_for_a_record_it_erased() {
    let t = Tmp::new("issuer-erased");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    for _ in 0..2 {
        for s in [&b, &c] {
            sync2(&a, s);
        }
    }
    let x = a.add_file(&png(3), "x.png", None, "").unwrap();
    named(&a, &x.id, "x edited");
    trash(&a, &x.id);
    a.empty_trash().unwrap();
    assert!(!live(&a, &x.id));
    a.disconnect(a.removal_targets(&c.member_file().me(), false)).unwrap();
    assert!(a.member_file().held.is_none(), "held: {:?}", a.member_file().held.map(|h| h.todo.iter().map(|e| e.id.clone()).collect::<Vec<_>>()));
    assert!(a.member_file().follow.is_none());
}

/// Path 1: the checksum repair (`Replica::restore_lost`) takes back a
/// version that is covered by B's vector but not held: one the record's later
/// state replaced (here: deleted). A, once cut off, offers B such a dot with
/// content of its choosing, at B's own vector; B's checkpoint of before the
/// rekey covers the dot, so [`carry::adopt`] used to carry it into the new
/// epoch. B logs the dots a repair revived with the local time; one revived
/// after the checkpoint is not carried (promise 35).
#[test]
fn a_version_revived_by_the_checksum_repair_after_the_checkpoint_is_not_carried() {
    use gleanash_core::merge::kind;
    use gleanash_core::{ListEntry, Record};
    let t = Tmp::new("carry-revived");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    for _ in 0..2 {
        for s in [&b, &c] {
            sync2(&a, s);
        }
    }
    // A adds a photo, then deletes it for good. B gets the deletion (a tomb) and
    // never holds the photo's version; C gets neither.
    let p = a.add_file(&png(7), "p.png", None, "").unwrap();
    let first: Vec<_> = a.store().with(|r| r.record(&p.id).unwrap().vers.clone());
    assert!(!first.is_empty());
    trash(&a, &p.id);
    a.empty_trash().unwrap();
    sync(&a, &b);
    assert!(!live(&b, &p.id) && !live(&c, &p.id));
    // B's checkpoint, 20 minutes old, covers every dot of that.
    let old = gleanash_store::now_ms() - 20 * 60 * 1000;
    let v = checkpoint_at(&b, old);
    assert!(first.iter().all(|x| v.covers(&x.dot)));
    // C disconnects A (its base lacks all of it).
    c.disconnect(c.removal_targets(&a.member_file().me(), false)).unwrap();
    assert_eq!(c.epoch_id().n, 1);
    // A, cut off but not knowing, meets B in the old room at B's vector, and its
    // listing names the covered dots: B's repair takes them back.
    b.store().flush_now().unwrap();
    let mut l = b.store().listing().unwrap();
    assert_eq!(l.vs, b.store().with(|r| r.vector().clone()));
    let e: &mut ListEntry = l.entries.iter_mut().find(|e| e.id == p.id).expect("B holds the tomb's record");
    e.vers = first.iter().map(|x| x.dot.clone()).collect();
    let lost = b.store().lost_wants(&l);
    assert_eq!(lost.len(), first.len());
    let rec = Record { id: p.id.clone(), kind: kind::ITEM.into(), vers: first.clone(), tombs: vec![] };
    b.store().restore_lost(&l, &[rec]).unwrap();
    b.refresh();
    b.note_seen();
    assert!(live(&b, &p.id), "the repair took the version back (the old room's rules)");
    // B hears of the rekey and follows C.
    let to = c.epoch_id();
    hear(&c, &b);
    follow_from(&c, &b, &to);
    wait_for("the follow settles", || b.member_idle() && b.member_file().follow.is_none());
    assert_eq!(b.epoch_id(), to);
    assert!(!live(&b, &p.id), "a version revived after the checkpoint stays out of the new epoch");
    sync2(&b, &c);
    assert!(!live(&c, &p.id));
    assert!(live(&b, &x.id));
}

/// Path 2: the margin of the carry is taken from the issuer's clock
/// (`at`). An issuer whose clock runs 30 minutes fast would put the margin
/// past what B received after the cut. B counts a rekey at the earlier of
/// `at` and when it first received it, so only what it held 10 minutes before
/// it heard of the rekey is carried. (The clock is faked by moving the time B
/// first heard of the rekey 30 minutes back: only the difference counts.)
#[test]
fn a_fast_issuer_clock_does_not_carry_what_arrived_after_the_cut() {
    let t = Tmp::new("carry-fast-clock");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let x = a.add_file(&png(1), "x.png", None, "").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    for _ in 0..2 {
        for s in [&b, &c] {
            sync2(&a, s);
        }
    }
    let p = a.add_file(&png(7), "p.png", None, "").unwrap();
    sync(&a, &b);
    let now = gleanash_store::now_ms();
    checkpoint_at(&b, now - 50 * 60 * 1000);
    c.disconnect(c.removal_targets(&a.member_file().me(), false)).unwrap();
    let to = c.epoch_id();
    // A, cut off, writes on; B takes it in and checkpoints it (15 minutes "ago").
    let z = a.add_address("https://example.com/after-cut.png", None).unwrap();
    sync(&a, &b);
    assert!(live(&b, &z.id));
    checkpoint_at(&b, now - 15 * 60 * 1000);
    // B first heard of the rekey 30 minutes before its `at` (a fast issuer clock).
    b.member.file.lock().unwrap().heard.insert(to.id.clone(), now - 30 * 60 * 1000);
    hear(&c, &b);
    follow_from(&c, &b, &to);
    wait_for("the follow settles", || b.member_idle() && b.member_file().follow.is_none());
    assert_eq!(b.epoch_id(), to);
    assert!(live(&b, &p.id), "what B held an hour before it heard of the rekey is carried");
    assert!(!live(&b, &z.id), "what came after the cut is not, whatever the issuer's clock says");
    assert!(live(&b, &x.id));
}

struct Restored {
    a: Arc<Session>,
    r: Arc<Session>,
    ids: Vec<String>,
}

/// A and the phones `others` (members); `before` (returns ids); A's folder is
/// copied; `between` (the disconnects); a new PC opens the copy, is
/// admitted by A's code (다시 연결) and follows A into A's epoch. (A stays
/// alive: it is the member that admits, and plays the lost PC.)
fn restore_after(t: &Tmp, n_others: usize, before: impl FnOnce(&Arc<Session>, &[Arc<Session>]) -> Vec<String>, between: impl FnOnce(&Arc<Session>, &[Arc<Session>], &[String])) -> Restored {
    let pw = "password1";
    let a = Session::create(&t.lib("pc"), &t.app(), "L", pw).unwrap();
    let others: Vec<Arc<Session>> = (0..n_others).map(|i| Session::create_joined(&t.lib(&format!("o{i}")), &t.lib(&format!("o{i}-app")), &offer_member(&a), pw).unwrap()).collect();
    for _ in 0..2 {
        for o in &others {
            sync2(&a, o);
        }
    }
    let ids = before(&a, &others);
    copy_library(&a, &t.lib("pc-new"));
    between(&a, &others, &ids);
    let l = Locked::open(&t.lib("pc-new"), &t.lib("app-new")).unwrap();
    let k = l.key_for(pw).unwrap();
    let r = l.unlock(k).unwrap();
    assert_eq!(r.epoch_id().n, 0, "the copy is from before the disconnect");
    let hello = r.repair_hello(&pair_session(1)).unwrap();
    assert!(a.pair_member(&hello).is_err(), "a code that does not say 'restored PC'");
    let extra = a.pair_member_with(&hello, PairOpts { restored: true, ring: None }).unwrap();
    r.apply_repair(&r.lib_id(), &extra).unwrap();
    let to = a.epoch_id();
    follow_from(&a, &r, &to);
    Restored { a, r, ids }
}

/// A restored PC's identity is in no document, so a disconnect it hears of
/// before it re-pairs is not one of it: it waits, is not told it was
/// disconnected, and a code with the unknown-device switch brings it in. With
/// a folder copy of before the 연결 끊기, and of after it.
#[test]
fn a_restored_pc_that_heard_of_the_removal_first_waits_and_re_pairs() {
    for backup_first in [true, false] {
        let t = Tmp::new(if backup_first { "restore-heard" } else { "restore-heard-late" });
        let pw = "password1";
        let a = Session::create(&t.lib("pc"), &t.app(), "L", pw).unwrap();
        let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
        sync2(&a, &b);
        sync2(&a, &b);
        if backup_first {
            copy_library(&a, &t.lib("pc-new"));
        }
        a.disconnect(a.removal_targets(&b.member_file().me(), false)).unwrap();
        if !backup_first {
            copy_library(&a, &t.lib("pc-new"));
        }
        let l = Locked::open(&t.lib("pc-new"), &t.lib("app-new")).unwrap();
        let k = l.key_for(pw).unwrap();
        let r = l.unlock(k).unwrap();
        assert_eq!(r.epoch_id().n, u32::from(!backup_first));
        // What the engine does with the documents it brings (no engine here).
        let hear = |s: &Arc<Session>| {
            s.docs_arrived(a.member_file().rekeys, vec![]);
            let m = s.member_file();
            s.decided(gleanash_sync::decide_here(&m.tree(), &m.me(), &m.chain, &s.epoch_id(), &m.answers));
        };
        hear(&r);
        let mf = r.member_file();
        assert!(mf.removed.is_none() && mf.waiting && mf.unknown && mf.waiting_at.is_none(), "waits as an unknown device: {:?}", mf.removed);
        let st = r.compute_status();
        assert!(st.waiting && st.unknown && !st.lost_branch && st.removed_by.is_none());
        assert_eq!(r.repair_refusal(), crate::member::text_repair_refused());
        hear(&b);
        assert!(!b.member_file().unknown);
        assert_eq!(b.repair_refusal(), crate::member::text_repair_removed(), "the disconnected one");
        let hello = r.repair_hello(&pair_session(1)).unwrap();
        assert!(a.pair_member(&hello).is_err(), "a code without the switch");
        let extra = a.pair_member_with(&hello, PairOpts { restored: true, ring: None }).unwrap();
        r.apply_repair(&r.lib_id(), &extra).unwrap();
        follow_from(&a, &r, &a.epoch_id());
        hear(&r);
        wait_for("the restored PC settles", || r.member_idle() && r.member_file().follow.is_none());
        let st = r.compute_status();
        assert!(!st.waiting && !st.unknown && st.removed_by.is_none());
        assert!(r.members().contains_key(&r.member_file().me()), "a member of A's epoch");
    }
}

fn settled(x: &Restored) {
    let (a, r) = (&x.a, &x.r);
    assert_eq!(r.epoch_id(), a.epoch_id());
    assert!(r.member_file().follow.is_none(), "the restored PC's follow ends: left {:?}", r.member_file().follow.map(|f| f.todo));
    assert!(r.compute_status().rekeying.is_none(), "not shown as following");
    sync2(a, r);
    assert_eq!(a.store().with(|q| q.digest()), r.store().with(|q| q.digest()), "the same state");
    assert!(r.members().contains_key(&r.member_file().me()), "a member of A's epoch");
}

/// Step 2 of the restore guidance: the restored PC disconnects the lost PC (A plays it).
fn disconnect_the_lost_pc(x: &Restored) {
    let am = x.a.member_file().me();
    let targets = x.r.removal_targets(&am, false);
    assert!(targets.contains(&am), "the lost PC is a member to disconnect");
    let n = x.r.epoch_id().n;
    x.r.disconnect(targets).unwrap();
    assert_eq!(x.r.epoch_id().n, n + 1);
    assert!(x.r.member_file().follow.is_none(), "the issuer is settled: {:?}", x.r.member_file().follow.map(|f| f.todo));
    // The lost PC hears the rekey and is out of the library.
    hear(&x.r, &x.a);
    wait_for("the lost PC learns of the disconnect", || x.a.member_file().removed.is_some());
}

/// G8: the backup is from before A disconnected B.
#[test]
fn restore_from_a_backup_taken_before_a_disconnect() {
    let t = Tmp::new("g8-one");
    let x = restore_after(
        &t,
        1,
        |a, _| {
            let ids = vec![a.add_file(&png(1), "x.png", None, "").unwrap().id, a.add_file(&png(2), "y.png", None, "").unwrap().id];
            named(a, &ids[0], "x before the backup");
            ids
        },
        |a, o, ids| {
            // After the backup: A deletes y and renames x, then disconnects B.
            trash(a, &ids[1]);
            a.empty_trash().unwrap();
            named(a, &ids[0], "x after the backup");
            a.disconnect(a.removal_targets(&o[0].member_file().me(), true)).unwrap();
        },
    );
    settled(&x);
    let (a, r, ids) = (&x.a, &x.r, &x.ids);
    assert_eq!(name_of(r, &ids[0]).as_deref(), Some("x after the backup"), "A's later edit is not undone by its old log");
    assert_eq!(name_of(a, &ids[0]).as_deref(), Some("x after the backup"));
    assert!(!live(r, &ids[1]) && !live(a, &ids[1]), "nothing deleted comes back");
    disconnect_the_lost_pc(&x);
}

/// G8 as the e2e met it: A's edits in a locked folder that is closed when
/// the backup is made and when A disconnects B.
#[test]
fn restore_from_a_backup_taken_before_a_disconnect_with_a_locked_folder() {
    let t = Tmp::new("g8-locked");
    let x = restore_after(
        &t,
        1,
        |a, _| {
            let f = a.create_folder("Secret", None).unwrap();
            let s = a.add_file(&png(7), "s.png", Some(&f.id), "").unwrap();
            a.lock_folder(&f.id, "folder-pw").unwrap();
            named(a, &s.id, "s renamed");
            a.relock(&f.id);
            vec![s.id, f.id]
        },
        |a, o, _| {
            a.disconnect(a.removal_targets(&o[0].member_file().me(), true)).unwrap();
            assert!(a.member_file().follow.is_none(), "the issuer is settled with its locked folder closed: {:?}", a.member_file().follow.map(|f| f.todo));
        },
    );
    settled(&x);
    let (a, r, ids) = (&x.a, &x.r, &x.ids);
    r.unlock_folder(&ids[1], "folder-pw").unwrap();
    assert_eq!(name_of(r, &ids[0]).as_deref(), Some("s renamed"));
    sync2(a, r);
    assert_eq!(a.store().with(|q| q.digest()), r.store().with(|q| q.digest()));
    disconnect_the_lost_pc(&x);
}

/// G8 with two disconnects between the backup and the restore: the restored
/// PC follows the whole path and can then disconnect the lost PC itself.
#[test]
fn restore_from_a_backup_taken_before_two_disconnects() {
    let t = Tmp::new("g8-two");
    let x = restore_after(
        &t,
        3,
        |a, _| vec![a.add_file(&png(3), "x.png", None, "").unwrap().id],
        |a, o, _| {
            a.disconnect(a.removal_targets(&o[0].member_file().me(), true)).unwrap();
            a.disconnect(a.removal_targets(&o[1].member_file().me(), true)).unwrap();
        },
    );
    assert_eq!(x.a.epoch_id().n, 2);
    settled(&x);
    disconnect_the_lost_pc(&x);
    assert_eq!(x.r.epoch_id().n, 3);
}

/// G8 with an edit of a remaining member next to A's own edit after the
/// backup: the old log replayed by the restored PC must not undo either.
#[test]
fn restore_from_a_backup_taken_before_a_disconnect_with_concurrent_edits() {
    let t = Tmp::new("g8-concurrent");
    let x = restore_after(
        &t,
        2,
        |a, o| {
            let id = a.add_file(&png(4), "x.png", None, "").unwrap().id;
            named(a, &id, "before the backup");
            for other in o {
                sync2(a, other);
            }
            vec![id]
        },
        |a, o, ids| {
            named(a, &ids[0], "A after the backup");
            o[1].edit(&[ids[0].clone()], &ItemEdit { add_tags: vec!["from C".into()], ..Default::default() }).unwrap();
            sync2(a, &o[1]);
            a.disconnect(a.removal_targets(&o[0].member_file().me(), true)).unwrap();
        },
    );
    settled(&x);
    let (a, r, ids) = (&x.a, &x.r, &x.ids);
    for (who, s) in [("A", a), ("restored", r)] {
        let lib = s.library();
        let it = lib.item(&ids[0]).unwrap();
        assert_eq!(it.name, "A after the backup", "{who}");
        assert!(it.tags.iter().any(|t| t == "from C"), "{who}: the remaining member's edit survives: {it:?}");
    }
    disconnect_the_lost_pc(&x);
}

// ---------------------------------------------------------------- the pairing code alone makes no member (PROTOCOL §9.4)

fn pair_session(n: u8) -> PairSession {
    PairSession { room: "ab".repeat(16), offer: format!("p-offer-{n}"), join: format!("p-join-{n}") }
}

/// A self-signed epoch-0 card of `id`, as anyone can make for any library.
fn lone_card(lib: &str, id: &Ident) -> Card {
    let (s, e, me) = (id.sign_public(), id.rk_public(), id.member_id());
    let sig = id.sign(&cert_input(lib, &s, &e, &me, &EpochId::genesis(), 1));
    Card { sign: s, rk: e, cert: Cert { by: me, epoch: EpochId::genesis(), at: 1, sig } }
}

/// A re-pair hello for the keys of `chain`'s last card, with a proof under
/// `dk` (None: no proof).
fn re_pair(lib: &str, chain: &[Card], dk: Option<&[u8; 32]>) -> serde_json::Value {
    let s = pair_session(1);
    let last = chain.last().unwrap();
    let mut h = serde_json::json!({"v": 4, "sign": last.sign, "rk": last.rk, "repair": true, "chain": chain, "session": s});
    if let Some(dk) = dk {
        let text = repair_input(lib, &s.room, &s.offer, &s.join, &last.sign, &last.rk, chain);
        h["proof"] = repair_proof(&RoomSecrets::from_dk(dk).psk, &text).into();
    }
    h
}

/// What a refused hello must leave behind: nothing.
fn membership_of(s: &Session) -> (usize, usize, usize) {
    (s.chains().len(), s.member_file().admits.len(), s.members().len())
}

/// The code is all an onlooker has. A re-pair needs a library key, over this
/// session and these keys, and a chain that binds them.
#[test]
fn a_re_pair_without_a_library_key_is_refused() {
    let t = Tmp::new("repair-attack");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    sync2(&a, &b);
    sync2(&a, &b);
    let lib = a.lib_id();
    let dk0 = a.keys().ring[0];
    let before = membership_of(&a);
    let evil = Ident::generate();
    // A made-up chain: the keys asked for under a card nobody signed.
    let mut made_up = a.member_file().chain;
    made_up.push(Card { sign: evil.sign_public(), rk: evil.rk_public(), cert: Cert { sig: "AAAA".into(), ..made_up[0].cert.clone() } });
    let lone = vec![lone_card(&lib, &evil)];
    let genuine = b.repair_hello(&pair_session(1)).unwrap();
    let mut replayed = genuine.clone();
    replayed["session"] = serde_json::to_value(pair_session(2)).unwrap();
    // b's chain and proof with the onlooker's keys.
    let mut swapped = genuine.clone();
    swapped["sign"] = evil.sign_public().into();
    swapped["rk"] = evil.rk_public().into();
    // b's sign key and chain, the onlooker's recipient key, even with the library key.
    let mut rewrapped = b.member_file().chain;
    rewrapped.last_mut().unwrap().rk = evil.rk_public();
    let mut no_proof = genuine.clone();
    no_proof.as_object_mut().unwrap().remove("proof");
    for (what, hello) in [
        ("a made-up chain, no proof", re_pair(&lib, &made_up, None)),
        ("a lone self-signed card, no proof", re_pair(&lib, &lone, None)),
        ("a proof under another key", re_pair(&lib, &lone, Some(&[7; 32]))),
        ("a made-up chain with the library key", re_pair(&lib, &made_up, Some(&dk0))),
        ("a proof from another session", replayed),
        ("another device's proof for my keys", swapped),
        ("a certified card with other keys", re_pair(&lib, &rewrapped, Some(&dk0))),
        ("a hello of the earlier version", no_proof),
    ] {
        assert!(a.pair_member(&hello).is_err(), "{what}: refused");
        assert_eq!(membership_of(&a), before, "{what}: nothing written");
    }
    // The real device still gets back in, with the admission and no forward links.
    let extra = a.pair_member(&genuine).unwrap();
    assert!(extra.contains_key("admit") && extra.contains_key("docs"));
    assert!(!extra.contains_key("path") && !extra.contains_key("links"));
}

/// A disconnected device does not come back with its identity, nor does one
/// it added that nobody else had heard of; a device it added that stayed does.
#[test]
fn a_disconnected_device_cannot_re_pair() {
    let t = Tmp::new("repair-removed");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    sync2(&a, &b);
    sync2(&a, &b);
    let kept = Session::create_joined(&t.lib("kept"), &t.lib("kept-app"), &offer_member(&b), pw).unwrap();
    sync2(&b, &kept);
    sync2(&a, &b);
    let ghost = Session::create_joined(&t.lib("ghost"), &t.lib("ghost-app"), &offer_member(&b), pw).unwrap();
    // `a` disconnects b alone: `kept` stays a member though b introduced it.
    a.disconnect(a.removal_targets(&b.member_file().me(), false)).unwrap();
    let before = membership_of(&a);
    for (what, x) in [("the disconnected device", &b), ("a device it added unseen", &ghost)] {
        let e = a.pair_member(&x.repair_hello(&pair_session(1)).unwrap()).unwrap_err();
        assert_eq!(e, crate::member::text_repair_removed(), "{what}");
        assert_eq!(membership_of(&a), before, "{what}: nothing written");
    }
    assert!(a.pair_member(&kept.repair_hello(&pair_session(1)).unwrap()).unwrap().contains_key("admit"), "the one that stayed");
}

/// Would the engine of room `room`, run by `a`, ask to admit a device that
/// says hello there with `chain`?
fn asks_to_admit(a: &Session, room: &EpochId, chain: &[Card]) -> bool {
    use gleanash_sync::{Action, Config, Input, Machine, Msg, Note, Path, Role};
    let mf = a.member_file();
    let mut h = gleanash_sync::native::StoreHost::new(a.store.clone());
    let mut m = Machine::new(Config { role: Role::Archive, room: room.clone(), ..Config::default() }, &h, None);
    m.handle(&mut h, 1, Input::Identity { member: mf.me(), chain: mf.chain.clone(), epoch: a.epoch_id() });
    let ok = gleanash_ident::verify_all(&Tree::checks(&mf.rekeys, &mf.admits)).into_iter().collect();
    m.handle(&mut h, 2, Input::Docs { rekeys: mf.rekeys.clone(), admits: mf.admits.clone(), ok });
    m.handle(&mut h, 3, Input::PeerUp { peer: "p".into(), device: "devpeer".into(), kind: "web".into(), path: Path::Direct });
    let hello = Msg::Hello { lib: a.lib_id(), device: "devpeer".into(), v: Default::default(), h: Default::default(), digest: String::new(), role: Role::Cache, proto: 1, epoch: room.clone(), linger: true, chain: chain.to_vec(), range: false, heard: false };
    let acts = m.handle(&mut h, 4, Input::Message { peer: "p".into(), msg: hello });
    acts.iter().any(|x| matches!(x, Action::Note { note: Note::AdmitWanted { .. } }))
}

/// A disconnected device still has the old key. With a code it saw, it does
/// not get back: not with a new identity, not with the card a pairing gave
/// that identity (asked with another code, or shown in an old room after a
/// later 연결 끊기), not with a card it signs under a member's name.
#[test]
fn a_disconnected_device_does_not_come_back_through_a_code_it_saw() {
    let t = Tmp::new("repair-ex-member");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    sync2(&a, &b);
    sync2(&a, &b);
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), pw).unwrap();
    sync2(&a, &c);
    sync2(&a, &c);
    let kept = Session::create_joined(&t.lib("kept"), &t.lib("kept-app"), &offer_member(&a), pw).unwrap();
    sync2(&a, &kept);
    sync2(&a, &kept);
    let lib = a.lib_id();
    let dk0 = b.keys().ring[0];
    a.disconnect(a.removal_targets(&b.member_file().me(), false)).unwrap();
    let e1 = a.epoch_id();
    let before = membership_of(&a);

    // A new identity, as a PC restored from a backup has.
    let evil = Ident::generate();
    let lone = vec![lone_card(&lib, &evil)];
    let e = a.pair_member(&re_pair(&lib, &lone, Some(&dk0))).unwrap_err();
    assert_eq!(e, crate::member::text_repair_unknown(), "a new identity");
    assert_eq!(membership_of(&a), before);

    // A kept member's name and signing key over the disconnected device's
    // recipient key, signed by it for the epoch it was a member of.
    let (bid, mut forged) = (b.identity().unwrap(), b.member_file().chain);
    let (sign, rk, by) = (kept.identity().unwrap().sign_public(), evil.rk_public(), bid.member_id());
    let sig = bid.sign(&cert_input(&lib, &sign, &rk, &by, &EpochId::genesis(), 1));
    forged.push(Card { sign, rk, cert: Cert { by, epoch: EpochId::genesis(), at: 1, sig } });
    for restored in [false, true] {
        assert!(a.pair_member_with(&re_pair(&lib, &forged, Some(&dk0)), PairOpts { restored, ring: None }).is_err(), "a member's name on other keys (restored: {restored})");
        assert_eq!(membership_of(&a), before);
    }

    // It pairs as a new device (a code it saw): a card for epoch 1.
    let mut hello = hello_keys(&evil);
    hello.insert("t".into(), "pair_hello".into());
    let hello = serde_json::Value::Object(hello);
    assert!(a.pair_member(&hello).is_err(), "a code shown without the password");
    assert!(a.pair_opts(None, false).is_err() && a.pair_opts(Some("wrong password"), false).is_err());
    let extra = a.pair_member_with(&hello, a.pair_opts(Some(pw), false).unwrap()).unwrap();
    let card: Vec<Card> = serde_json::from_value(extra["chain"].clone()).unwrap();
    // No forward link comes with a code: the old key opens nothing newer.
    assert!(!extra.contains_key("links"));
    let e = a.pair_member(&re_pair(&lib, &card, Some(&dk0))).unwrap_err();
    assert_eq!(e, crate::member::text_repair_unknown(), "with the card of a pairing");
    // After another 연결 끊기 the card is of an epoch the record never reached.
    a.disconnect(a.removal_targets(&c.member_file().me(), false)).unwrap();
    assert!(!asks_to_admit(&a, &EpochId::genesis(), &card), "not in the room of the old key");
    // In the room of the card's epoch (its key shown) it is a device the
    // rekey did not know, and is admitted as before.
    assert!(asks_to_admit(&a, &e1, &card));
    assert!(!a.members().contains_key(&evil.member_id()));

    // The person says it is a restored PC: let in. A member needs no saying.
    let r = Ident::generate();
    let restored = a.pair_member_with(&re_pair(&lib, &[lone_card(&lib, &r)], Some(&dk0)), PairOpts { restored: true, ring: None }).unwrap();
    assert!(restored.contains_key("admit"));
    assert!(a.pair_member(&kept.repair_hello(&pair_session(1)).unwrap()).unwrap().contains_key("admit"));
}

/// After a 연결 끊기 a new device gets the ring under the password instead of
/// forward links, and can open its folder later with the library's own bundle
/// (whose base is behind). The password changed since: nothing is asked.
#[test]
fn a_new_device_after_a_disconnect_joins_without_forward_links() {
    let t = Tmp::new("pair-after-cut");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    sync2(&a, &b);
    sync2(&a, &b);
    assert!(!a.pair_needs_password());
    a.disconnect(a.removal_targets(&b.member_file().me(), false)).unwrap();
    assert!(a.pair_needs_password());
    let id = Ident::generate();
    let extra = a.pair_member_with(&serde_json::Value::Object(hello_keys(&id)), a.pair_opts(Some(pw), false).unwrap()).unwrap();
    assert!(extra.contains_key("ring") && !extra.contains_key("links"));
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), extra, ident: Some(id.stored().to_vec()) };
    assert!(Session::create_joined(&t.lib("no"), &t.lib("no-app"), &offer, "wrong password").is_err());
    // The app's join asks the password the same way first (`open::join`).
    let j = crate::open::join(&t.lib("j-app"), &t.lib("j"), "", false, "AAAA-BBBB-CCCC", pw, None, Some(offer.clone()), None);
    assert!(matches!(j, crate::open::Opened::Ready(_)), "the right password joins");
    drop(j);
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer, pw).unwrap();
    assert_eq!((c.epoch_id(), c.keys().ring.clone()), (a.epoch_id(), a.keys().ring.clone()));
    drop(c);
    let c = Locked::open(&t.lib("c"), &t.lib("c-app")).unwrap();
    assert_eq!(c.key_for(pw).unwrap().len(), 2, "the library's bundle and the links made at joining");
    a.change_password(pw, "password2").unwrap();
    assert!(!a.pair_needs_password(), "the bundle is of this epoch again");
}

/// Whoever says hello first with the code and then goes away (or never has the
/// password) leaves no member record, so no later rekey wraps a key to it. The
/// real new device writes its own record.
#[test]
fn a_pairing_hello_alone_makes_no_member() {
    let t = Tmp::new("pair-race");
    let pw = "password1";
    let a = Session::create(&t.lib("a"), &t.app(), "L", pw).unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), pw).unwrap();
    assert!(!a.members().contains_key(&b.member_file().me()), "not before the new device wrote it");
    sync2(&a, &b);
    sync2(&a, &b);
    assert!(a.members().contains_key(&b.member_file().me()), "its own record arrived");
    let before = membership_of(&a);
    let evil = Ident::generate();
    let mut hello = hello_keys(&evil);
    hello.insert("t".into(), "pair_hello".into());
    let extra = a.pair_member(&serde_json::Value::Object(hello)).unwrap();
    assert!(extra.contains_key("chain"), "the bundle was served; then the connection is gone");
    assert_eq!(membership_of(&a), before);
    a.disconnect(a.removal_targets(&b.member_file().me(), true)).unwrap();
    let doc = a.member_file().rekeys.pop().expect("a rekey");
    assert!(!doc.lists(&evil.member_id()) && !doc.wraps.contains_key(&evil.member_id()), "no key for it");
    assert_eq!(doc.wraps.len(), 1, "only the issuer is left");
}
