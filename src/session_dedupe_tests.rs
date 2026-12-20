//! Equal content on the desktop session (G1–G8 at
//! this level): two devices adding the same file offline, edits of merged
//! entries, trash, locked folders, add-time prevention, 정리, the back-fill
//! by two archives at once, and a representative changing under a selection.
//! Also the back-fill of palette shares.

use super::*;
use crate::backend::Reply;
use crate::pairing::JoinOffer;
use gleanash_shared::{BatchRequest, ItemPatch};

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join("gleanash-dedupe-tests").join(format!("{name}-{}", gleanash_store::new_id()));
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

fn pair(t: &Tmp) -> (Arc<Session>, Arc<Session>) {
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined(&t.lib("b"), &t.app(), &offer, "password1").unwrap();
    sync2(&a, &b);
    (a, b)
}
fn sync(from: &Session, to: &Session) {
    let d = from.store().delta_for(&to.store().hello().v).unwrap();
    let ap = to.store().apply_delta(&d).unwrap();
    to.store().flush_now().unwrap(); // as the engine before it acks (A1)
    if !ap.changed.is_empty() {
        to.refresh();
    }
}
fn sync2(a: &Session, b: &Session) {
    sync(a, b);
    sync(b, a);
}
fn reopen(dir: &Path, app: &Path) -> Arc<Session> {
    let l = Locked::open(dir, app).unwrap();
    let k = l.key_for("password1").unwrap();
    l.unlock(k).unwrap()
}
fn records(s: &Session) -> usize {
    s.store().with(|r| r.records().filter(|x| x.is_live() && x.kind == kind::ITEM).count())
}
/// An item as an older app or the import tool wrote it: no content hash.
fn old_item(s: &Session, bytes: &[u8], name: &str) -> String {
    let id = gleanash_store::new_id();
    let (n, mut f) = s.store_blobs(&id, bytes, name).unwrap();
    f.ch.clear();
    s.commit_new_file(&id, n, f, None, "").unwrap();
    id
}
/// The sealed original of `id` copied from one device to another (what the
/// engine's transfer does), so both hold it.
fn copy_original(from: &Session, to: &Session, id: &str) {
    let len = from.store().blob_len(id, BlobKind::Original).unwrap();
    let b = from.store().read_blob(id, BlobKind::Original, 0, len as usize).unwrap();
    to.store().put_original(id, &mut &b[..]).unwrap();
}
fn batch(s: &Session, id: &str, action: &str) {
    s.batch(&BatchRequest { ids: vec![id.into()], action: action.into(), ..Default::default() }).unwrap();
}

#[test]
fn same_file_added_offline_on_two_devices_shows_once() {
    let t = Tmp::new("offline");
    let (a, b) = pair(&t);
    let (fa, fb) = (a.create_folder("From A", None).unwrap(), a.create_folder("From B", None).unwrap());
    sync2(&a, &b);
    // Offline: each adds the same file with its own tag and folder.
    let x = a.add_file(&png(1), "same.png", Some(&fa.id), "").unwrap();
    a.patch(&x.id, &ItemPatch { tags: Some(vec!["a-tag".into()]), ..Default::default() }).unwrap();
    let y = b.add_file(&png(1), "same.png", Some(&fb.id), "").unwrap();
    b.patch(&y.id, &ItemPatch { tags: Some(vec!["b-tag".into()]), ..Default::default() }).unwrap();
    sync2(&a, &b);
    let rep = x.id.clone().min(y.id.clone());
    for s in [&a, &b] {
        let lib = s.library();
        assert_eq!(lib.items.len(), 1, "one entry (E4b / G2)");
        let it = &lib.items[0];
        assert_eq!(it.id, rep, "the representative is the smaller id");
        assert_eq!(it.tags, ["a-tag", "b-tag"]);
        let mut fs = it.folders.clone();
        fs.sort();
        let mut want = vec![fa.id.clone(), fb.id.clone()];
        want.sort();
        assert_eq!(fs, want);
        assert_eq!(it.members.len(), 2);
        assert_eq!(records(s), 2, "the store keeps both records (G8: merging writes nothing)");
    }
    // An edit of the merged entry on A shows on B and survives a restart.
    a.patch(&rep, &ItemPatch { name: Some("merged".into()), star: Some(3), ..Default::default() }).unwrap();
    a.batch(&BatchRequest { ids: vec![rep.clone()], action: "remove_tags".into(), tags: vec!["b-tag".into()], ..Default::default() }).unwrap();
    sync2(&a, &b);
    let bdir = b.dir();
    drop(b);
    let b = reopen(&bdir, &t.app());
    let it = b.library().items[0].clone();
    assert_eq!((it.name.as_str(), it.star, it.tags.clone()), ("merged", 3, vec!["a-tag".to_string()]));
    // Every record carries the edit (a device holding only one shows it too).
    let v = b.view();
    for m in &it.members {
        assert_eq!(v.items[m].name, "merged");
    }
    // The original opens from whichever record is here.
    assert_eq!(a.read_file(&rep, "original").unwrap(), png(1));
    // Refreshing writes nothing (G8).
    let c = a.store().with(|r| r.counter());
    a.refresh_full();
    assert_eq!(a.store().with(|r| r.counter()), c);
}

#[test]
fn trash_of_one_old_duplicate_vs_of_the_merged_entry() {
    let t = Tmp::new("trash");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    // Two old duplicates without a hash; the user throws one away.
    let (x, y) = (old_item(&a, &png(2), "dup.png"), old_item(&a, &png(2), "dup.png"));
    assert_eq!(a.library().items.len(), 2);
    batch(&a, &x, "trash");
    // The back-fill finds they are equal: one entry, not in the trash (G5).
    assert_eq!(a.backfill_hashes(BACKFILL_BATCH), 2);
    let lib = a.library();
    assert_eq!(lib.items.len(), 1);
    assert!(!lib.items[0].deleted, "trashing one old duplicate does not trash the merged entry");
    let rep = lib.items[0].id.clone();
    assert_eq!(rep, x.clone().min(y.clone()));
    // Trashing the merged entry does; restoring brings it back.
    batch(&a, &rep, "trash");
    assert!(a.library().items[0].deleted);
    batch(&a, &rep, "restore");
    assert!(!a.library().items[0].deleted);
    // Permanent delete of the entry removes every record.
    batch(&a, &rep, "trash");
    a.empty_trash().unwrap();
    assert_eq!(records(&a), 0);
}

#[test]
fn locked_folder_copies_stay_apart() {
    let t = Tmp::new("locked");
    let (a, b) = pair(&t);
    let f = a.create_folder("Secret", None).unwrap();
    a.lock_folder(&f.id, "folderpw").unwrap();
    let out = a.add_file(&png(3), "p.png", None, "").unwrap();
    sync2(&a, &b);
    let before = b.library().item(&out.id).cloned().unwrap();
    // The same file into the locked folder: not merged with the one outside (G7).
    let (inside, merged) = a.add_file_ex(&png(3), "p.png", Some(&f.id), "").unwrap();
    assert!(!merged && inside.id != out.id);
    assert_eq!(a.library().items.len(), 2);
    assert!(a.library().item(&out.id).unwrap().members.is_empty());
    sync2(&a, &b);
    // B has not opened the folder: what it shows does not change at all.
    assert_eq!(b.library().items.len(), 1);
    assert_eq!(b.library().item(&out.id).cloned().unwrap(), before);
    // With the key, still two entries.
    b.unlock_folder(&f.id, "folderpw").unwrap();
    assert_eq!(b.library().items.len(), 2);
    // Moving the outside copy into the locked folder joins them; out again splits.
    a.batch(&BatchRequest { ids: vec![out.id.clone()], action: "add_folder".into(), folder: Some(f.id.clone()), ..Default::default() }).unwrap();
    assert_eq!(a.library().items.len(), 1);
    let rep = a.library().items[0].id.clone();
    a.batch(&BatchRequest { ids: vec![rep], action: "move_folder".into(), folder: None, ..Default::default() }).unwrap();
    assert_eq!(a.library().items.len(), 1, "the merged entry moved out whole");
    assert!(a.library().items[0].vault.is_none());
}

#[test]
fn adding_a_file_already_there_merges_and_restores() {
    let t = Tmp::new("prevent");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let f = a.create_folder("F", None).unwrap();
    let x = a.add_file(&png(4), "x.png", None, "").unwrap();
    batch(&a, &x.id, "trash");
    let (it, merged) = a.add_file_ex(&png(4), "again.png", Some(&f.id), "https://src.example/x.png").unwrap();
    assert!(merged, "no new record");
    assert_eq!(it.id, x.id);
    assert_eq!(records(&a), 1);
    let it = a.library().item(&x.id).cloned().unwrap();
    assert!(!it.deleted, "restored from the trash");
    assert_eq!(it.folders, [f.id.clone()], "the add's folder applied");
    assert_eq!(it.url, "https://src.example/x.png");
    assert_eq!(it.name, "x", "the name is kept");
}

#[test]
fn tidy_keeps_one_record_with_everything() {
    let t = Tmp::new("tidy");
    let (a, b) = pair(&t);
    let x = a.add_file(&png(5), "x.png", None, "").unwrap();
    a.patch(&x.id, &ItemPatch { tags: Some(vec!["one".into()]), ..Default::default() }).unwrap();
    let y = b.add_file(&png(5), "y.png", None, "").unwrap();
    b.patch(&y.id, &ItemPatch { tags: Some(vec!["two".into()]), annotation: Some("note".into()), ..Default::default() }).unwrap();
    sync2(&a, &b);
    let rep = a.library().items[0].id.clone();
    // A device holding no original of the entry refuses (the kept record must have its file somewhere).
    let c = { let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() }; Session::create_joined(&t.lib("c"), &t.app(), &offer, "password1").unwrap() };
    sync2(&a, &c);
    assert!(c.tidy(&rep).is_err(), "no original here: refused");
    // A holds x's original: x is the record kept (whichever id represents the entry).
    assert_eq!(a.tidy(&rep).unwrap(), 1);
    assert_eq!(records(&a), 1);
    sync2(&a, &b);
    for s in [&a, &b] {
        let it = s.library().items[0].clone();
        assert_eq!((it.id.as_str(), it.tags.clone(), it.annotation.as_str()), (x.id.as_str(), vec!["one".to_string(), "two".to_string()], "note"));
        assert!(it.members.is_empty());
    }
}

/// Two devices made the same clip while apart; "정리" keeps one record of it (a clip has no original to go by).
#[test]
fn tidy_merges_the_same_clip_made_on_two_devices() {
    let t = Tmp::new("tidyclip");
    let (a, b) = pair(&t);
    let v = a.add_file(b"   ftypmp42 not really a video", "dance_ref.mp4", None, "").unwrap();
    sync2(&a, &b);
    let (c1, _) = a.add_clip(&v.id, 1000, 4000, None).unwrap();
    let (c2, _) = b.add_clip(&v.id, 1000, 4000, None).unwrap();
    assert_ne!(c1.id, c2.id, "made apart: two records");
    a.patch(&c1.id, &ItemPatch { tags: Some(vec!["one".into()]), ..Default::default() }).unwrap();
    b.patch(&c2.id, &ItemPatch { tags: Some(vec!["two".into()]), ..Default::default() }).unwrap();
    sync2(&a, &b);
    let shown = a.library().items.iter().filter(|i| i.clip.is_some()).cloned().collect::<Vec<_>>();
    assert_eq!(shown.len(), 1, "shown as one entry: {shown:?}");
    assert_eq!(shown[0].members.len(), 2);
    // B holds no original of the video; the clip has none either: "정리" still works, on both.
    assert_eq!(a.tidy(&shown[0].id).unwrap(), 1);
    sync2(&a, &b);
    for s in [&a, &b] {
        let cl: Vec<_> = s.library().items.into_iter().filter(|i| i.clip.is_some()).collect();
        assert_eq!(cl.len(), 1);
        assert!(cl[0].members.is_empty(), "one record");
        assert_eq!(cl[0].tags, ["one", "two"], "everything in the one that stays");
    }
    assert_eq!(records(&a), 2, "the video and one clip");
    // A device that has no original anywhere can do it too (the entry is a clip).
    let (d1, _) = a.add_clip(&v.id, 6000, 9000, None).unwrap();
    let (d2, _) = b.add_clip(&v.id, 6000, 9000, None).unwrap();
    assert_ne!(d1.id, d2.id);
    sync2(&a, &b);
    let e = b.library().items.into_iter().find(|i| i.clip.as_ref().is_some_and(|c| c.a == 6000)).unwrap();
    assert_eq!(b.tidy(&e.id).unwrap(), 1, "a cache without the video tidies the clip");
}

#[test]
fn two_archives_back_fill_at_once_and_converge() {
    let t = Tmp::new("backfill");
    let (a, b) = pair(&t);
    let ids: Vec<String> = (0..3).map(|i| old_item(&a, &png(10 + i % 2), "old.png")).collect();
    sync2(&a, &b);
    for id in &ids {
        copy_original(&a, &b, id);
    }
    assert_eq!(b.library().items.len(), 3);
    // Both fill in the hashes before seeing each other's.
    assert_eq!(a.backfill_hashes(BACKFILL_BATCH), 3);
    assert_eq!(b.backfill_hashes(BACKFILL_BATCH), 3);
    sync2(&a, &b);
    assert_eq!(a.store().hello().digest, b.store().hello().digest);
    for s in [&a, &b] {
        assert_eq!(s.library().items.len(), 2, "png 10 twice and png 11 once");
        assert_eq!(s.backfill_hashes(BACKFILL_BATCH), 0, "nothing left: the job stops");
    }
    assert_eq!(a.library().items, b.library().items);
}

/// An item as an older app wrote it: colours, no shares.
fn unshared(s: &Session, bytes: &[u8], name: &str) -> String {
    let id = gleanash_store::new_id();
    let (n, mut f) = s.store_blobs(&id, bytes, name).unwrap();
    assert!(f.has_thumb && !f.palette.is_empty());
    f.palette_w.clear();
    s.commit_new_file(&id, n, f, None, "").unwrap();
    id
}
fn copy_preview(from: &Session, to: &Session, id: &str) {
    let len = from.store().blob_len(id, BlobKind::Thumb).unwrap();
    to.store().put_preview(id, &from.store().read_blob(id, BlobKind::Thumb, 0, len as usize).unwrap()).unwrap();
}
fn doc(s: &Session, id: &str) -> ItemDoc {
    let keys = s.keys();
    s.store().with(|r| s.item_doc(&keys, r, id)).unwrap()
}
fn versions(s: &Session, id: &str) -> usize {
    s.store().with(|r| r.record(id).unwrap().vers.len())
}
fn counter(s: &Session) -> u64 {
    s.store().with(|r| r.counter())
}
fn shared(s: &Session, id: &str) -> bool {
    let f = doc(s, id).file;
    f.palette_w.len() == f.palette.len() && f.palette_w.iter().map(|&w| w as u32).sum::<u32>() == 100
}

#[test]
fn shares_back_fill_in_batches_across_restarts() {
    let t = Tmp::new("shares");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let ids: Vec<String> = (0..5).map(|i| unshared(&a, &png(20 + i), "old.png")).collect();
    // Shares that do not fit the colours count as none.
    let keys = a.keys();
    a.commit_with(|rep| -> Res<Vec<Op>> {
        let mut d = a.item_doc(&keys, rep, &ids[0])?;
        d.file.palette_w = vec![0; d.file.palette.len()];
        d.set_file(d.file.clone(), &mut lock(&a.clock), now_ms());
        Ok(vec![item_op(&keys, &ids[0], &d, None)?])
    })
    .unwrap()
    .unwrap();
    a.refresh();
    let before: Vec<ItemDoc> = ids.iter().map(|id| doc(&a, id)).collect();
    let (rows, log) = (a.library().items, a.store().log().len());
    assert_eq!(a.backfill_shares(2), Some(2));
    // Stopped and opened again: the rest only.
    let dir = a.dir();
    drop(a);
    let a = reopen(&dir, &t.app());
    let c = counter(&a);
    assert_eq!(a.backfill_shares(2), Some(2));
    assert_eq!(a.backfill_shares(2), Some(1));
    assert_eq!(a.backfill_shares(2), None, "nothing left: the job stops");
    assert_eq!(counter(&a) - c, 3, "the records already filled are not written again");
    for (id, was) in ids.iter().zip(&before) {
        assert!(shared(&a, id));
        let d = doc(&a, id);
        let mut want = was.file.clone();
        want.palette_w = d.file.palette_w.clone();
        assert_eq!(d.file, want, "the shares and nothing else: the same colours and file key");
        assert!(d.h["file"] > was.h["file"]);
    }
    for (x, y) in a.library().items.iter().zip(&rows) {
        assert_eq!((x.id.as_str(), x.modified), (y.id.as_str(), y.modified), "not an edit: the modified time stays");
    }
    assert_eq!(a.store().log().len(), log, "nothing in the own-edit log");
}

#[test]
fn shares_back_fill_skips_a_missing_preview_and_keeps_a_covering_trash() {
    let t = Tmp::new("sharesskip");
    let (a, b) = pair(&t);
    let x = unshared(&a, &png(30), "x.png");
    batch(&a, &x, "trash");
    assert!(gleanash_core::dedupe::covers(&doc(&a, &x)));
    sync2(&a, &b);
    let c = counter(&b);
    assert_eq!(b.backfill_shares(SHARES_BATCH), None, "no preview here");
    assert_eq!(counter(&b), c);
    assert_eq!(a.backfill_shares(SHARES_BATCH), Some(1));
    assert!(shared(&a, &x));
    assert!(gleanash_core::dedupe::covers(&doc(&a, &x)), "the trash still covers every copy");
}

#[test]
fn two_archives_back_fill_shares_at_once_and_converge() {
    let t = Tmp::new("sharestwo");
    let (a, b) = pair(&t);
    let ids: Vec<String> = (0..3).map(|i| unshared(&a, &png(40 + i), "old.png")).collect();
    sync2(&a, &b);
    for id in &ids {
        copy_preview(&a, &b, id);
    }
    // Both fill them before seeing each other's.
    assert_eq!(a.backfill_shares(SHARES_BATCH), Some(3));
    assert_eq!(b.backfill_shares(SHARES_BATCH), Some(3));
    sync2(&a, &b);
    assert_eq!(a.store().hello().digest, b.store().hello().digest);
    let (ca, cb) = (counter(&a), counter(&b));
    for s in [&a, &b] {
        assert_eq!(s.backfill_shares(SHARES_BATCH), None, "neither writes again");
        assert!(ids.iter().all(|id| shared(s, id)));
    }
    sync2(&a, &b);
    assert_eq!((counter(&a), counter(&b)), (ca, cb));
    assert_eq!(a.library().items, b.library().items);
    // The two versions of one write join at the next edit.
    for id in &ids {
        assert_eq!(versions(&a, id), 2);
        a.patch(id, &ItemPatch { star: Some(1), ..Default::default() }).unwrap();
    }
    sync2(&a, &b);
    for s in [&a, &b] {
        assert!(ids.iter().all(|id| versions(s, id) == 1 && shared(s, id)));
        assert!(s.info().siblings.is_empty());
    }
}

/// A write of the file group that this device had not seen wins over the
/// back-fill (here the content hash's), and the shares are filled again on it.
#[test]
fn shares_back_fill_loses_to_a_concurrent_hash_back_fill_and_runs_again() {
    let t = Tmp::new("shareshash");
    let (a, b) = pair(&t);
    let x = gleanash_store::new_id();
    let (n, mut f) = a.store_blobs(&x, &png(50), "x.png").unwrap();
    f.ch.clear();
    f.palette_w.clear();
    a.commit_new_file(&x, n, f, None, "").unwrap();
    sync2(&a, &b);
    copy_original(&a, &b, &x);
    copy_preview(&a, &b, &x);
    // B hashes first; A, not having seen it, counts the shares later.
    assert_eq!(b.backfill_hashes(BACKFILL_BATCH), 1);
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert_eq!(a.backfill_shares(SHARES_BATCH), Some(1));
    sync2(&a, &b);
    let d = doc(&a, &x);
    assert!(!d.file.ch.is_empty() && d.file.palette_w.is_empty(), "the hash is kept");
    assert_eq!(a.backfill_shares(SHARES_BATCH), Some(1));
    sync2(&a, &b);
    for s in [&a, &b] {
        assert!(shared(s, &x) && !doc(s, &x).file.ch.is_empty());
        assert_eq!(versions(s, &x), 1);
    }
}

/// The app's wiring: opening the library fills them in the background.
#[test]
fn attaching_an_opened_library_fills_shares() {
    let t = Tmp::new("sharesbg");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let x = unshared(&a, &png(60), "x.png");
    let dir = a.dir();
    drop(a);
    let a = reopen(&dir, &t.app());
    crate::backend::attach_session(&a, Arc::new(|_| ()), None);
    let t0 = std::time::Instant::now();
    while !shared(&a, &x) {
        assert!(t0.elapsed().as_secs() < 30, "not filled");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    a.detach();
}

#[test]
fn representative_change_is_reported() {
    let t = Tmp::new("rep");
    let (a, b) = pair(&t);
    let (mut lo, mut hi) = (gleanash_store::new_id(), gleanash_store::new_id());
    if lo > hi {
        std::mem::swap(&mut lo, &mut hi);
    }
    a.add_file_as(&hi, &png(6), "p.png", "").unwrap();
    let got: Arc<Mutex<Vec<Reply>>> = Arc::default();
    let g = got.clone();
    a.attach(Box::new(move |r| g.lock().unwrap().push(r)));
    b.add_file_as(&lo, &png(6), "p.png", "").unwrap();
    sync(&b, &a);
    let replaced: Vec<(String, String)> = got.lock().unwrap().iter().filter_map(|r| if let Reply::Update(u) = r { Some(u.replaced.clone()) } else { None }).flatten().collect();
    assert!(replaced.contains(&(hi.clone(), lo.clone())), "{replaced:?}");
    assert!(a.library().item(&hi).is_none() && a.library().item(&lo).is_some());
    // Edits by the old id still reach the entry (a stale selection).
    a.patch(&hi, &ItemPatch { name: Some("by old id".into()), ..Default::default() }).unwrap();
    assert_eq!(a.library().item(&lo).unwrap().name, "by old id");
    a.detach();
}

/// Pairing with membership, without a relay.
fn offer_member(a: &Session) -> JoinOffer {
    let id = crate::member::Ident::generate();
    let mut hello = crate::member::hello_keys(&id);
    hello.insert("t".into(), "pair_hello".into());
    let hello = serde_json::Value::Object(hello);
    let extra = a.pair_member(&hello).unwrap();
    JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), extra, ident: Some(id.stored().to_vec()) }
}

/// Merged entries across 연결 끊기:
/// A and B add the same file offline and sync (one merged entry); A removes
/// C while B is offline. C, after the cut, writes one record of the entry
/// alone (a removed device may write anything) and reaches B, which has not
/// heard of the rekey yet. B then edits the merged entry (written to both
/// records) and follows A's rekey: the replayed own-edit log must bring
/// back B's edit on both records and nothing of C's post-cut write, and the
/// merged view must be the same on A and B.
#[test]
fn merged_entry_edit_is_replayed_by_a_follower() {
    use gleanash_core::member::decide;
    let t = Tmp::new("follow");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), "password1").unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), "password1").unwrap();
    let all = |a: &Session, b: &Session, c: &Session| {
        for _ in 0..2 {
            sync2(a, b);
            sync2(a, c);
            sync2(b, c);
        }
    };
    all(&a, &b, &c);
    assert_eq!(a.members().len(), 3);
    // Offline: A and B add the same file.
    let x = a.add_file(&png(9), "x.png", None, "").unwrap();
    let y = b.add_file(&png(9), "y.png", None, "").unwrap();
    assert_ne!(x.id, y.id);
    all(&a, &b, &c);
    let mut both = vec![x.id.clone(), y.id.clone()];
    both.sort();
    let rep = both[0].clone();
    for s in [&a, &b, &c] {
        let lib = s.library();
        assert_eq!(lib.items.len(), 1, "one merged entry");
        assert_eq!(lib.items[0].members, both);
    }
    // B goes offline. A removes C.
    let targets = a.removal_targets(&c.member_file().me(), true);
    a.disconnect(targets).unwrap();
    let e1 = a.epoch_id();
    assert_eq!(e1.n, 1);
    // C after the cut: a tag on record y only, reaching B (still in epoch 0).
    let keys = c.keys();
    c.commit_with(|rep| -> Res<Vec<Op>> {
        let mut d = c.item_doc(&keys, rep, &y.id)?;
        d.add_tag("C after the cut", &mut lock(&c.clock), now_ms());
        Ok(vec![item_op(&keys, &y.id, &d, None)?])
    })
    .unwrap()
    .unwrap();
    c.refresh();
    sync(&c, &b);
    assert!(b.library().items[0].tags.contains(&"C after the cut".to_string()), "B took C's write (it has not heard of the rekey)");
    // B edits the merged entry: name and a tag, written to both records.
    b.patch(&rep, &ItemPatch { name: Some("named on B".into()), ..Default::default() }).unwrap();
    b.batch(&BatchRequest { ids: vec![rep.clone()], action: "add_tags".into(), tags: vec!["from B".into()], ..Default::default() }).unwrap();
    {
        let v = b.view();
        for m in &both {
            assert_eq!(v.items[m].name, "named on B", "the edit went to every record");
        }
    }
    // B hears of the rekey and follows.
    let docs = a.member_file();
    b.docs_arrived(docs.rekeys.clone(), docs.admits.clone());
    let mf = b.member_file();
    b.decided(decide(&mf.tree(), &mf.me(), &mf.chain, &b.epoch_id(), &Default::default()));
    let t0 = std::time::Instant::now();
    while b.epoch_id() != e1 || !(b.member_file().follow.as_ref().is_none_or(|f| f.reset) && b.member_idle()) {
        assert!(t0.elapsed().as_secs() < 30, "B did not follow");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    sync(&a, &b);
    b.base_ready();
    sync2(&a, &b);
    sync2(&a, &b);
    assert!(b.member_file().follow.is_none(), "the follow is done");
    assert_eq!(a.store().with(|r| (r.vector().clone(), r.digest())), b.store().with(|r| (r.vector().clone(), r.digest())));
    for s in [&a, &b] {
        let lib = s.library();
        assert_eq!(lib.items.len(), 1, "still one merged entry");
        let it = &lib.items[0];
        assert_eq!(it.members, both);
        assert_eq!(it.name, "named on B", "B's edit on the merged entry was replayed");
        assert!(it.tags.contains(&"from B".to_string()), "B's tag was replayed");
        assert!(!it.tags.contains(&"C after the cut".to_string()), "C's post-cut write did not enter epoch 1: {:?}", it.tags);
        let v = s.view();
        for m in &both {
            assert_eq!(v.items[m].name, "named on B", "every record carries the edit");
        }
    }
    assert_eq!(a.library().items, b.library().items, "the merged view is the same on A and B");
    assert_eq!(a.view().groups, b.view().groups);
    // An edit of the merged entry in epoch 1: every record sealed in epoch 1, shown on B.
    a.patch(&rep, &ItemPatch { star: Some(2), ..Default::default() }).unwrap();
    sync2(&a, &b);
    assert_eq!(b.library().items[0].star, 2);
    for m in &both {
        assert!(b.store().with(|r| r.record(m).unwrap().vers.iter().all(|v| v.e == 1)), "{m} sealed in epoch 1");
    }
    assert_eq!(a.library().items, b.library().items);
    a.detach();
    b.detach();
    c.detach();
}

/// The tidy of a merged entry, logged as an intent and planned again by a
/// follower on the new epoch's base (VERIFY_FINDINGS, merge note in
/// verify/README.md §9). A and B add the same file; A tags record x before
/// the cut (an honest field the kept record must get); A removes C; C, after
/// the cut, tags record x and that reaches B, still in epoch 0; B tidies the
/// entry keeping its own record y (it holds only y's original). B follows:
/// the replay plans the tidy on the base, so y carries A's tag and not C's
/// post-cut one, x is deleted, and A and B end equal. (Logged as y's diff
/// against its own document, C's tag copied over from x entered epoch 1.)
#[test]
fn tidy_is_replayed_as_an_intent_by_a_follower() {
    use gleanash_core::member::{carry, decide};
    let t = Tmp::new("tidyfollow");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let b = Session::create_joined(&t.lib("b"), &t.lib("b-app"), &offer_member(&a), "password1").unwrap();
    let c = Session::create_joined(&t.lib("c"), &t.lib("c-app"), &offer_member(&a), "password1").unwrap();
    let all = |a: &Session, b: &Session, c: &Session| {
        for _ in 0..2 {
            sync2(a, b);
            sync2(a, c);
            sync2(b, c);
        }
    };
    all(&a, &b, &c);
    let x = a.add_file(&png(7), "x.png", None, "").unwrap();
    let y = b.add_file(&png(7), "y.png", None, "").unwrap();
    all(&a, &b, &c);
    // An honest field on x before the cut.
    let keys = a.keys();
    a.commit_with(|rep| -> Res<Vec<Op>> {
        let mut d = a.item_doc(&keys, rep, &x.id)?;
        d.add_tag("A before the cut", &mut lock(&a.clock), now_ms());
        Ok(vec![item_op(&keys, &x.id, &d, None)?])
    })
    .unwrap()
    .unwrap();
    a.refresh();
    all(&a, &b, &c);
    // A removes C; C, after the cut, tags record x; B gets it.
    let targets = a.removal_targets(&c.member_file().me(), true);
    a.disconnect(targets).unwrap();
    let e1 = a.epoch_id();
    let keys = c.keys();
    c.commit_with(|rep| -> Res<Vec<Op>> {
        let mut d = c.item_doc(&keys, rep, &x.id)?;
        d.add_tag("C after the cut", &mut lock(&c.clock), now_ms());
        Ok(vec![item_op(&keys, &x.id, &d, None)?])
    })
    .unwrap()
    .unwrap();
    c.refresh();
    sync(&c, &b);
    assert!(b.library().items[0].tags.contains(&"C after the cut".to_string()));
    // B tidies the entry: it keeps y (the original it holds).
    assert_eq!(b.tidy(&y.id).unwrap(), 1);
    let log = b.store().log();
    let tidy: Vec<_> = log.iter().filter(|e| matches!(e.op, carry::EditOp::Tidy { .. })).collect();
    assert_eq!(tidy.len(), 1, "the tidy is one intent entry");
    assert_eq!(tidy[0].id, y.id);
    assert!(!log.iter().any(|e| matches!(&e.op, carry::EditOp::Elem { elem, .. } if elem == "C after the cut")), "nobody else's field in my log: {log:?}");
    assert!(!log.iter().any(|e| e.id == x.id && matches!(e.op, carry::EditOp::Delete { .. })), "the delete is part of the intent");
    // B follows.
    let docs = a.member_file();
    b.docs_arrived(docs.rekeys.clone(), docs.admits.clone());
    let mf = b.member_file();
    b.decided(decide(&mf.tree(), &mf.me(), &mf.chain, &b.epoch_id(), &Default::default()));
    let t0 = std::time::Instant::now();
    while b.epoch_id() != e1 || !(b.member_file().follow.as_ref().is_none_or(|f| f.reset) && b.member_idle()) {
        assert!(t0.elapsed().as_secs() < 30, "B did not follow");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    sync(&a, &b);
    b.base_ready();
    sync2(&a, &b);
    sync2(&a, &b);
    assert!(b.member_file().follow.is_none(), "the follow is done");
    assert_eq!(a.store().with(|r| (r.vector().clone(), r.digest())), b.store().with(|r| (r.vector().clone(), r.digest())));
    for s in [&a, &b] {
        let lib = s.library();
        assert_eq!(lib.items.len(), 1);
        let it = &lib.items[0];
        assert!(it.members.is_empty(), "tidied: one record left");
        assert_eq!(it.id, y.id, "the record B kept");
        assert!(it.tags.contains(&"A before the cut".to_string()), "an honest field of the deleted record was kept: {:?}", it.tags);
        assert!(!it.tags.contains(&"C after the cut".to_string()), "C's post-cut write entered epoch 1: {:?}", it.tags);
        assert!(s.store().with(|r| r.record(&x.id).is_none_or(|r| !r.is_live())), "x deleted");
    }
    a.detach();
    b.detach();
    c.detach();
}


// ------------------------------------------------------------ date taken back-fill

const TAKEN_EXIF_MS: i64 = 1_714_606_200_000;

/// A little-endian TIFF/EXIF blob with Exif IFD `DateTimeOriginal` and optional `OffsetTimeOriginal`.
fn exif_tiff_le(date: &str, offset: Option<&str>) -> Vec<u8> {
    assert_eq!(date.len(), 19);
    let mut entries: Vec<(u16, Vec<u8>)> = vec![(0x9003, [date.as_bytes(), &[0]].concat())];
    if let Some(o) = offset {
        assert_eq!(o.len(), 6);
        entries.push((0x9011, [o.as_bytes(), &[0]].concat()));
    }
    let ifd0_off = 8u32;
    let exif_off = ifd0_off + 2 + 12 + 4;
    let exif_len = 2 + (entries.len() as u32) * 12 + 4;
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
    tiff.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut data = Vec::new();
    for (tag, bytes) in &entries {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&data_off.to_le_bytes());
        data.extend_from_slice(bytes);
        data_off += bytes.len() as u32;
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(&data);
    tiff
}

fn exif_jpeg(date: &str, offset: Option<&str>) -> Vec<u8> {
    let tiff = exif_tiff_le(date, offset);
    let mut app1 = Vec::new();
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    let mut out = vec![0xff, 0xd8, 0xff, 0xe1];
    out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&app1);
    out.extend_from_slice(&[0xff, 0xda, 0x00, 0x02, 0xff, 0xd9]);
    out
}

/// An item as an older app wrote it: the file fields are there, the date taken was not read.
fn untaken(s: &Session, bytes: &[u8], name: &str) -> String {
    let id = gleanash_store::new_id();
    let (n, mut f) = s.store_blobs(&id, bytes, name).unwrap();
    f.taken = 0;
    f.taken_off = None;
    s.commit_new_file(&id, n, f, None, "").unwrap();
    id
}

fn taken_date(sec: u32) -> Vec<u8> {
    exif_jpeg(&format!("2024:05:01 23:30:{sec:02}"), Some("+09:00"))
}

#[test]
fn taken_back_fill_in_batches_across_restarts() {
    let t = Tmp::new("taken");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let ids: Vec<String> = (0..4).map(|i| untaken(&a, &taken_date(i), "old.jpg")).collect();
    let before: Vec<ItemDoc> = ids.iter().map(|id| doc(&a, id)).collect();
    let rows = a.library().items;
    let log = a.store().log().len();
    assert_eq!(a.backfill_taken(2), Some(2));
    // Stopped and opened again: the rest only.
    let dir = a.dir();
    drop(a);
    let a = reopen(&dir, &t.app());
    let c = counter(&a);
    assert_eq!(a.backfill_taken(2), Some(2));
    assert_eq!(a.backfill_taken(2), None, "nothing left: the job stops");
    assert_eq!(counter(&a) - c, 2, "the records already filled are not written again");
    for (i, (id, was)) in ids.iter().zip(&before).enumerate() {
        let d = doc(&a, id);
        let mut want = was.file.clone();
        want.taken = TAKEN_EXIF_MS + i as i64 * 1000;
        want.taken_off = Some(540);
        assert_eq!(d.file, want, "the date and nothing else: the same file key, hash and palette");
        assert!(d.h["file"] > was.h["file"]);
    }
    for (x, y) in a.library().items.iter().zip(&rows) {
        assert_eq!((x.id.as_str(), x.modified), (y.id.as_str(), y.modified), "not an edit: the modified time stays");
    }
    assert_eq!(a.store().log().len(), log, "nothing in the own-edit log");
}

#[test]
fn taken_back_fill_lists_a_file_without_a_date_and_does_not_read_it_again() {
    let t = Tmp::new("takenplain");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let id = untaken(&a, &png(71), "plain.png");
    let plain = doc(&a, &id);
    let c = counter(&a);
    assert_eq!(a.backfill_taken(TAKEN_BATCH), Some(0), "looked at, nothing written");
    assert_eq!(counter(&a), c, "no record written for a file without a date");
    assert_eq!(doc(&a, &id).file, plain.file);
    // A second run does not read the original: even a file with a date
    // sealed under the same key is not looked at again.
    let fk = crypto::b64d(&plain.file.fk).and_then(|b| crypto::key_from(&b)).unwrap();
    let jpg = exif_jpeg("2024:05:01 23:30:00", Some("+09:00"));
    a.seal_original_from(&id, &fk, &mut &jpg[..]).unwrap();
    assert_eq!(a.backfill_taken(TAKEN_BATCH), None, "on the checked list: not read again");
    assert_eq!(doc(&a, &id).file.taken, 0);
    let checked_path = a.app.join("taken").join(format!("{}.json", crate::dpapi::path_hash(&a.dir())));
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&checked_path).unwrap()).unwrap();
    assert_eq!(v["version"].as_u64(), Some(gleanash_core::taken::RULES_VERSION as u64));
    assert!(v["ch"].as_array().unwrap().iter().any(|x| x == plain.file.ch.as_str()), "{v}");
    // A list written under older reading rules is cleared: every file is read again.
    std::fs::write(&checked_path, serde_json::to_vec(&serde_json::json!({"version": 0, "ch": [plain.file.ch]})).unwrap()).unwrap();
    let dir = a.dir();
    drop(a);
    let a = reopen(&dir, &t.app());
    assert_eq!(a.backfill_taken(TAKEN_BATCH), Some(1));
    assert_eq!((doc(&a, &id).file.taken, doc(&a, &id).file.taken_off), (TAKEN_EXIF_MS, Some(540)));
}

#[test]
fn two_archives_back_fill_taken_at_once_and_converge() {
    let t = Tmp::new("takentwo");
    let (a, b) = pair(&t);
    let ids: Vec<String> = (0..3).map(|i| untaken(&a, &taken_date(i), "old.jpg")).collect();
    sync2(&a, &b);
    for id in &ids {
        copy_original(&a, &b, id);
    }
    // Both fill the dates before seeing each other's.
    assert_eq!(a.backfill_taken(TAKEN_BATCH), Some(3));
    assert_eq!(b.backfill_taken(TAKEN_BATCH), Some(3));
    sync2(&a, &b);
    assert_eq!(a.store().hello().digest, b.store().hello().digest);
    let (ca, cb) = (counter(&a), counter(&b));
    for s in [&a, &b] {
        assert_eq!(s.backfill_taken(TAKEN_BATCH), None, "neither writes again");
        for (i, id) in ids.iter().enumerate() {
            let f = doc(s, id).file;
            assert_eq!((f.taken, f.taken_off), (TAKEN_EXIF_MS + i as i64 * 1000, Some(540)));
        }
    }
    sync2(&a, &b);
    assert_eq!((counter(&a), counter(&b)), (ca, cb));
    assert_eq!(a.library().items, b.library().items);
    // Both wrote the same value; the two versions of one write join at the next edit.
    for id in &ids {
        assert_eq!(versions(&a, id), 2);
        a.patch(id, &ItemPatch { star: Some(1), ..Default::default() }).unwrap();
    }
    sync2(&a, &b);
    for s in [&a, &b] {
        assert!(ids.iter().all(|id| versions(s, id) == 1 && doc(s, id).file.taken > 0));
        assert!(s.info().siblings.is_empty());
    }
}

/// A write of the file group by another device wins over the back-fill, and
/// the date is filled again on top of it.
#[test]
fn taken_back_fill_loses_to_a_concurrent_file_group_write_and_runs_again() {
    let t = Tmp::new("takenhash");
    let (a, b) = pair(&t);
    let x = gleanash_store::new_id();
    let (n, mut f) = a.store_blobs(&x, &exif_jpeg("2024:05:01 23:30:00", Some("+09:00")), "x.jpg").unwrap();
    f.taken = 0;
    f.taken_off = None;
    f.ch.clear();
    a.commit_new_file(&x, n, f, None, "").unwrap();
    sync2(&a, &b);
    copy_original(&a, &b, &x);
    // B writes the file group (the content hash) later; A, not having seen
    // it, fills the date on the file stamp it read.
    std::thread::sleep(std::time::Duration::from_millis(10));
    assert_eq!(b.backfill_hashes(BACKFILL_BATCH), 1);
    assert_eq!(a.backfill_taken(TAKEN_BATCH), Some(1));
    sync2(&a, &b);
    let d = doc(&a, &x);
    assert!(!d.file.ch.is_empty() && d.file.taken == 0, "the other device's write wins");
    // The date is filled again on top of the winning file group.
    assert_eq!(a.backfill_taken(TAKEN_BATCH), Some(1));
    sync2(&a, &b);
    for s in [&a, &b] {
        let d = doc(s, &x);
        assert!(!d.file.ch.is_empty() && d.file.taken == TAKEN_EXIF_MS && d.file.taken_off == Some(540));
        assert_eq!(versions(s, &x), 1);
    }
}

/// The app's wiring: opening the library fills dates in the background.
#[test]
fn attaching_an_opened_library_fills_taken() {
    let t = Tmp::new("takenbg");
    let a = Session::create(&t.lib("a"), &t.app(), "L", "password1").unwrap();
    let x = untaken(&a, &exif_jpeg("2024:05:01 23:30:00", Some("+09:00")), "x.jpg");
    let dir = a.dir();
    drop(a);
    let a = reopen(&dir, &t.app());
    crate::backend::attach_session(&a, Arc::new(|_| ()), None);
    let t0 = std::time::Instant::now();
    while doc(&a, &x).file.taken == 0 {
        assert!(t0.elapsed().as_secs() < 30, "not filled");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(doc(&a, &x).file.taken_off, Some(540));
    a.detach();
}
