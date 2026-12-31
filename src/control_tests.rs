//! The command surface against a temporary library (owned mode, no sync, no
//! DPAPI): lifecycle, adding, element edits, a locked folder, paging through
//! 5,000 items, change events for a local edit and a remote delta, streams.

use super::*;
use crate::pairing::JoinOffer;
use std::time::{Duration, Instant};

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join("gleanash-control-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(d.join("app")).unwrap();
        Tmp(d)
    }
}
impl Drop for Tmp {
    /// Background work of a closed session (hash back-fill, the store's
    /// last write when its final owner lets go) may still hold or write its
    /// files for a moment: remove until it stays removed.
    fn drop(&mut self) {
        for _ in 0..30 {
            let _ = std::fs::remove_dir_all(&self.0);
            std::thread::sleep(Duration::from_millis(200));
            if !self.0.exists() {
                return;
            }
        }
    }
}

fn png(r: u8, w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([r, (x * 3) as u8, (y * 5) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn ctl(t: &Tmp) -> Arc<Control> {
    Control::owned(Options { app: t.0.join("app"), sync: false, dpapi: false, relay: None, roles: false })
}

/// A request as a client sends it (through JSON, as every transport does).
fn call(c: &Control, v: Value) -> Answer {
    c.handle_value(v)
}

fn ok(c: &Control, v: Value) -> Value {
    let what = v.to_string();
    call(c, v).unwrap_or_else(|e| panic!("{what}: {e:?}"))
}

/// Wait for an event matching `f` (others are skipped).
fn wait_event(rx: &Receiver<Event>, secs: u64, mut f: impl FnMut(&Event) -> bool) -> Event {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(e) if f(&e) => return e,
            Ok(_) => {}
            Err(_) => panic!("no such event within {secs} s"),
        }
    }
}

fn library_items(e: &Event) -> Vec<Value> {
    match e {
        Event::Library { items, .. } => items.clone(),
        _ => vec![],
    }
}

#[test]
fn lifecycle_add_edit_lock_and_streams() {
    let t = Tmp::new("main");
    let c = ctl(&t);
    let ev = c.subscribe();
    let dir = t.0.join("lib");
    // Not open yet; a short password is refused before any key derivation.
    assert_eq!(call(&c, json!({"cmd": "list"})).unwrap_err().code, "no_library");
    assert_eq!(call(&c, json!({"v": 1, "cmd": "create", "dir": dir, "name": "T", "password": "short"})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"v": 2, "cmd": "hello"})).unwrap_err().code, "version");
    assert_eq!(call(&c, json!({"cmd": "no_such_thing"})).unwrap_err().code, "unknown_command");
    assert_eq!(call(&c, json!({"cmd": "patch", "item": 3})).unwrap_err().code, "bad_request");
    ok(&c, json!({"v": 1, "cmd": "create", "dir": dir, "name": "Test library", "password": "password1"}));
    wait_event(&ev, 5, |e| matches!(e, Event::Opened { name } if name == "Test library"));

    // Add two pictures from files.
    let (pa, pb) = (t.0.join("a.png"), t.0.join("b.png"));
    let (ba, bb) = (png(10, 400, 300), png(200, 64, 64));
    std::fs::write(&pa, &ba).unwrap();
    std::fs::write(&pb, &bb).unwrap();
    let a = ok(&c, json!({"cmd": "add", "path": pa})).as_str().unwrap().to_string();
    let b = ok(&c, json!({"cmd": "add", "path": pb})).as_str().unwrap().to_string();
    let st = ok(&c, json!({"cmd": "state"}));
    assert_eq!(st["items"].as_array().unwrap().len(), 2);
    assert_eq!(st["name"], "Test library");

    // A local edit by element operations, seen as a change event.
    ok(&c, json!({"cmd": "edit", "ids": [a], "edit": {"name": "Sunset", "star": 4, "add_tags": ["sky", "#red"]}}));
    let e = wait_event(&ev, 5, |e| library_items(e).iter().any(|i| i["id"] == a.as_str() && i["name"] == "Sunset"));
    let it = library_items(&e).into_iter().find(|i| i["id"] == a.as_str()).unwrap();
    assert_eq!(it["star"], 4);
    let mut tags: Vec<String> = serde_json::from_value(it["tags"].clone()).unwrap();
    tags.sort();
    assert_eq!(tags, ["red", "sky"]);
    ok(&c, json!({"cmd": "edit", "ids": [a, b], "edit": {"add_tags": ["both"], "remove_tags": ["red"]}}));
    let item = ok(&c, json!({"cmd": "item", "id": a}));
    let mut tags: Vec<String> = serde_json::from_value(item["tags"].clone()).unwrap();
    tags.sort();
    assert_eq!(tags, ["both", "sky"]);
    assert_eq!(item["preview_here"], true);
    assert_eq!(item["original_here"], true);
    assert_eq!(item["file"], true);

    // A folder with a password; closing it hides the item, the right password opens it.
    let f = ok(&c, json!({"cmd": "folder", "name": "Secret"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [a], "edit": {"add_folders": [f]}}));
    ok(&c, json!({"cmd": "lock", "folder": f, "pw": "folderpw1"}));
    let folders = ok(&c, json!({"cmd": "folders"}));
    assert!(folders.as_array().unwrap().iter().any(|x| x["id"] == f.as_str() && x["locked"] == true && x["open"] == true));
    ok(&c, json!({"cmd": "relock", "folder": f}));
    let page = ok(&c, json!({"cmd": "list", "query": {"view": "all"}}));
    assert_eq!(page["total"], 1, "the locked folder's item is hidden: {page}");
    assert_eq!(ok(&c, json!({"cmd": "info"}))["hidden"], 1);
    assert_eq!(call(&c, json!({"cmd": "unlock", "folder": f, "pw": "wrong"})).unwrap_err().code, "wrong_password");
    ok(&c, json!({"cmd": "unlock", "folder": f, "pw": "folderpw1"}));
    let page = ok(&c, json!({"cmd": "list", "query": {"view": "folder", "arg": f}}));
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["vault"], f.as_str());

    // Who a disconnect would remove (added for the web UI's confirmation): never this device.
    let members = ok(&c, json!({"cmd": "members"}));
    let me = members.as_array().unwrap().iter().find(|m| m["this"] == true).map(|m| m["id"].as_str().unwrap().to_string()).unwrap();
    assert_eq!(ok(&c, json!({"cmd": "removal_targets", "member": me})), json!([]));
    assert_eq!(ok(&c, json!({"cmd": "removal_targets", "member": "someone", "cascade": false})), json!(["someone"]));
    assert_eq!(call(&c, json!({"cmd": "removal_targets"})).unwrap_err().code, "bad_request");
    // Several members at once: this device is dropped from the list, so nothing is left here.
    assert_eq!(call(&c, json!({"cmd": "disconnect_members", "members": [me]})).unwrap_err().code, "failed");
    assert_eq!(call(&c, json!({"cmd": "disconnect_members"})).unwrap_err().code, "bad_request");

    // Counts and a view by tag.
    let counts = ok(&c, json!({"cmd": "counts"}));
    assert_eq!(counts["all"], 2);
    assert_eq!(counts["folders"][&f], 1);
    assert_eq!(ok(&c, json!({"cmd": "list", "query": {"view": "tag", "arg": "sky"}}))["total"], 1);
    // The kind filter (added for the web UI's segmented filter; v1, additive).
    assert_eq!(ok(&c, json!({"cmd": "list", "query": {"filters": {"kind": "image"}}}))["total"], 2);
    assert_eq!(ok(&c, json!({"cmd": "list", "query": {"filters": {"kind": "video"}}}))["total"], 0);
    assert_eq!(ok(&c, json!({"cmd": "list", "query": {"filters": {"kind": "link"}}}))["total"], 0);
    assert!(call(&c, json!({"cmd": "list", "query": {"filters": {"kind": "sound"}}})).is_err(), "an unknown kind is refused");

    // Streams: a whole preview, a range of an original, out of range.
    let p = c.stream(&b, Which::Preview, None).unwrap();
    assert!(!p.partial() && p.mime.starts_with("image/") && p.total > 100);
    let whole = c.stream(&a, Which::Original, None).unwrap();
    assert_eq!(whole.bytes(), &ba[..], "the original decrypts to the bytes added");
    let r = c.stream(&a, Which::Original, Some((10, Some(99)))).unwrap();
    assert!(r.partial() && r.start == 10 && r.end == 100 && r.total == ba.len() as u64);
    assert_eq!(r.bytes(), &ba[10..100]);
    let tail = c.stream(&a, Which::Original, Some((ba.len() as u64 - 5, None))).unwrap();
    assert_eq!(tail.bytes(), &ba[ba.len() - 5..]);
    assert_eq!(c.stream(&a, Which::Original, Some((ba.len() as u64, None))).err().unwrap().code, "range");
    assert!(c.cached_bytes() >= ba.len() && c.cached_bytes() <= ORIGINAL_CACHE);
    let rd = ok(&c, json!({"cmd": "read", "item": a, "which": "original"}));
    assert_eq!(rd["len"], ba.len());

    // No file key leaves the surface.
    let fk = c.session().unwrap().item_of(&a).unwrap().fk;
    assert!(!fk.is_empty());
    for v in [ok(&c, json!({"cmd": "state"})), ok(&c, json!({"cmd": "list"})), ok(&c, json!({"cmd": "item", "id": a}))] {
        let s = v.to_string();
        assert!(!s.contains(&fk) && !s.contains("\"fk\""), "key material in {s}");
    }

    // Trash and restore by element operation; close and open again.
    ok(&c, json!({"cmd": "edit", "ids": [b], "edit": {"trash": true}}));
    assert_eq!(ok(&c, json!({"cmd": "list", "query": {"view": "trash"}}))["total"], 1);
    ok(&c, json!({"cmd": "close"}));
    wait_event(&ev, 5, |e| matches!(e, Event::Closed));
    assert_eq!(call(&c, json!({"cmd": "open", "dir": dir, "password": "nope"})).unwrap_err().code, "wrong_password");
    ok(&c, json!({"cmd": "open", "dir": dir, "password": "password1"}));
    assert_eq!(ok(&c, json!({"cmd": "status"}))["state"], "open");
    assert_eq!(ok(&c, json!({"cmd": "list", "query": {"view": "trash"}}))["total"], 1);
    ok(&c, json!({"cmd": "close"}));
}

#[test]
fn pages_through_5000_items() {
    let t = Tmp::new("pages");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "create", "dir": t.0.join("lib"), "name": "Big", "password": "password1"}));
    let s = c.session().unwrap();
    crate::session_bench::fill(&s, 5000, 40);
    s.refresh();
    wait_event(&ev, 30, |_| ok(&c, json!({"cmd": "counts"}))["all"] == 5000);
    // By name, ascending, 1,000 at a time: every item once, in order.
    let (mut seen, mut names, mut off) = (std::collections::HashSet::new(), vec![], 0);
    let t0 = Instant::now();
    loop {
        let p = ok(&c, json!({"cmd": "list", "query": {"sort": "Name", "desc": false}, "offset": off, "limit": 5000}));
        assert_eq!(p["total"], 5000);
        let items = p["items"].as_array().unwrap();
        assert!(items.len() <= MAX_PAGE);
        if items.is_empty() {
            break;
        }
        for i in items {
            assert!(seen.insert(i["id"].as_str().unwrap().to_string()));
            names.push(i["name"].as_str().unwrap().to_lowercase());
        }
        off += items.len();
    }
    eprintln!("5,000 items in pages of {MAX_PAGE}: {:?}", t0.elapsed());
    assert_eq!(seen.len(), 5000);
    assert!(names.windows(2).all(|w| w[0] <= w[1]), "sorted by name");
    // A folder view and the counts agree.
    let counts = ok(&c, json!({"cmd": "counts"}));
    let fo = ok(&c, json!({"cmd": "list", "query": {"view": "folder", "arg": "fo000003"}, "limit": 10}));
    assert_eq!(fo["total"], counts["folders"]["fo000003"]);
    // A change moves the rev; the page answers carry it.
    let rev = fo["rev"].as_u64().unwrap();
    ok(&c, json!({"cmd": "edit", "ids": ["it00000007"], "edit": {"star": 5}}));
    let p = ok(&c, json!({"cmd": "list", "query": {"view": "all", "filters": {"min_star": 5}}}));
    assert_eq!(p["total"], 1);
    assert!(p["rev"].as_u64().unwrap() > rev);
    ok(&c, json!({"cmd": "close"}));
}

/// The demo library (`demo`): a real library in a temporary folder with its
/// own app data, filtered server-side like any other, never remembered as
/// the last library, gone after `close`.
#[test]
fn demo_library_and_filters() {
    let t = Tmp::new("demo");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "demo"}));
    let st = ok(&c, json!({"cmd": "status"}));
    assert_eq!(st["state"], "open");
    assert_eq!(st["demo"], true);
    let dir = PathBuf::from(st["dir"].as_str().unwrap());
    assert!(dir.starts_with(std::env::temp_dir().join("gleanash-demo")), "{dir:?}");
    wait_event(&ev, 30, |_| ok(&c, json!({"cmd": "counts"}))["all"] == 23);
    let counts = ok(&c, json!({"cmd": "counts"}));
    assert_eq!(counts["trash"], 1);
    assert_eq!(ok(&c, json!({"cmd": "folders"})).as_array().unwrap().len(), 8, "the locked folder is left out");
    // Every filter on the dispatcher's side, alone and combined.
    let total = |f: Value| ok(&c, json!({"cmd": "list", "query": {"filters": f}}))["total"].as_u64().unwrap();
    let (tag, n) = (counts["tags"][0][0].clone(), counts["tags"][0][1].as_u64().unwrap());
    assert_eq!(total(json!({"tags": [tag]})), n);
    assert_eq!(total(json!({"exts": ["jpg"]})) + total(json!({"exts": ["png"]})), 23);
    let wide = total(json!({"shapes": ["landscape", "panorama"]}));
    let tall = total(json!({"shapes": ["portrait"]}));
    let sq = total(json!({"shapes": ["square"]}));
    assert!(wide > 0 && tall > 0, "{wide} {tall} {sq}");
    assert_eq!(total(json!({"shapes": ["landscape", "portrait", "square"]})), 23);
    let starred = total(json!({"min_star": 3}));
    assert!(starred > 0 && starred < 23);
    assert!(total(json!({"min_star": 3, "shapes": ["landscape"], "exts": ["jpg"]})) <= starred);
    let fid = ok(&c, json!({"cmd": "folders"}))[0]["id"].clone();
    assert_eq!(total(json!({"folders": [fid.clone()]})), counts["folders"][fid.as_str().unwrap()].as_u64().unwrap_or(0));
    // The demo never syncs, so "add a device" is refused before it offers anything.
    for cmd in [json!({"cmd": "pair_needs"}), json!({"cmd": "pair_offer"})] {
        let e = call(&c, cmd).unwrap_err();
        assert_eq!(e.code, "demo");
        assert!(!e.message.is_empty());
    }
    // Not the last library: the profile's settings never name it.
    let cfg = std::fs::read_to_string(t.0.join("app").join("config.json")).unwrap_or_default();
    assert!(!cfg.contains("gleanash-demo"), "{cfg}");
    let base = dir.parent().unwrap().to_path_buf();
    ok(&c, json!({"cmd": "close"}));
    let end = Instant::now() + Duration::from_secs(10);
    while base.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!base.exists(), "the demo's folder is removed after close");
}

#[test]
fn date_filter_and_date_hist() {
    let t = Tmp::new("datehist");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "demo"}));
    wait_event(&ev, 30, |_| ok(&c, json!({"cmd": "counts"}))["all"] == 23);
    let total = ok(&c, json!({"cmd": "list", "query": {"view": "all"}, "limit": 100}))["total"].as_u64().unwrap();
    assert_eq!(total, 23);
    // First call without bounds: min/max only, counts null.
    let head = ok(&c, json!({"cmd": "date_hist", "query": {"view": "all"}, "by": "added"}));
    assert!(head["rev"].is_u64(), "{head}");
    assert_eq!(head["none"], 0);
    let (min, max) = (head["min"].as_i64().unwrap(), head["max"].as_i64().unwrap());
    assert!(min > 0 && max >= min && head["counts"].is_null(), "{head}");
    let bounds = json!([min, max + 1]);
    let h = ok(&c, json!({"cmd": "date_hist", "query": {"view": "all"}, "by": "added", "bounds": bounds}));
    assert_eq!(h["min"], head["min"]);
    assert_eq!(h["max"], head["max"]);
    assert_eq!(h["counts"], json!([total]));
    // The date filter in `list`: [min, max+1) is every live item; an open end past max is none.
    let listed = |f: Value| ok(&c, json!({"cmd": "list", "query": {"filters": f}, "limit": 100}))["total"].as_u64().unwrap();
    assert_eq!(listed(json!({"date": {"by": "added", "from": min, "to": max + 1}})), total);
    assert_eq!(listed(json!({"date": {"by": "added", "from": max + 1}})), 0);
    assert!(listed(json!({"date": {"by": "added", "from": min, "to": min + 1}})) >= 1);
    // date_hist leaves a date filter in its query out (the calendar counts without its own filter).
    let ignored = ok(&c, json!({"cmd": "date_hist", "query": {"filters": {"date": {"by": "added", "from": max + 1}}}, "by": "added", "bounds": bounds}));
    assert_eq!(ignored["counts"], json!([total]));
    // modified carries its own min/max (the demo updates an item's modified time).
    let mhead = ok(&c, json!({"cmd": "date_hist", "query": {"view": "all"}, "by": "modified"}));
    let (mm, mx) = (mhead["min"].as_i64().unwrap(), mhead["max"].as_i64().unwrap());
    let mh = ok(&c, json!({"cmd": "date_hist", "query": {"view": "all"}, "by": "modified", "bounds": [mm, mx + 1]}));
    assert_eq!(mh["counts"], json!([total]));
    // Taken: the demo has no dates taken yet, so all live items are in `none`.
    let th = ok(&c, json!({"cmd": "date_hist", "query": {"view": "all"}, "by": "taken"}));
    assert_eq!((th["min"].clone(), th["max"].clone(), th["none"].clone()), (Value::Null, Value::Null, json!(total)));
    // Sorting by taken is accepted; every item has no date taken, so newest added first.
    let sorted = ok(&c, json!({"cmd": "list", "query": {"view": "all", "sort": "Taken", "desc": true}, "limit": 100}));
    assert_eq!(sorted["total"], total);
    // An unknown timestamp is refused.
    assert!(call(&c, json!({"cmd": "date_hist", "query": {}, "by": "created"})).is_err());
    ok(&c, json!({"cmd": "close"}));
}

#[test]
fn a_remote_delta_arrives_as_an_event() {
    let t = Tmp::new("remote");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Shared", "password": "password1"}));
    let a = c.session().unwrap();
    // A second device of the same library, outside the dispatcher.
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined(&t.0.join("b"), &t.0.join("app-b"), &offer, "password1").unwrap();
    let x = b.add_file(&png(5, 32, 32), "remote.png", None, "").unwrap();
    b.edit(&[x.id.clone()], &ItemEdit { add_tags: vec!["from-b".into()], ..Default::default() }).unwrap();
    // B's delta applied to A's store (what the sync engine does); A's
    // watcher merges it and the dispatcher tells its subscribers.
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    let e = wait_event(&ev, 10, |e| library_items(e).iter().any(|i| i["id"] == x.id.as_str()));
    let it = library_items(&e).into_iter().find(|i| i["id"] == x.id.as_str()).unwrap();
    assert_eq!(it["tags"], json!(["from-b"]));
    assert_eq!(it["file"], true);
    assert!(it.get("fk").is_none());
    // The record is here, the files are not (no sync engine): not_here.
    assert_eq!(c.stream(&x.id, Which::Original, None).err().unwrap().code, "not_here");
    // A remote edit of the same item, then a removal.
    b.edit(&[x.id.clone()], &ItemEdit { name: Some("renamed on b".into()), ..Default::default() }).unwrap();
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    wait_event(&ev, 10, |e| library_items(e).iter().any(|i| i["id"] == x.id.as_str() && i["name"] == "renamed on b"));
    b.batch(&BatchRequest { ids: vec![x.id.clone()], action: "delete".into(), ..Default::default() }).unwrap();
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    wait_event(&ev, 10, |e| matches!(e, Event::Library { removed, .. } if removed.contains(&x.id)));
    drop(b);
    ok(&c, json!({"cmd": "close"}));
}

/// D1: `sync_status.originals_missing` counts the
/// originals this device does not hold and sums the sizes the records carry.
#[test]
fn originals_missing_counts_what_is_not_here() {
    let t = Tmp::new("missing");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Shared", "password": "password1"}));
    let a = c.session().unwrap();
    let missing = |a: &Session| peers_json(&a.compute_status())["originals_missing"].clone();
    // Own pictures: their files are here.
    let own = png(1, 40, 40);
    let p = t.0.join("own.png");
    std::fs::write(&p, &own).unwrap();
    ok(&c, json!({"cmd": "add", "path": p}));
    assert_eq!(missing(&a), counted(0, 0));
    // Two records of another device arrive without their files.
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined(&t.0.join("b"), &t.0.join("app-b"), &offer, "password1").unwrap();
    let (f1, f2) = (png(2, 64, 48), png(3, 128, 96));
    let x1 = b.add_file(&f1, "one.png", None, "").unwrap();
    let x2 = b.add_file(&f2, "two.png", None, "").unwrap();
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    wait_event(&ev, 10, |e| library_items(e).iter().any(|i| i["id"] == x2.id.as_str()));
    assert_eq!(missing(&a), counted(2, f1.len() + f2.len()));
    // The same number as the `missing_originals` list, and it is in the sync status without an engine.
    assert_eq!(ok(&c, json!({"cmd": "missing_originals"})).as_array().unwrap().len(), 2);
    // A file that arrives is no longer missing.
    let bytes = b.store().read_blob(&x1.id, gleanash_store::BlobKind::Original, 0, usize::MAX).unwrap();
    a.store().put_original(&x1.id, &mut &bytes[..]).unwrap();
    assert_eq!(missing(&a), counted(1, f2.len()));
    // A trashed-and-deleted record is not wanted any more.
    b.batch(&BatchRequest { ids: vec![x2.id.clone()], action: "delete".into(), ..Default::default() }).unwrap();
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    wait_event(&ev, 10, |e| matches!(e, Event::Library { removed, .. } if removed.contains(&x2.id)));
    assert_eq!(missing(&a), counted(0, 0));
    drop(b);
    ok(&c, json!({"cmd": "close"}));
}

/// `originals_missing` as it reads with nothing locked and nothing on its way.
fn counted(count: usize, bytes: usize) -> Value {
    json!({"count": count, "bytes": bytes, "partial": 0, "locked": 0, "locked_receiving": false})
}

/// Originals of a closed locked folder are only counted (their sizes are
/// inside the sealed records), and what arrived of a download under way is
/// reported besides the missing bytes.
#[test]
fn originals_missing_counts_locked_ones_and_what_is_arriving() {
    let t = Tmp::new("missing-locked");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Shared", "password": "password1"}));
    let a = c.session().unwrap();
    let missing = |a: &Session| peers_json(&a.compute_status())["originals_missing"].clone();
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined(&t.0.join("b"), &t.0.join("app-b"), &offer, "password1").unwrap();
    let (f1, f2) = (noise_png(1, 360, 360), noise_png(2, 360, 360));
    let x1 = b.add_file(&f1, "open.png", None, "").unwrap();
    let x2 = b.add_file(&f2, "secret.png", None, "").unwrap();
    let sealed = |id: &str| b.store().read_blob(id, BlobKind::Original, 0, usize::MAX).unwrap();
    let (s1, s2) = (sealed(&x1.id), sealed(&x2.id));
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    wait_event(&ev, 10, |e| library_items(e).iter().any(|i| i["id"] == x2.id.as_str()));
    let f = ok(&c, json!({"cmd": "folder", "name": "Secret"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [x2.id], "edit": {"add_folders": [f]}}));
    ok(&c, json!({"cmd": "lock", "folder": f, "pw": "folderpw1"}));
    assert_eq!(missing(&a), counted(2, f1.len() + f2.len()), "open: counted like any other");
    ok(&c, json!({"cmd": "relock", "folder": f}));
    let closed = |partial: u64, receiving: bool| json!({"count": 1, "bytes": f1.len(), "partial": partial, "locked": 1, "locked_receiving": receiving});
    assert_eq!(missing(&a), closed(0, false));

    // Downloads under way: the checked front of the readable one counts as arrived.
    let mut h = downloader(&a);
    let seg = (1usize << gleanash_fileseal::SEG_LOG) + gleanash_fileseal::TAG_LEN;
    let front = gleanash_fileseal::HEADER_LEN + 2 * seg;
    assert!(s1.len() > front + 100 && s2.len() > front, "several segments");
    h.write(&x1.id, BlobKind::Original, 0, s1.len() as u64, &s1[..front + 100]).unwrap();
    assert_eq!(missing(&a), closed(front as u64, false));
    h.write(&x2.id, BlobKind::Original, 0, s2.len() as u64, &s2[..front]).unwrap();
    assert_eq!(missing(&a), closed(front as u64, true), "nothing of the locked one but that it arrives");
    // The bytes in: all whole segments (the last, short one is checked as the file is put in place).
    h.write(&x1.id, BlobKind::Original, (front + 100) as u64, s1.len() as u64, &s1[front + 100..]).unwrap();
    let whole = gleanash_fileseal::HEADER_LEN + (f1.len() - 1) / (1 << gleanash_fileseal::SEG_LOG) * seg;
    assert_eq!(missing(&a), closed(whole as u64, true));
    // Put down (the engine stops): not arriving any more.
    h.release();
    assert_eq!(missing(&a), closed(0, false));
    drop(b);
    ok(&c, json!({"cmd": "close"}));
}

/// What a cache says is only on it: in the sync status, and as a view of the list (by record: a merged entry shows when one
/// of its records is among them). An archive has none.
#[test]
fn only_here_is_a_view_on_a_cache() {
    let t = Tmp::new("onlyhere");
    let c = ctl(&t);
    ok(&c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Shared", "password": "password1"}));
    let s = c.session().unwrap();
    let ids: Vec<String> = (0..3u8).map(|i| s.add_file(&png(i, 30 + i as u32, 30), &format!("{i}.png"), None, "").unwrap().id).collect();
    let list = |view: &str| -> Vec<String> { ok(&c, json!({"cmd": "list", "query": {"view": view, "sort": "Name"}, "offset": 0, "limit": 10}))["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect() };
    assert_eq!((list("all").len(), list("onlyhere")), (3, vec![]));
    assert_eq!(ok(&c, json!({"cmd": "sync_status"}))["only_here"], Value::Null, "an archive");
    let mut st = s.sync_status();
    st.only_here = Some(crate::sync::OnlyHere { ids: [ids[2].clone(), ids[0].clone()].into(), bytes: 7, oldest: 5, edits: 1, addresses: 2, writes: 3, blocked: (1, 6), recheck: true });
    let v = peers_json(&st)["only_here"].clone();
    assert_eq!((v["originals"].clone(), v["bytes"].clone(), v["oldest"].clone(), v["edits"].clone(), v["addresses"].clone(), v["writes"].clone()), (json!(2), json!(7), json!(5), json!(1), json!(2), json!(3)));
    assert_eq!((v["ids"].as_array().unwrap().len(), v["blocked"].clone(), v["recheck"].clone()), (2, json!({"n": 1, "bytes": 6}), json!(true)));
    c.feed(&Reply::Peers(st.clone()));
    assert_eq!(list("onlyhere"), [ids[0].clone(), ids[2].clone()]);
    // It follows the status, not the library.
    st.only_here = Some(Default::default());
    c.feed(&Reply::Peers(st));
    assert_eq!(list("onlyhere"), Vec::<String>::new());
    // What it stores, and nobody to ask what may go: no engine runs here.
    let u = ok(&c, json!({"cmd": "cache_usage"}));
    let here: u64 = ids.iter().map(|id| s.store().blob_len(id, BlobKind::Original).unwrap()).sum();
    assert!(u["original"] == here && u["onlyHere"] == 0 && u["thumb"].as_u64().unwrap() > 0, "{u}");
    let e = c.handle_json(&json!({"v": 1, "id": 1, "cmd": "cache_clear"}).to_string());
    assert_eq!((e["ok"].clone(), e["code"].clone()), (json!(false), json!("not_ready")));
    ok(&c, json!({"cmd": "close"}));
}

/// D1: `disk_free` answers for a folder that is not there yet (its nearest
/// existing parent), needs no library, and the desktop has no `set_role`.
#[test]
fn disk_free_and_no_set_role() {
    let t = Tmp::new("diskfree");
    let c = ctl(&t);
    let there = ok(&c, json!({"cmd": "disk_free", "dir": t.0}));
    let below = ok(&c, json!({"cmd": "disk_free", "dir": t.0.join("not").join("made").join("yet")}));
    if cfg!(windows) {
        assert!(there["free"].as_u64().is_some_and(|n| n > 0), "{there}");
        let (x, y) = (there["free"].as_u64().unwrap() as i128, below["free"].as_u64().unwrap() as i128);
        assert!((x - y).abs() < 1 << 30, "same volume: {x} vs {y}");
    } else {
        assert!(there["free"].is_null() || there["free"].is_u64());
    }
    // The virtual disk of the store's tests decides what is "free" under a folder.
    let small = t.0.join("small");
    gleanash_store::space::limit(&small, 12345);
    assert_eq!(ok(&c, json!({"cmd": "disk_free", "dir": small.join("deeper")}))["free"], json!(12345));
    gleanash_store::space::limit(&small, u64::MAX);
    assert_eq!(call(&c, json!({"cmd": "disk_free"})).unwrap_err().code, "bad_request", "dir is required");
    assert_eq!(call(&c, json!({"cmd": "set_role", "role": "cache"})).unwrap_err().code, "unknown_command");
}

/// Where the person chooses the role (`Options::roles`, the iPhone app): `create` and `join` make the device what was
/// asked from its first record on, `set_role` changes it, and it is kept over a new device id and an empty replica.
/// Elsewhere a `role` in the request changes nothing.
#[test]
fn the_role_is_chosen_where_the_app_asks() {
    let t = Tmp::new("roles");
    let app = |name: &str, roles: bool| Control::owned(Options { app: t.0.join(name), sync: false, dpapi: false, relay: None, roles });
    let role = |c: &Control| {
        let d = ok(c, json!({"cmd": "devices"}));
        let me: Vec<&Value> = d.as_array().unwrap().iter().filter(|d| d["this"] == true).collect();
        assert_eq!(me.len(), 1, "{d}");
        assert_eq!(c.session().unwrap().my_role(), serde_json::from_value::<Role>(me[0]["role"].clone()).unwrap());
        me[0]["role"].as_str().unwrap().to_string()
    };

    let desk = app("desk", false);
    ok(&desk, json!({"cmd": "create", "dir": t.0.join("a"), "name": "A", "password": "password1", "role": "cache"}));
    assert_eq!(role(&desk), "archive", "a desktop is always an archive");
    assert_eq!(call(&desk, json!({"cmd": "set_role", "role": "cache"})).unwrap_err().code, "unknown_command");

    let phone = app("phone", true);
    let dir = t.0.join("b");
    ok(&phone, json!({"cmd": "create", "dir": dir, "name": "B", "password": "password1", "role": "cache"}));
    assert_eq!(role(&phone), "cache");
    let first = phone.session().unwrap().store().device();
    // Opened as another device (a copied folder; the same happens after a crash): its record tells the role.
    let copy = t.0.join("b2");
    std::fs::create_dir_all(&copy).unwrap();
    phone.session().unwrap().store().flush_now().unwrap();
    for f in ["library.json", "keys.json", "journal.jsonl"] {
        std::fs::copy(dir.join(f), copy.join(f)).unwrap();
    }
    ok(&phone, json!({"cmd": "close"}));
    ok(&phone, json!({"cmd": "open", "dir": copy, "password": "password1"}));
    assert_ne!(phone.session().unwrap().store().device(), first);
    assert_eq!(role(&phone), "cache");
    // The person changes it.
    ok(&phone, json!({"cmd": "set_role", "role": "archive"}));
    assert_eq!(role(&phone), "archive");
    ok(&phone, json!({"cmd": "set_role", "role": "cache"}));
    assert_eq!(role(&phone), "cache");
    assert_eq!(crate::sync::LibSync::role_of(&t.0.join("phone"), &copy), Some(Role::Cache));
    assert!(call(&phone, json!({"cmd": "set_role", "role": "boss"})).is_err());

    // A joined device starts with an empty replica (as a device that follows a rekey does): its own entry says what was chosen.
    let a = desk.session().unwrap();
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined_as(&t.0.join("c"), &t.0.join("app-c"), &offer, "password1", Some(Role::Cache)).unwrap();
    assert_eq!((b.my_role(), b.own_role()), (Role::Cache, Role::Cache));
    let plain = Session::create_joined(&t.0.join("d"), &t.0.join("app-d"), &offer, "password1").unwrap();
    assert_eq!(plain.my_role(), Role::Archive);
    assert_eq!(crate::sync::LibSync::role_of(&t.0.join("app-d"), &t.0.join("d")), None, "nothing was asked, nothing is kept");
}

/// Records request/answer pairs and the events of a real session for the web
/// UI's adapter test (web/tests/tauri_adapter.mjs replays them under Node as
/// the shell's transport would carry them). Writes the file only when
/// `GLEANASH_RECORD` names it; otherwise it only checks the script runs.
#[test]
fn records_a_session_for_the_web_adapter() {
    let t = Tmp::new("record");
    let c = ctl(&t);
    let ev = c.subscribe();
    let mut pairs: Vec<Value> = vec![];
    let mut run = |req: Value| -> Value {
        let a = c.handle_json(&req.to_string());
        pairs.push(json!({"req": req, "ans": a}));
        a
    };
    run(json!({"v": 1, "id": 1, "cmd": "status"}));
    run(json!({"v": 1, "id": 2, "cmd": "list", "query": {"search": "", "filters": {}, "sort": "Added", "desc": true, "view": "all"}, "offset": 0, "limit": 1000}));
    run(json!({"v": 1, "id": 3, "cmd": "create", "dir": t.0.join("lib"), "name": "Recorded", "password": "password1"}));
    let mut ids = vec![];
    for (i, (w, h)) in [(400u32, 300u32), (64, 64), (120, 300)].iter().enumerate() {
        let p = t.0.join(format!("p{i}.png"));
        std::fs::write(&p, png(30 * i as u8, *w, *h)).unwrap();
        ids.push(c.handle_value(json!({"cmd": "add", "path": p})).unwrap().as_str().unwrap().to_string());
    }
    let f = run(json!({"v": 1, "id": 4, "cmd": "folder", "name": "Trips"}))["result"].as_str().unwrap().to_string();
    run(json!({"v": 1, "id": 5, "cmd": "edit", "ids": [ids[0], ids[1]], "edit": {"add_tags": ["sea"], "add_folders": [f], "star": 3}}));
    run(json!({"v": 1, "id": 6, "cmd": "edit", "ids": [ids[2]], "edit": {"trash": true}}));
    // The queries in the form the web adapter sends them (1g-tauri.js wireQuery).
    let all = json!({"search": "", "filters": {}, "sort": "Added", "desc": true, "view": "all"});
    for (n, q) in [all.clone(), json!({"search": "", "filters": {}, "sort": "Added", "desc": true, "view": "folder", "arg": f}), json!({"search": "", "filters": {}, "sort": "Added", "desc": true, "view": "trash"}), json!({"search": "", "filters": {"kind": "image"}, "sort": "Name", "desc": false, "view": "all"}), json!({"search": "p0", "filters": {}, "sort": "Added", "desc": true, "view": "tag", "arg": "sea"}),
        // The filter popover's queries (tags all, folders any, shapes any, least rating, file types), also
        // compared with the phone's in-memory selection by web/tests/tauri_adapter.mjs.
        json!({"search": "", "filters": {"tags": ["sea"], "shapes": ["landscape", "square"], "min_star": 3, "exts": ["png"]}, "sort": "Added", "desc": true, "view": "all"}),
        json!({"search": "", "filters": {"shapes": ["portrait"]}, "sort": "Added", "desc": true, "view": "all"}),
        json!({"search": "", "filters": {"folders": [f]}, "sort": "Added", "desc": true, "view": "all"}),
        json!({"search": "", "filters": {"min_star": 4}, "sort": "Added", "desc": true, "view": "all"}),
        json!({"search": "", "filters": {"shapes": ["square"], "tags": ["sea"]}, "sort": "Added", "desc": true, "view": "all"})].into_iter().enumerate() {
        run(json!({"v": 1, "id": 10 + n, "cmd": "list", "query": q, "offset": 0, "limit": 1000}));
    }
    for (n, cmd) in ["status", "counts", "folders", "info", "settings", "members", "member_state", "devices", "sync_status"].iter().enumerate() {
        run(json!({"v": 1, "id": 20 + n, "cmd": cmd}));
    }
    run(json!({"v": 1, "id": 30, "cmd": "item", "id": ids[0]}));
    let me = c.handle_value(json!({"cmd": "members"})).unwrap()[0]["id"].as_str().unwrap().to_string();
    run(json!({"v": 1, "id": 31, "cmd": "removal_targets", "member": me, "cascade": true}));
    run(json!({"v": 1, "id": 32, "cmd": "lock", "folder": f, "pw": "folderpw1"}));
    run(json!({"v": 1, "id": 33, "cmd": "relock", "folder": f}));
    run(json!({"v": 1, "id": 34, "cmd": "unlock", "folder": f, "pw": "wrong"}));
    run(json!({"v": 1, "id": 35, "cmd": "folders"}));
    run(json!({"v": 1, "id": 36, "cmd": "list", "query": all, "offset": 0, "limit": 1000}));
    run(json!({"v": 1, "id": 37, "cmd": "nope"}));
    // Data safety as the desktop's screens ask it: space, recently
    // deleted (the trashed picture deleted for good, brought back, deleted and forgotten),
    // backup settings, a backup, originals not here.
    run(json!({"v": 1, "id": 40, "cmd": "space"}));
    run(json!({"v": 1, "id": 41, "cmd": "batch", "req": {"ids": [ids[2]], "action": "delete"}}));
    run(json!({"v": 1, "id": 42, "cmd": "recently_deleted"}));
    run(json!({"v": 1, "id": 43, "cmd": "restore_deleted", "ids": [ids[2]]}));
    run(json!({"v": 1, "id": 44, "cmd": "batch", "req": {"ids": [ids[2]], "action": "delete"}}));
    run(json!({"v": 1, "id": 45, "cmd": "forget_deleted", "ids": [ids[2]]}));
    run(json!({"v": 1, "id": 46, "cmd": "backup"}));
    run(json!({"v": 1, "id": 47, "cmd": "set_backup", "dest": t.0.join("usb").join("backup"), "every": "weekly"}));
    std::fs::create_dir_all(t.0.join("usb")).unwrap();
    let last = run(json!({"v": 1, "id": 48, "cmd": "backup_now"}));
    assert_eq!(last["result"]["ok"], json!(true), "{last}");
    run(json!({"v": 1, "id": 49, "cmd": "backup"}));
    run(json!({"v": 1, "id": 50, "cmd": "missing_originals"}));
    run(json!({"v": 1, "id": 51, "cmd": "disk_free", "dir": t.0.join("lib")}));    std::thread::sleep(Duration::from_millis(300));
    let events: Vec<Value> = ev.try_iter().map(|e| event_json(&e)).collect();
    assert!(events.iter().any(|e| e["ev"] == "library"), "library events recorded");
    let s = serde_json::to_string(&pairs).unwrap();
    assert!(!s.contains("\"fk\""), "no file key in a recorded answer");
    ok(&c, json!({"cmd": "close"}));
    if let Some(p) = std::env::var_os("GLEANASH_RECORD") {
        let out = json!({"note": "recorded by src/control_tests.rs records_a_session_for_the_web_adapter (GLEANASH_RECORD=<file>)", "ids": ids, "folder": f, "pairs": pairs, "events": events});
        // Paths of this machine's temp folder become a neutral one.
        let text = serde_json::to_string_pretty(&out).unwrap();
        let tmp = serde_json::to_string(&t.0.display().to_string()).unwrap();
        let text = text.replace(tmp.trim_matches('"'), r"C:\\tmp\\gl-record");
        std::fs::write(p, text).unwrap();
    }
}

/// Recently deleted and the space check on the command surface: `space`,
/// `recently_deleted`, `restore_deleted`, `forget_deleted`.
#[test]
fn recently_deleted_and_space_commands() {
    let t = Tmp::new("safety");
    let c = ctl(&t);
    let dir = t.0.join("lib");
    ok(&c, json!({"v": 1, "cmd": "create", "dir": dir, "name": "T", "password": "password1"}));
    let p = t.0.join("a.png");
    std::fs::write(&p, png(10, 40, 30)).unwrap();
    let a = ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string();
    let sp = ok(&c, json!({"cmd": "space"}));
    assert_eq!((sp["full"].clone(), sp["read_only"].clone(), sp["text"].clone()), (Value::Null, json!(false), json!("")));
    let bk = ok(&c, json!({"cmd": "backup"}));
    assert!(bk["archive_warning"].as_str().is_some_and(|t| !t.is_empty()) && bk["every"] == "off" && bk["last"].is_null(), "one archive, no backup: {bk}");
    assert_eq!(bk["archives_unseen"], json!([]), "no archive unseen (this device is the archive): {bk}");
    ok(&c, json!({"cmd": "edit", "ids": [a], "edit": {"trash": true}}));
    ok(&c, json!({"cmd": "empty_trash"}));
    let rows = ok(&c, json!({"cmd": "recently_deleted"}));
    assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");
    assert_eq!((rows[0]["id"].as_str(), rows[0]["kind"].as_str(), rows[0]["days_left"].as_u64()), (Some(a.as_str()), Some("item"), Some(30)));
    assert_eq!(ok(&c, json!({"cmd": "restore_deleted", "ids": [a]})), json!([a]));
    ok(&c, json!({"cmd": "item", "id": a}));
    assert_eq!(ok(&c, json!({"cmd": "list", "query": {"view": "trash"}}))["total"], 0, "back, out of the trash");
    assert!(ok(&c, json!({"cmd": "recently_deleted"})).as_array().unwrap().is_empty());
    ok(&c, json!({"cmd": "edit", "ids": [a], "edit": {"trash": true}}));
    ok(&c, json!({"cmd": "empty_trash"}));
    assert_eq!(ok(&c, json!({"cmd": "forget_deleted", "ids": [a]})), json!(1));
    assert!(ok(&c, json!({"cmd": "recently_deleted"})).as_array().unwrap().is_empty());
    ok(&c, json!({"cmd": "close"}));
}

/// A new library from a backup, then the open library moved into another one, over the commands: a wrong
/// password writes nothing, `restore_backup` is gone, the new library is open when the command answers, the
/// old folders stay as they were.
#[test]
fn a_new_library_from_a_backup_and_a_move_over_the_commands() {
    let t = Tmp::new("newlib");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "create", "dir": t.0.join("src"), "name": "Source", "password": "password1"}));
    let (pa, pb) = (t.0.join("a.png"), t.0.join("b.png"));
    let (ba, bb) = (png(10, 80, 60), png(200, 64, 64));
    std::fs::write(&pa, &ba).unwrap();
    std::fs::write(&pb, &bb).unwrap();
    let a = ok(&c, json!({"cmd": "add", "path": pa})).as_str().unwrap().to_string();
    let b = ok(&c, json!({"cmd": "add", "path": pb})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [a], "edit": {"name": "Sunset", "star": 3, "add_tags": ["sky"]}}));
    let bk = t.0.join("usb").join("backup");
    std::fs::create_dir_all(t.0.join("usb")).unwrap();
    ok(&c, json!({"cmd": "set_backup", "dest": bk, "every": "off", "password": "password1"}));
    let last = ok(&c, json!({"cmd": "backup_now"}));
    assert_eq!(last["ok"], true, "{last}");
    let gen = last["gen"].as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "close"}));
    let new_dir = t.0.join("restored");
    // `backup_probe` needs no open library; a wrong password writes nothing and says so by its code.
    assert_eq!(call(&c, json!({"cmd": "backup_probe", "backup": bk, "password": "not the password"})).unwrap_err().code, "wrong_password");
    assert_eq!(call(&c, json!({"cmd": "backup_probe", "backup": t.0.join("nowhere"), "password": "password1"})).unwrap_err().code, "bad_request");
    let pr = ok(&c, json!({"cmd": "backup_probe", "backup": bk, "password": "password1"}));
    assert_eq!((pr["name"].as_str(), pr["legacy"].clone(), pr["opened"].as_str(), pr["probe"]["items"].as_u64(), pr["probe"]["originals_missing"].as_u64()), (Some("Source"), json!(false), Some(gen.as_str()), Some(2), Some(0)), "{pr}");
    assert!(!pr["lib"].as_str().unwrap().is_empty(), "{pr}");
    assert_eq!((pr["gens"][0]["day"].as_str(), pr["gens"][0]["docs"].as_u64(), pr["gens"].as_array().unwrap().len()), (Some(gen.as_str()), Some(2), 1), "{pr}");
    assert!(c.session().is_none() && !new_dir.exists());
    // The restore that opened a backup as the same library's new device is gone.
    assert_eq!(call(&c, json!({"cmd": "restore_backup", "backup": bk, "dir": new_dir})).unwrap_err().code, "unknown_command");
    // A wrong password: no library, nothing written.
    let req = |pw: &str, dir: &Path| json!({"cmd": "new_library_from_backup", "backup": bk, "password": pw, "dir": dir});
    assert_eq!(call(&c, req("not the password", &new_dir)).unwrap_err().code, "wrong_password");
    assert!(!new_dir.exists() && c.session().is_none());
    // A folder with something in it, a short new password, a folder that is no backup, a day it has no copy of.
    std::fs::create_dir_all(t.0.join("full")).unwrap();
    std::fs::write(t.0.join("full").join("x.txt"), b"x").unwrap();
    assert_eq!(call(&c, req("password1", &t.0.join("full"))).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "new_library_from_backup", "backup": bk, "password": "password1", "dir": new_dir, "new_password": "short"})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "new_library_from_backup", "backup": t.0.join("full"), "password": "password1", "dir": new_dir})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "new_library_from_backup", "backup": bk, "password": "password1", "dir": new_dir, "day": "2001-01-01"})).unwrap_err().code, "bad_request");
    assert!(!new_dir.exists());
    // The right one: the new library is open when it answers, with the same content, in another library.
    let r = ok(&c, json!({"cmd": "new_library_from_backup", "backup": bk, "day": gen, "password": "password1", "dir": new_dir}));
    assert_eq!((r["name"].as_str(), r["made"]["items"].as_u64(), r["made"]["originals"].as_u64(), r["made"]["originals_missing"].as_u64()), (Some("Source"), Some(2), Some(2), Some(0)), "{r}");
    wait_event(&ev, 5, |e| matches!(e, Event::Opened { name } if name == "Source"));
    let first_lib = c.session().unwrap().lib_id();
    assert_eq!(c.session().unwrap().dir(), new_dir);
    let st = ok(&c, json!({"cmd": "state"}));
    assert_eq!(st["items"].as_array().unwrap().len(), 2);
    let item = ok(&c, json!({"cmd": "item", "id": a}));
    assert_eq!((item["name"].as_str(), item["star"].as_u64(), item["tags"].clone()), (Some("Sunset"), Some(3), json!(["sky"])));
    assert_eq!(ok(&c, json!({"cmd": "read", "item": b, "which": "original"}))["len"], bb.len());
    // The move: what it would carry, the password asked for, then the library is another one again.
    let p = ok(&c, json!({"cmd": "move_to_new_library_probe"}));
    assert_eq!((p["items"].as_u64(), p["originals"].as_u64(), p["originals_here"].as_u64(), p["originals_missing"].as_u64()), (Some(2), Some(2), Some(2), Some(0)), "{p}");
    let moved = t.0.join("moved");
    assert_eq!(call(&c, json!({"cmd": "move_to_new_library", "dir": moved})).unwrap_err().code, "bad_request", "the new password is asked for");
    assert!(!moved.exists());
    let m = ok(&c, json!({"cmd": "move_to_new_library", "dir": moved, "new_password": "password2"}));
    assert_eq!(m["made"]["items"], 2, "{m}");
    assert_eq!(c.session().unwrap().dir(), moved);
    assert_ne!(c.session().unwrap().lib_id(), first_lib);
    assert_eq!(ok(&c, json!({"cmd": "state"}))["items"].as_array().unwrap().len(), 2);
    ok(&c, json!({"cmd": "close"}));
    // The folders it came from are libraries still, each opening with its own password.
    ok(&c, json!({"cmd": "open", "dir": new_dir, "password": "password1"}));
    ok(&c, json!({"cmd": "close"}));
    assert_eq!(call(&c, json!({"cmd": "open", "dir": moved, "password": "password1"})).unwrap_err().code, "wrong_password");
    ok(&c, json!({"cmd": "open", "dir": moved, "password": "password2"}));
    ok(&c, json!({"cmd": "close"}));
}

/// `set_preview` (added for the web UI): the frame a video's card was given,
/// sealed under the item's own file key, its size and palette in the file
/// group. Nothing is written for an item that already has one.
#[test]
fn set_preview_command() {
    let t = Tmp::new("preview");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    // A video: its bytes are no picture, so adding it makes no preview.
    let p = t.0.join("clip.mp4");
    std::fs::write(&p, b"\0\0\0\x18ftypmp42 not really a video").unwrap();
    let id = ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string();
    let it = ok(&c, json!({"cmd": "item", "id": id}));
    assert!(it["has_thumb"].is_null() && it["preview_here"] == json!(false) && it["width"].is_null(), "no preview yet: {it}");
    assert_eq!(it["mime"], json!("video/mp4"));
    // The frame the window made (a picture of any kind; it is not re-encoded here).
    let frame = png(90, 320, 180);
    let data = crate::crypto::b64e(&frame);
    assert_eq!(call(&c, json!({"cmd": "set_preview", "id": id, "width": 0, "height": 180, "data": data})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "set_preview", "id": id, "width": 320, "height": 180, "data": "not base64!"})).unwrap_err().code, "bad_request");
    // Shares that are not one per colour, or over 100: refused.
    for w in [json!([50, 50]), json!([101])] {
        assert_eq!(call(&c, json!({"cmd": "set_preview", "id": id, "width": 320, "height": 180, "palette": [[10, 20, 30]], "palette_w": w, "data": data})).unwrap_err().code, "bad_request");
    }
    let r = ok(&c, json!({"cmd": "set_preview", "id": id, "width": 320, "height": 180, "palette": [[10, 20, 30]], "palette_w": [100], "data": data}));
    assert_eq!(r["ok"], json!(true), "{r}");
    let e = wait_event(&ev, 5, |e| library_items(e).iter().any(|i| i["id"] == id.as_str() && i["has_thumb"] == true));
    let row = library_items(&e).into_iter().find(|i| i["id"] == id.as_str()).unwrap();
    assert_eq!((row["width"].clone(), row["height"].clone(), row["palette"].clone(), row["palette_w"].clone()), (json!(320), json!(180), json!([[10, 20, 30]]), json!([100])));
    let it = ok(&c, json!({"cmd": "item", "id": id}));
    assert_eq!((it["preview_here"].clone(), it["width"].clone()), (json!(true), json!(320)));
    // It opens with the item's own file key (the preview stream gives the picture back).
    assert_eq!(c.stream(&id, Which::Preview, None).unwrap().bytes(), &frame[..]);
    // A second frame is not written (another device's may be better); the first stays.
    let other = png(1, 1, 1);
    assert_eq!(ok(&c, json!({"cmd": "set_preview", "id": id, "width": 1, "height": 1, "data": crate::crypto::b64e(&other)}))["ok"], json!(false));
    assert_eq!(c.stream(&id, Which::Preview, None).unwrap().bytes(), &frame[..]);
    // An item that is not there: nothing happens, no error.
    assert_eq!(ok(&c, json!({"cmd": "set_preview", "id": "gone", "width": 1, "height": 1, "data": data}))["ok"], json!(false));
    ok(&c, json!({"cmd": "close"}));
}

/// `add_clip`: a clip is an item with `clip`, a preview of its own and no
/// original; the same span twice is one item; a clip of a clip names the video; tags and folders are copied once.
#[test]
fn add_clip_command() {
    let t = Tmp::new("addclip");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let s = c.session().unwrap();
    let p = t.0.join("dance_ref.mp4");
    std::fs::write(&p, b"\0\0\0\x18ftypmp42 not really a video").unwrap();
    let vid = ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string();
    let fid = ok(&c, json!({"cmd": "folder", "name": "Dance"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [vid], "edit": {"add_tags": ["pose"], "add_folders": [fid]}}));
    let frame = png(90, 160, 90);
    let data = crate::crypto::b64e(&frame);
    let add = |c: &Control, src: &str, a: u64, b: u64| call(c, json!({"cmd": "add_clip", "src": src, "a": a, "b": b, "preview": {"width": 160, "height": 90, "palette": [[1, 2, 3]], "data": data}}));
    // Wrong requests (nothing is written).
    for (src, a, b) in [(vid.as_str(), 5u64, 5u64), (vid.as_str(), 9000, 3000), (vid.as_str(), 1000, 1499), ("gone", 1000, 3000)] {
        assert_eq!(add(&c, src, a, b).unwrap_err().code, "bad_request", "{src} {a} {b}");
    }
    assert_eq!(call(&c, json!({"cmd": "add_clip", "src": vid, "a": 1000, "b": 3000, "preview": {"width": 0, "height": 90, "data": data}})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "add_clip", "src": vid, "a": 1000, "b": 3000, "preview": {"width": 1, "height": 1, "data": "not base64!"}})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "add_clip", "src": vid, "a": 1000, "b": 3000, "preview": {"width": 160, "height": 90, "palette": [[1, 2, 3]], "palette_w": [60, 40], "data": data}})).unwrap_err().code, "bad_request");
    assert_eq!(ok(&c, json!({"cmd": "counts"}))["all"], json!(1));
    // An image is no video.
    let img = t.0.join("pic.png");
    std::fs::write(&img, png(1, 8, 8)).unwrap();
    let pic = ok(&c, json!({"cmd": "add", "path": img})).as_str().unwrap().to_string();
    assert_eq!(add(&c, &pic, 1000, 3000).unwrap_err().code, "bad_request");

    // The clip.
    let r = ok(&c, json!({"cmd": "add_clip", "src": vid, "a": 12000, "b": 18400, "preview": {"width": 160, "height": 90, "palette": [[1, 2, 3]], "palette_w": [100], "data": data}}));
    assert_eq!(r["existed"], json!(false));
    let id = r["id"].as_str().unwrap().to_string();
    let it = ok(&c, json!({"cmd": "item", "id": id}));
    assert_eq!(it["name"], json!("dance_ref 0:12–0:18"));
    assert_eq!((it["mime"].clone(), it["ext"].clone()), (json!("video/mp4"), json!("mp4")));
    eprintln!("add_clip answer: {r}
item: {}", serde_json::to_string_pretty(&it).unwrap());
    assert_eq!(it["clip"]["src"], json!(vid));
    assert_eq!((it["clip"]["a"].clone(), it["clip"]["b"].clone()), (json!(12000), json!(18400)));
    assert_eq!(it["file"], json!(false), "no original of its own");
    assert_eq!(it["has_thumb"], json!(true));
    assert_eq!((it["palette"].clone(), it["palette_w"].clone()), (json!([[1, 2, 3]]), json!([100])));
    assert_eq!(it["tags"], json!(["pose"]));
    assert_eq!(it["folders"], json!([fid]));
    assert!(it.get("fk").is_none() && it["size"].is_null(), "{it}");
    assert!(ok(&c, json!({"cmd": "item", "id": vid}))["clip"].is_null(), "an ordinary item has no `clip`");
    // Its preview is its own, and opens with its own key.
    assert_eq!(c.stream(&id, Which::Preview, None).unwrap().bytes(), &frame[..]);
    assert_eq!(ok(&c, json!({"cmd": "counts"}))["all"], json!(3));
    // Tags and folders were copied once: the video's later tag does not follow.
    ok(&c, json!({"cmd": "edit", "ids": [vid], "edit": {"add_tags": ["later"]}}));
    assert_eq!(ok(&c, json!({"cmd": "item", "id": id}))["tags"], json!(["pose"]));

    // The same span again: the clip that is there, nothing new.
    let again = ok(&c, json!({"cmd": "add_clip", "src": vid, "a": 12000, "b": 18400}));
    assert_eq!((again["id"].clone(), again["existed"].clone()), (json!(id), json!(true)));
    assert_eq!(ok(&c, json!({"cmd": "counts"}))["all"], json!(3));
    // A clip of the clip names the video, the span being on the video's timeline and inside the clip.
    assert_eq!(add(&c, &id, 11000, 15000).unwrap_err().code, "bad_request");
    let n = ok(&c, json!({"cmd": "add_clip", "src": id, "a": 13000, "b": 15000}));
    let nid = n["id"].as_str().unwrap().to_string();
    let nit = ok(&c, json!({"cmd": "item", "id": nid}));
    assert_eq!(nit["clip"]["src"], json!(vid), "not a chain");
    assert_eq!(nit["name"], json!("dance_ref 0:13–0:15"));
    assert_eq!(nit["has_thumb"].clone(), json!(null), "no picture made for this one yet");
    // …and the same span made from the video is that clip.
    assert_eq!(ok(&c, json!({"cmd": "add_clip", "src": vid, "a": 13000, "b": 15000}))["id"], json!(nid));
    // In the trash, making it again brings it back.
    ok(&c, json!({"cmd": "edit", "ids": [nid], "edit": {"trash": true}}));
    assert_eq!(ok(&c, json!({"cmd": "item", "id": nid}))["deleted"], json!(true));
    let back = ok(&c, json!({"cmd": "add_clip", "src": vid, "a": 13000, "b": 15000}));
    assert_eq!((back["id"].clone(), back["existed"].clone()), (json!(nid), json!(true)));
    assert_eq!(ok(&c, json!({"cmd": "item", "id": nid}))["deleted"], json!(null));
    // A preview can be made later for a clip that has none, with its own key (set_preview).
    assert_eq!(ok(&c, json!({"cmd": "set_preview", "id": nid, "width": 160, "height": 90, "data": data}))["ok"], json!(true));
    assert_eq!(c.stream(&nid, Which::Preview, None).unwrap().bytes(), &frame[..]);

    // The engine's index: a preview to fetch, never an original; and no hash back-fill is tried.
    for x in [&id, &nid] {
        assert!(!s.live.has_kind(x, BlobKind::Original), "{x}: a clip has no original");
    }
    assert!(s.live.has_kind(&id, BlobKind::Thumb) && s.live.has_kind(&nid, BlobKind::Thumb));
    assert!(s.live.has_kind(&vid, BlobKind::Original));
    assert!(!s.missing_originals().contains(&id) && !s.missing_originals().contains(&nid));
    assert_eq!(s.backfill_hashes(100), 0, "the video's hash is known; a clip has no original to hash");
    ok(&c, json!({"cmd": "close"}));
}

/// `add_frame`: an ordinary picture with an original of its own, in the video's folders (under their lock from the first
/// commit) and with its tags; the same picture again is that entry; the video's end does not touch it.
#[test]
fn add_frame_command() {
    let t = Tmp::new("addframe");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let p = t.0.join("dance_ref.mp4");
    std::fs::write(&p, b"\0\0\0\x18ftypmp42 not really a video").unwrap();
    let vid = ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string();
    let open = ok(&c, json!({"cmd": "folder", "name": "Dance"})).as_str().unwrap().to_string();
    let shut = ok(&c, json!({"cmd": "folder", "name": "Private"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [vid], "edit": {"add_tags": ["pose"], "add_folders": [open]}}));
    let frame = png(90, 160, 90);
    let add = |src: &str, bytes: &[u8]| call(&c, json!({"cmd": "add_frame", "src": src, "name": "dance_ref 0:12.4", "data": crate::crypto::b64e(bytes)}));
    assert_eq!(add("gone", &frame).unwrap_err().code, "bad_request");
    assert_eq!(add(&vid, b"no picture").unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "add_frame", "src": vid, "name": "x", "data": "***"})).unwrap_err().code, "bad_request");
    assert_eq!(ok(&c, json!({"cmd": "counts"}))["all"], json!(1));

    let r = add(&vid, &frame).unwrap();
    assert_eq!(r["existed"], json!(false));
    let id = r["id"].as_str().unwrap().to_string();
    let it = ok(&c, json!({"cmd": "item", "id": id}));
    assert_eq!((&it["name"], &it["ext"], &it["mime"]), (&json!("dance_ref 0:12.4"), &json!("png"), &json!("image/png")));
    assert_eq!((&it["width"], &it["height"], &it["has_thumb"]), (&json!(160), &json!(90), &json!(true)));
    assert_eq!((&it["tags"], &it["folders"]), (&json!(["pose"]), &json!([open])));
    assert!(it["file"] == json!(true) && it["clip"].is_null(), "a file of its own: {it}");
    assert_eq!(c.stream(&id, Which::Original, None).unwrap().bytes(), &frame[..]);
    assert_eq!(add(&id, &frame).unwrap_err().code, "bad_request", "a picture has no frames");

    // The same frame again: that entry, back out of the trash.
    ok(&c, json!({"cmd": "edit", "ids": [id], "edit": {"trash": true}}));
    let again = add(&vid, &frame).unwrap();
    assert_eq!((&again["id"], &again["existed"]), (&json!(id), &json!(true)));
    assert_eq!(ok(&c, json!({"cmd": "item", "id": id}))["deleted"], json!(null));

    // A video in an open folder and a locked one: the picture is in both, under the lock.
    ok(&c, json!({"cmd": "lock", "folder": shut, "pw": "folderpw1"}));
    ok(&c, json!({"cmd": "edit", "ids": [vid], "edit": {"add_folders": [shut]}}));
    let hid = add(&vid, &png(91, 160, 90)).unwrap()["id"].as_str().unwrap().to_string();
    let it = ok(&c, json!({"cmd": "item", "id": hid}));
    assert!(it["vault"].is_string() && it["folders"].as_array().unwrap().len() == 2, "{it}");
    ok(&c, json!({"cmd": "relock", "folder": shut}));
    assert!(call(&c, json!({"cmd": "item", "id": hid})).is_err(), "hidden with the video");
    ok(&c, json!({"cmd": "unlock", "folder": shut, "pw": "folderpw1"}));

    // The video deleted for good: the picture stays.
    ok(&c, json!({"cmd": "batch", "req": {"ids": [vid], "action": "delete"}}));
    assert_eq!(c.stream(&id, Which::Original, None).unwrap().bytes(), &frame[..]);
    ok(&c, json!({"cmd": "close"}));
}

/// `add_clip` of an audio file: the same item as for a video, with no preview
/// (there is no frame to take) and no picture size; tags are copied; the same span twice is one item.
#[test]
fn add_clip_of_audio() {
    let t = Tmp::new("addclipaudio");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let s = c.session().unwrap();
    let p = t.0.join("theme.mp3");
    std::fs::write(&p, b"ID3\x04\0\0\0\0\0\0 not really an mp3").unwrap();
    let aud = ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string();
    assert_eq!(ok(&c, json!({"cmd": "item", "id": aud}))["mime"], json!("audio/mpeg"));
    ok(&c, json!({"cmd": "edit", "ids": [aud], "edit": {"add_tags": ["bgm"]}}));
    let r = ok(&c, json!({"cmd": "add_clip", "src": aud, "a": 5000, "b": 9300}));
    assert_eq!(r["existed"], json!(false), "{r}");
    let id = r["id"].as_str().unwrap().to_string();
    let it = ok(&c, json!({"cmd": "item", "id": id}));
    assert_eq!(it["name"], json!("theme 0:05–0:09"));
    assert_eq!((it["mime"].clone(), it["ext"].clone()), (json!("audio/mpeg"), json!("mp3")));
    assert_eq!((it["clip"]["src"].clone(), it["clip"]["a"].clone(), it["clip"]["b"].clone()), (json!(aud), json!(5000), json!(9300)));
    assert_eq!(it["file"], json!(false), "no original of its own");
    assert!(it["has_thumb"].is_null() || it["has_thumb"] == json!(false), "no preview: {it}");
    assert_eq!(it["tags"], json!(["bgm"]));
    assert_eq!(ok(&c, json!({"cmd": "add_clip", "src": aud, "a": 5000, "b": 9300}))["id"], json!(id), "the same span is the same clip");
    // Another file type is no media.
    let q = t.0.join("note.txt");
    std::fs::write(&q, b"hello").unwrap();
    let txt = ok(&c, json!({"cmd": "add", "path": q})).as_str().unwrap().to_string();
    assert_eq!(call(&c, json!({"cmd": "add_clip", "src": txt, "a": 0, "b": 2000})).unwrap_err().code, "bad_request");
    assert!(!s.live.has_kind(&id, BlobKind::Original) && s.live.has_kind(&aud, BlobKind::Original));
    ok(&c, json!({"cmd": "close"}));
}

/// A clip goes out as its original's whole file (copy, export, open with the
/// default app, drag out); `clips_of` tells which clips lose their original when entries are deleted for good (decision
/// 11), and the deletion with them leaves none behind; the "audio" kind filter holds the audio and not the "image" one.
#[test]
fn clips_go_out_as_their_original_and_clips_of_counts_the_orphans() {
    let t = Tmp::new("clipout");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let v = t.0.join("dance_ref.mp4");
    std::fs::write(&v, b"\0\0\0\x18ftypmp42 not really a video").unwrap();
    let vid = ok(&c, json!({"cmd": "add", "path": v})).as_str().unwrap().to_string();
    let m = t.0.join("theme.mp3");
    std::fs::write(&m, b"ID3\x04\0\0\0\0\0\0 not really an mp3").unwrap();
    let aud = ok(&c, json!({"cmd": "add", "path": m})).as_str().unwrap().to_string();
    let w = t.0.join("old.wma");
    std::fs::write(&w, b"wma bytes").unwrap();
    let wma = ok(&c, json!({"cmd": "add", "path": w})).as_str().unwrap().to_string();
    assert_eq!(ok(&c, json!({"cmd": "item", "id": wma}))["mime"], json!("audio/x-ms-wma"));
    let clip = |src: &str, a: u64, b: u64| ok(&c, json!({"cmd": "add_clip", "src": src, "a": a, "b": b}))["id"].as_str().unwrap().to_string();
    let (c1, c2, c3) = (clip(&vid, 1000, 4000), clip(&vid, 5000, 9000), clip(&aud, 2000, 6000));

    // The kind filter: audio is its own kind (an audio clip too), and the "image" one has none of it.
    let kind = |k: &str| {
        let mut v: Vec<String> = ok(&c, json!({"cmd": "list", "query": {"filters": {"kind": k}}, "limit": 100}))["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
        v.sort();
        v
    };
    let mut want = vec![aud.clone(), wma.clone(), c3.clone()];
    want.sort();
    assert_eq!(kind("audio"), want);
    assert!(kind("image").is_empty(), "{:?}", kind("image"));
    let mut vids = vec![vid.clone(), c1.clone(), c2.clone()];
    vids.sort();
    assert_eq!(kind("video"), vids);

    // Files out: the clip stands for its original (once, however it is reached).
    let out = t.0.join("out");
    std::fs::create_dir_all(&out).unwrap();
    ok(&c, json!({"cmd": "export", "ids": [c1, c2, vid], "dir": out}));
    let names: Vec<String> = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["dance_ref.mp4".to_string()], "the whole original, once");
    assert_eq!(std::fs::read(out.join("dance_ref.mp4")).unwrap(), std::fs::read(&v).unwrap());
    let files = c.drag_files(&[c3.clone()]).unwrap();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].file_name().unwrap().to_string_lossy().starts_with("theme"), "{files:?}");
    c.drag_done(&[c3.clone()], DragTarget::None);

    // `clips_of`: what loses its original.
    let ids = |v: Value| -> Vec<String> { let mut x: Vec<String> = v["ids"].as_array().unwrap().iter().map(|i| i.as_str().unwrap().to_string()).collect(); x.sort(); x };
    let mut both = vec![c1.clone(), c2.clone()];
    both.sort();
    let of_vid = ok(&c, json!({"cmd": "clips_of", "ids": [vid]}));
    assert_eq!((of_vid["count"].clone(), ids(of_vid)), (json!(2), both.clone()));
    assert_eq!(ok(&c, json!({"cmd": "clips_of", "ids": [vid, c1]}))["count"], json!(1), "a clip going with it anyway is not counted");
    assert_eq!(ok(&c, json!({"cmd": "clips_of", "ids": [c1]}))["count"], json!(0), "a clip is no original");
    assert_eq!(ok(&c, json!({"cmd": "clips_of", "trash": true}))["count"], json!(0), "nothing in the trash");
    ok(&c, json!({"cmd": "edit", "ids": [vid], "edit": {"trash": true}}));
    assert_eq!(ids(ok(&c, json!({"cmd": "clips_of", "trash": true}))), both, "the clips of what is in the trash");
    ok(&c, json!({"cmd": "edit", "ids": [c1], "edit": {"trash": true}}));
    assert_eq!(ok(&c, json!({"cmd": "clips_of", "trash": true}))["count"], json!(1), "the trashed clip goes with the trash");

    // Deleting the original with its clips leaves none; without them they stay and have no original.
    ok(&c, json!({"cmd": "batch", "req": {"ids": [vid, c2], "action": "delete"}}));
    let rest: Vec<String> = ok(&c, json!({"cmd": "list", "query": {"view": "all"}, "limit": 100}))["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
    assert!(!rest.contains(&vid) && !rest.contains(&c2), "{rest:?}");
    let s = c.session().unwrap();
    assert!(s.original_of_clip(&c3).is_some(), "an audio clip still has its original");
    ok(&c, json!({"cmd": "batch", "req": {"ids": [aud], "action": "delete"}}));
    assert!(s.original_of_clip(&c3).is_none(), "its original is gone: the clip stays");
    assert_eq!(ok(&c, json!({"cmd": "item", "id": c3}))["clip"]["src"], json!(aud));
    ok(&c, json!({"cmd": "close"}));
}

/// A clip made on another device reaches this one with its record and preview only: the sync engine asks for the
/// preview and never for the clip's original, the originals counts leave it out, the video itself is still wanted
#[test]
fn a_clip_from_another_device_wants_no_original() {
    let t = Tmp::new("clipsync");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Shared", "password": "password1"}));
    let a = c.session().unwrap();
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined(&t.0.join("b"), &t.0.join("app-b"), &offer, "password1").unwrap();
    let video = b.add_file(b"\0\0\0\x18ftypmp42 a video of b", "move.mp4", None, "").unwrap();
    let (made, existed) = b.add_clip(&video.id, 2000, 9000, Some(crate::session::ClipPreview { width: 16, height: 9, palette: vec![], palette_w: vec![], bytes: png(7, 16, 9) })).unwrap();
    assert!(!existed && made.clip.is_some() && !made.has_original() && made.has_thumb);
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    wait_event(&ev, 10, |e| library_items(e).iter().any(|i| i["id"] == made.id.as_str()));
    // The video's original is missing here, the clip's is not (it has none).
    let missing = a.missing_originals();
    assert_eq!(missing, vec![video.id.clone()], "{missing:?}");
    assert_eq!(peers_json(&a.compute_status())["originals_missing"]["count"], json!(1));
    assert!(a.live.has_kind(&video.id, BlobKind::Original) && !a.live.has_kind(&made.id, BlobKind::Original) && a.live.has_kind(&made.id, BlobKind::Thumb));
    // What the engine wants is what `missing_blobs` minus the index leaves: the clip's preview, never its original.
    let wants = |k: BlobKind| -> Vec<String> { a.store().missing_blobs(k).into_iter().filter(|x| a.live.has_kind(x, k)).collect() };
    assert_eq!(wants(BlobKind::Original), vec![video.id.clone()]);
    assert_eq!(wants(BlobKind::Thumb), vec![made.id.clone()]);
    // The preview arrives and opens with the clip's own key.
    let bytes = b.store().read_blob(&made.id, gleanash_store::BlobKind::Thumb, 0, usize::MAX).unwrap();
    a.store().put_preview(&made.id, &bytes).unwrap();
    assert!(wants(BlobKind::Thumb).is_empty());
    assert_eq!(a.verify_blob(&made.id, gleanash_sync::BlobKind::Thumb), Some(true));
    drop(b);
    ok(&c, json!({"cmd": "close"}));
}

/// `upload` says which entries its files are (a mood board puts them on itself): the new ones, and for a file
/// already in the library the entry it was merged into.
#[test]
fn upload_says_which_entries_it_stored() {
    let t = Tmp::new("upids");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let file = |name: &str, n: u8| {
        let p = t.0.join(name);
        std::fs::write(&p, png(n, 20, 10)).unwrap();
        p
    };
    let old = ok(&c, json!({"cmd": "add", "path": file("a.png", 1)})).as_str().unwrap().to_string();
    let got = ok(&c, json!({"cmd": "upload", "paths": [file("again.png", 1), file("b.png", 2), t.0.join("missing.png")]}));
    let ids = got["ids"].as_array().unwrap_or_else(|| panic!("{got}"));
    assert_eq!((ids.len(), &ids[0]), (2, &json!(old)), "{got}");
    assert_eq!(ok(&c, json!({"cmd": "item", "id": ids[1].as_str().unwrap()}))["name"], json!("b"));
    ok(&c, json!({"cmd": "close"}));
}

/// `board_new` / `board_edit` / `board_get`: a board is an item with `board` (a summary)
/// and no file; its elements name library items; a locked item goes only on a board in that folder; an item edit keeps
/// the elements; the own-edit log keeps a board edit element by element.
#[test]
fn board_commands() {
    let t = Tmp::new("board");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let s = c.session().unwrap();
    let add = |name: &str, n: u8, w: u32, h: u32| {
        let p = t.0.join(name);
        std::fs::write(&p, png(n, w, h)).unwrap();
        ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string()
    };
    let (a, b, d) = (add("a.png", 1, 40, 30), add("b.png", 2, 30, 60), add("d.png", 3, 10, 10));
    let made = ok(&c, json!({"cmd": "board_new", "name": "Poses", "items": [a, b, d]}));
    let id = made["id"].as_str().unwrap().to_string();
    let it = ok(&c, json!({"cmd": "item", "id": id}));
    assert_eq!((it["name"].clone(), it["ext"].clone(), it["mime"].clone(), it["file"].clone()), (json!("Poses"), json!("board"), json!("application/x-gleanash-board"), json!(false)), "{it}");
    assert_eq!((it["board"]["n"].clone(), it["board"]["bbox"].clone()), (json!(3), json!([0, 0, 6100, 9100])));
    assert!(it.get("fk").is_none() && it["size"].is_null() && it["has_thumb"].is_null() && it["clip"].is_null(), "{it}");
    assert!(ok(&c, json!({"cmd": "item", "id": a}))["board"].is_null());
    let got = ok(&c, json!({"cmd": "board_get", "id": id}));
    assert_eq!((got["used"].clone(), got["v"].clone(), got["board"].clone()), (json!(3), json!(1), it["board"].clone()));
    let refs: std::collections::BTreeSet<String> = got["refs"].as_object().unwrap().values().map(|v| v.as_str().unwrap().to_string()).collect();
    assert_eq!(refs, [a.clone(), b.clone(), d.clone()].into());

    // Edit: add a text, nothing twice, remove.
    let text = json!({"t": "txt", "text": "손 모양", "x": -10, "w": 3000, "size": 320, "bg": true, "z": "a9"});
    let edit = |put: Value, del: Value| call(&c, json!({"cmd": "board_edit", "id": id, "put": put, "del": del}));
    assert_eq!(edit(json!({"t1": text}), json!([])).unwrap()["changed"], json!(true));
    let rev = ok(&c, json!({"cmd": "item", "id": id}))["board"]["rev"].clone();
    assert_ne!(rev, it["board"]["rev"]);
    assert_eq!(edit(json!({"t1": text}), json!([])).unwrap()["changed"], json!(false));
    let first = got["refs"].as_object().unwrap().iter().find(|(_, v)| *v == &json!(a)).unwrap().0.clone();
    assert_eq!(edit(json!({}), json!([first])).unwrap()["changed"], json!(true));
    let got = ok(&c, json!({"cmd": "board_get", "id": id}));
    assert_eq!((got["used"].clone(), got["board"]["n"].clone(), got["elements"]["t1"]["text"].clone()), (json!(4), json!(3), json!("손 모양")));
    assert!(got["elements"].get(&first).is_none() && got["elements"]["t1"].get("h").is_none());
    // Renaming and tagging the board keep its elements.
    ok(&c, json!({"cmd": "edit", "ids": [id], "edit": {"add_tags": ["ref"]}}));
    ok(&c, json!({"cmd": "patch", "item": id, "patch": {"name": "Hands"}}));
    assert_eq!(ok(&c, json!({"cmd": "board_get", "id": id}))["elements"], got["elements"]);
    // The own-edit log: the record's creation, then one entry per element touched.
    let fields: Vec<String> = s.store().log().iter().filter(|e| e.id == id).filter_map(|e| match &e.op {
        gleanash_core::member::carry::EditOp::Set { field, .. } if field.starts_with("_board/") => Some(field.clone()),
        _ => None,
    }).collect();
    assert_eq!(fields.len(), 2, "{fields:?}");

    // Wrong requests.
    assert_eq!(call(&c, json!({"cmd": "board_new", "name": " "})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "board_new", "name": "n", "items": ["gone"]})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "board_new", "name": "n", "items": [id]})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "board_new", "name": "n", "items": vec![a.clone(); 501]})).unwrap_err().code, "board_full");
    assert_eq!(call(&c, json!({"cmd": "board_get", "id": a})).unwrap_err().code, "bad_request");
    assert_eq!(call(&c, json!({"cmd": "board_get", "id": "gone"})).unwrap_err().code, "not_found");
    assert_eq!(edit(json!({"e": {"t": "img", "src": a, "x": 1.5, "w": 100, "z": "a0"}}), json!([])).unwrap_err().code, "bad_request", "integers only");
    assert_eq!(edit(json!({"e": {"t": "img", "src": a, "w": 0, "z": "a0"}}), json!([])).unwrap_err().code, "bad_request");

    // The kind filter and what a board is not: a file to hold, hash or give a preview.
    let kind = |k: &str| ok(&c, json!({"cmd": "list", "query": {"filters": {"kind": k}}, "limit": 100}))["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(kind("board"), [id.clone()].into());
    assert_eq!(kind("image"), [a.clone(), b.clone(), d.clone()].into());
    assert!(!s.live.has_kind(&id, BlobKind::Original) && !s.live.has_kind(&id, BlobKind::Thumb));
    assert!(!s.missing_originals().contains(&id));
    assert_eq!(s.backfill_hashes(100), 0);
    assert_eq!(ok(&c, json!({"cmd": "set_preview", "id": id, "width": 8, "height": 8, "data": crate::crypto::b64e(&png(1, 8, 8))}))["ok"], json!(false));

    // A locked folder: its item goes on a board inside it only.
    let f = ok(&c, json!({"cmd": "folder", "name": "Private"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [b], "edit": {"add_folders": [f]}}));
    ok(&c, json!({"cmd": "lock", "folder": f, "pw": "folderpw1"}));
    assert_eq!(call(&c, json!({"cmd": "board_new", "name": "out", "items": [b]})).unwrap_err().code, "board_locked");
    assert_eq!(edit(json!({"e": {"t": "img", "src": b, "w": 100, "z": "a0"}}), json!([])).unwrap_err().code, "board_locked");
    let inside = ok(&c, json!({"cmd": "board_new", "name": "in", "folder": f, "items": [b, a]}))["id"].as_str().unwrap().to_string();
    assert_eq!(ok(&c, json!({"cmd": "item", "id": inside}))["folders"], json!([f]));
    ok(&c, json!({"cmd": "relock", "folder": f}));
    assert_eq!(call(&c, json!({"cmd": "board_get", "id": inside})).unwrap_err().code, "not_found", "closed: not here");
    // The board outside still names the item it had; closed, it shows nothing for it.
    let shown = |v: &Value| v["refs"].as_object().unwrap().values().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>();
    let got = ok(&c, json!({"cmd": "board_get", "id": id}));
    assert_eq!(got["elements"].as_object().unwrap().values().filter(|e| e["t"] == "img").count(), 2, "{got}");
    assert_eq!(shown(&got), [d.clone()], "{got}");

    // Deleting an item leaves its element; it shows nothing.
    ok(&c, json!({"cmd": "batch", "req": {"ids": [d], "action": "delete"}}));
    let got = ok(&c, json!({"cmd": "board_get", "id": id}));
    assert!(shown(&got).is_empty(), "{got}");
    assert_eq!(got["board"]["n"], json!(3));
    ok(&c, json!({"cmd": "close"}));
}

/// The card picture the window drew for a board: kept sealed in `boards/` of the library
/// folder (not in the preview pack), given back for the same entries only, and not while one of them is locked.
#[test]
fn board_thumbnails() {
    let t = Tmp::new("boardthumb");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let add = |name: &str, n: u8| {
        let p = t.0.join(name);
        std::fs::write(&p, png(n, 20, 20)).unwrap();
        ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string()
    };
    let (a, b) = (add("a.png", 1), add("b.png", 2));
    let id = ok(&c, json!({"cmd": "board_new", "name": "Poses", "items": [a, b]}))["id"].as_str().unwrap().to_string();
    let picture = b"a drawn board, as the window packs it".to_vec();
    let get = |refs: &[&String]| ok(&c, json!({"cmd": "board_thumb", "id": id, "refs": refs}))["data"].clone();
    let put = |id: &str, refs: &[&String]| ok(&c, json!({"cmd": "board_thumb_put", "id": id, "refs": refs, "data": crate::crypto::b64e(&picture)}))["ok"].clone();
    assert_eq!(get(&[&a, &b]), Value::Null, "nothing drawn yet");
    assert_eq!(put(&id, &[&a, &b]), json!(true));
    assert_eq!(get(&[&b, &a]), json!(crate::crypto::b64e(&picture)), "the order of the entries does not matter");
    assert_eq!(get(&[&a]), Value::Null, "drawn from other entries: another key");
    let file = t.0.join("lib").join("boards").join(format!("{id}.thumb"));
    let sealed = std::fs::read(&file).unwrap();
    assert!(!sealed.windows(picture.len()).any(|w| w == picture), "sealed on disk");
    assert!(!c.session().unwrap().store().has_blob(&id, BlobKind::Thumb), "not in the preview pack");
    assert_eq!(put(&a, &[&b]), json!(false), "not a board");
    assert_eq!(call(&c, json!({"cmd": "board_thumb_put", "id": id, "refs": [], "data": ""})).unwrap_err().code, "bad_request");

    // One of the entries goes behind a lock: open it still reads, closed it does not (and a new one is not written for it).
    let f = ok(&c, json!({"cmd": "folder", "name": "Private"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [b], "edit": {"add_folders": [f]}}));
    ok(&c, json!({"cmd": "lock", "folder": f, "pw": "folderpw1"}));
    assert_eq!(get(&[&a, &b]), json!(crate::crypto::b64e(&picture)));
    ok(&c, json!({"cmd": "relock", "folder": f}));
    assert_eq!(get(&[&a, &b]), Value::Null);
    assert_eq!(put(&id, &[&a, &b]), json!(false));
    assert_eq!(put(&id, &[&a]), json!(true), "the picture drawn with the cell instead");
    assert_eq!(get(&[&a]), json!(crate::crypto::b64e(&picture)));
    ok(&c, json!({"cmd": "close"}));
}

/// A board made on another device reaches this one as a record only: the archive asks for no original and no preview
/// of it, and counts none as missing.
#[test]
fn a_board_from_another_device_wants_no_file() {
    let t = Tmp::new("boardsync");
    let c = ctl(&t);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Shared", "password": "password1"}));
    let a = c.session().unwrap();
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined(&t.0.join("b"), &t.0.join("app-b"), &offer, "password1").unwrap();
    let pic = b.add_file(&png(3, 12, 8), "pose.png", None, "").unwrap();
    let board = b.board_new("Poses", None, std::slice::from_ref(&pic.id)).unwrap();
    assert!(board.board.is_some() && !board.has_original() && !board.has_thumb);
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    wait_event(&ev, 10, |e| library_items(e).iter().any(|i| i["id"] == board.id.as_str()));
    assert_eq!(a.missing_originals(), vec![pic.id.clone()], "the picture's, not the board's");
    assert_eq!(peers_json(&a.compute_status())["originals_missing"]["count"], json!(1));
    assert!(!a.live.has_kind(&board.id, BlobKind::Original) && !a.live.has_kind(&board.id, BlobKind::Thumb));
    let wants = |k: BlobKind| -> Vec<String> { a.store().missing_blobs(k).into_iter().filter(|x| a.live.has_kind(x, k)).collect() };
    assert_eq!(wants(BlobKind::Original), vec![pic.id.clone()]);
    assert!(!wants(BlobKind::Thumb).contains(&board.id));
    // The archive reads the board the other device made, and what it shows.
    let got = ok(&c, json!({"cmd": "board_get", "id": board.id}));
    assert_eq!(got["refs"].as_object().unwrap().values().next().unwrap(), &json!(pic.id));
    drop(b);
    ok(&c, json!({"cmd": "close"}));
}

/// `Session::set_link`: a link item holds the page's preview and no original,
/// shows as a link, groups with the same link written another way, and is logged like any edit of the person's.
#[test]
fn set_link_makes_a_link_item() {
    let t = Tmp::new("setlink");
    let c = ctl(&t);
    ok(&c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Links", "password": "password1"}));
    let s = c.session().unwrap();
    *s.fetcher.lock().unwrap() = std::sync::Arc::new(|_, _| Err("offline".into())); // no web in a test
    let item = |id: &str| ok(&c, json!({"cmd": "item", "id": id}));
    let (short, long) = ("https://youtu.be/dQw4w9WgXcQ", "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=30");

    // A new item.
    let a = "0000link0000".to_string(); // sorts before every random id: the representative
    let logged = s.store().log().len();
    assert!(s.set_link(&a, short, "A video", Some(&png(9, 64, 36))).unwrap());
    let v = item(&a);
    assert_eq!((v["name"].clone(), v["url"].clone(), v["ext"].clone()), (json!("A video"), json!(short), json!("url")), "{v}");
    assert_eq!((v["link"].clone(), v["file"].clone(), v["pending"].clone(), v["has_thumb"].clone()), (json!(true), json!(false), json!(false), json!(true)), "{v}");
    // The hash the page compares with the address' own ("a new preview is being fetched").
    assert_eq!(v["ch"], json!(gleanash_core::link::link_hash(short)), "{v}");
    assert_eq!((v["width"].clone(), v["height"].clone(), v["size"].clone()), (json!(64), json!(36), Value::Null), "{v}"); // size 0 is left out
    assert!(s.store().log().len() > logged, "the commit is in the own-edit log (invariant 4)");
    assert_eq!(s.verify_blob(&a, gleanash_sync::BlobKind::Thumb), Some(true));
    assert!(!s.store().has_blob(&a, BlobKind::Original) && s.missing_originals().is_empty());
    assert!(!s.live.has_kind(&a, BlobKind::Original) && s.live.has_kind(&a, BlobKind::Thumb));
    assert_eq!((s.backfill_hashes(10), s.fill_address_items()), (0, 0));
    let listed = ok(&c, json!({"cmd": "list", "query": {"view": "all", "filters": {"kind": "link"}}, "limit": 10}));
    assert_eq!(listed["items"].as_array().unwrap().len(), 1, "{listed}");
    // Dragged out, a link is an internet shortcut holding its address alone.
    let files = c.drag_files(std::slice::from_ref(&a)).unwrap();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].file_name().unwrap().to_string_lossy(), "A video.url");
    assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), format!("[InternetShortcut]\r\nURL={short}\r\n"));
    c.drag_done(std::slice::from_ref(&a), DragTarget::None);
    assert!(!files[0].exists(), "not dropped: gone at once");

    // An address-only item is filled; "" keeps its name, and it stays where it was put.
    ok(&c, json!({"cmd": "folder", "name": "Videos"}));
    let folder = s.library().folders[0].id.clone();
    let b = s.add_address(long, Some(&folder)).unwrap();
    assert_eq!((item(&b.id)["pending"].clone(), item(&b.id)["ext"].clone()), (json!(true), json!("url")));
    assert!(s.set_link(&b.id, long, "", None).unwrap());
    let v = item(&a);
    assert_eq!(v["members"].as_array().map(|m| m.len()), Some(2), "youtu.be/ID and watch?v=ID are one entry: {v}");
    assert_eq!(v["folders"], json!([folder]), "{v}");
    let other = s.item_of(&a).unwrap();
    assert!(other.link && !other.has_original());
    // 정리 needs no original: the record whose preview is here stays.
    assert_eq!(s.tidy(&a).unwrap(), 1);
    assert_eq!(item(&a)["members"].as_array().map_or(0, |m| m.len()), 0);

    // Its address changed: a new preview under a new key.
    let old = s.item_of(&a).unwrap().fk;
    assert!(s.set_link(&a, "https://example.com/post", "A post", Some(&png(3, 20, 10))).unwrap());
    let it = s.item_of(&a).unwrap();
    assert!(it.fk != old && it.link && it.url == "https://example.com/post" && it.name == "A post" && it.width == 20);
    assert_eq!(s.verify_blob(&a, gleanash_sync::BlobKind::Thumb), Some(true));

    // A record with a file takes none, and its preview is not touched; a deleted one stays deleted.
    let p = s.add_file(&png(4, 40, 30), "photo.png", None, long).unwrap();
    assert!(!s.set_link(&p.id, long, "x", Some(&png(5, 10, 10))).unwrap());
    assert!(s.item_of(&p.id).is_some_and(|i| !i.link && i.has_original() && i.fk == p.fk));
    assert_eq!(s.verify_blob(&p.id, gleanash_sync::BlobKind::Thumb), Some(true));
    ok(&c, json!({"cmd": "batch", "req": {"ids": [a], "action": "delete"}}));
    assert!(!s.set_link(&a, short, "again", None).unwrap());
    assert!(s.item_of(&a).is_none());
    ok(&c, json!({"cmd": "close"}));
}

/// `focus_original` (added for the web UI): the viewer tells which video is on
/// screen, or `null` (also: no `id`) when it closed or shows something else. It needs an open library, takes a string or
/// null, and answers `null` (also when no sync engine runs: there is nothing to tell). The id it hands to the engine
/// is the record `fetch_original` asks for.
#[test]
fn focus_original_command() {
    let t = Tmp::new("focus");
    let c = ctl(&t);
    assert_eq!(call(&c, json!({"cmd": "focus_original", "id": "abc"})).unwrap_err().code, "no_library");
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let p = t.0.join("clip.mp4");
    std::fs::write(&p, b"\0\0\0\x18ftypmp42 not really a video").unwrap();
    let id = ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string();
    assert_eq!(ok(&c, json!({"cmd": "focus_original", "id": id})), Value::Null);
    assert_eq!(ok(&c, json!({"cmd": "focus_original", "id": Value::Null})), Value::Null);
    assert_eq!(ok(&c, json!({"cmd": "focus_original"})), Value::Null, "no id = nothing on screen");
    assert_eq!(ok(&c, json!({"cmd": "focus_original", "id": "gone-entry"})), Value::Null, "an id that is not here is passed on as it is; the engine ignores what it does not want");
    assert_eq!(call(&c, json!({"cmd": "focus_original", "id": 3})).unwrap_err().code, "bad_request");
    // The record handed to the engine: the entry's own record here (one that holds the original), `None` for nothing.
    let s = c.session().unwrap();
    assert_eq!(s.focus_original(Some(&id)), Some(s.original_source(&id)));
    assert_eq!(s.focus_original(Some(&id)), Some(id.clone()));
    assert_eq!(s.focus_original(None), None);
    ok(&c, json!({"cmd": "close"}));
}

/// `video_track`: whether an original has a video track, which the viewer asks when
/// a video gives no picture. MP4 / QuickTime only: a file with sound only and anything else say false.
#[test]
fn video_track_command() {
    let t = Tmp::new("videotrack");
    let c = ctl(&t);
    assert_eq!(call(&c, json!({"cmd": "video_track", "id": "abc"})).unwrap_err().code, "no_library");
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let j: Value = serde_json::from_str(include_str!("../web/tests/fixtures/lhvc.json")).unwrap();
    for (i, case) in ["moov at the end", "audio only", "not an mp4"].into_iter().enumerate() {
        let case = j["cases"].as_array().unwrap().iter().find(|c| c["name"] == case).unwrap();
        let hex = case["hex"].as_str().unwrap();
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let p = t.0.join(format!("{i}.mp4"));
        std::fs::write(&p, bytes).unwrap();
        let id = ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string();
        let want = json!({"video": case["video"]});
        assert_eq!(ok(&c, json!({"cmd": "video_track", "id": id})), want, "{}", case["name"]);
        assert_eq!(ok(&c, json!({"cmd": "video_track", "id": id})), want, "remembered: {}", case["name"]);
    }
    assert_eq!(call(&c, json!({"cmd": "video_track", "id": "gone-entry"})).unwrap_err().code, "not_here");
    ok(&c, json!({"cmd": "close"}));
}

/// The relay field of the settings takes a relay link: its `m` is checked
/// against this library's keys, `r` goes on as the address; the settings carry the library's own relay link (the relay QR).
#[test]
fn settings_carry_the_relay_link_and_take_one() {
    let t = Tmp::new("relaylink");
    let c = ctl(&t);
    ok(&c, json!({"cmd": "create", "dir": t.0.join("lib"), "name": "Linked", "password": "password1"}));
    ok(&c, json!({"cmd": "set_settings", "web_origin": "https://go.example"}));
    let set = ok(&c, json!({"cmd": "settings"}));
    assert_eq!(set["relay_link"], Value::Null, "no relay, no link");
    let r1 = ok(&c, json!({"cmd": "set_settings", "relay": "wss://Relay-One.example.com/"}));
    let link1 = r1["relay_link"].as_str().unwrap().to_string();
    assert!(link1.starts_with("https://go.example/#r=relay-one.example.com&m="), "{link1}");
    let r2 = ok(&c, json!({"cmd": "set_settings", "relay": "wss://relay-two.example.com"}));
    assert_eq!(r2["relay"], "wss://relay-two.example.com");
    let link2 = r2["relay_link"].as_str().unwrap().to_string();
    assert_ne!(link1, link2);
    // Pasting the first link moves the field back to the first relay (through the usual cleaning).
    let back = ok(&c, json!({"cmd": "set_settings", "relay": format!("  {link1} ")}));
    assert_eq!(back["relay"], "wss://relay-one.example.com");
    assert_eq!(back["relay_link"], json!(link1));
    // A pairing link with `r` and `m` is read the same way.
    let pair = link2.replacen("/#", "/#j=K7QM2XPA9RTD&", 1);
    assert_eq!(ok(&c, json!({"cmd": "set_settings", "relay": pair}))["relay"], "wss://relay-two.example.com");
    // A wrong `m`, a link without one: refused as not this library's, and nothing changes.
    let tampered = format!("{}{}", &link1[..link1.len() - 1], if link1.ends_with('A') { "B" } else { "A" });
    for bad in [tampered.as_str(), "https://go.example/#r=relay-three.example.com", "https://go.example/#j=K7QM2XPA9RTD"] {
        let e = call(&c, json!({"cmd": "set_settings", "relay": bad})).unwrap_err();
        assert_eq!(e.code, "relay_check", "{bad}");
        assert!(e.message.contains("이 스크랩북의 링크가 아닙니다"), "{}", e.message);
        assert_eq!(ok(&c, json!({"cmd": "settings"}))["relay"], "wss://relay-two.example.com", "{bad}: unchanged");
    }
}

/// `open_url` takes web addresses only, http or https, as the page's `webUrl` does (it is the one command that starts
/// the browser with text from the page). (`open_path` starts nothing under test.)
#[test]
fn open_url_refuses_what_is_not_a_web_address() {
    let t = Tmp::new("openurl");
    let c = ctl(&t);
    for good in ["http://example.com/", "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=5", "https://ko.wikipedia.org/wiki/한글", "https://example.com/%EA%B0%80%20"] {
        call(&c, json!({"cmd": "open_url", "url": good})).unwrap_or_else(|e| panic!("{good}: {e:?}"));
    }
    // (the last one: the shell would put the variable's value into the address)
    let long = format!("https://example.com/{}", "a".repeat(2000));
    for bad in ["file:///C:/Windows/notepad.exe", r"C:\x.exe", r"\\host\share\x.exe", "javascript:alert(1)", "ms-settings:", "", " https://example.com/", "https://a b.example/", long.as_str(), "https://example.com/%PATH%"] {
        assert_eq!(call(&c, json!({"cmd": "open_url", "url": bad})).unwrap_err().code, "bad_request", "{bad}");
    }
}

/// `open_external` on an item that is only an address hands the shell a web address or nothing.
/// The address is a record field any device of the library can write. (`open_path` starts nothing under test.)
#[test]
fn open_external_of_an_address_item_takes_web_addresses_only() {
    let t = Tmp::new("openaddr");
    let c = ctl(&t);
    ok(&c, json!({"cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let open = |url: &str| {
        // A record as another device may have written it (storing trims, so no case begins or ends with a space).
        let id = ok(&c, json!({"cmd": "address", "url": url})).as_str().unwrap().to_string();
        let item = ok(&c, json!({"cmd": "item", "id": id}));
        assert_eq!((item["ext"].as_str(), item["url"].as_str()), (Some("url"), Some(url)), "{item}");
        call(&c, json!({"cmd": "open_external", "id": id}))
    };
    let long = |n: usize| format!("https://example.com/{}", "a".repeat(n - "https://example.com/".len()));
    for good in ["https://example.com", "http://example.com/a?b=1&c=%EA%B0%80%20d#e", "https://ko.wikipedia.org/wiki/한글", long(2000).as_str()] {
        open(good).unwrap_or_else(|e| panic!("{good}: {e:?}"));
    }
    let too_long = long(2001);
    let bad = [
        "file:///C:/x.exe",
        r"C:\x.exe",
        r"C:\Windows\System32\calc.exe",
        r"\\host\share\x.exe",
        r"\host\share\x.exe",
        "//host/share/x.exe",
        "javascript:alert(1)",
        "ms-settings:",
        "www.example.com",
        "https://example.com/a b",
        "https://example.com/a\nb",
        "https://example.com/a\u{3000}b",
        "https://example.com/%PATH%",
        "https://example.com/?x=%PATH%", // a variable every platform has (`%SystemRoot%` is Windows only)
        too_long.as_str(),
    ];
    for bad in bad {
        let e = open(bad).expect_err(bad);
        assert_eq!(e.message, "웹 주소가 아닙니다", "{bad}");
    }
}

// ---------------------------------------------------------------- an original still arriving

/// A picture of noise: its original is several 64 KiB segments long.
fn noise_png(seed: u32, w: u32, h: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    let img = image::RgbImage::from_fn(w, h, |_, _| {
        let mut px = [0u8; 3];
        for p in &mut px {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *p = x as u8;
        }
        image::Rgb(px)
    });
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

/// A downloader over the session's store with the same segment check the app
/// gives the sync engine, as the engine would drive it (`WriteBlob`).
fn downloader(a: &Arc<Session>) -> gleanash_sync::native::StoreHost {
    let mut h = gleanash_sync::native::StoreHost::new(a.store.clone());
    let me = Arc::downgrade(a);
    h.seg_check = Some(Arc::new(move |id: &str, kind: BlobKind| {
        let s = me.upgrade()?;
        let fk = s.item_of(id).map(|i| i.fk).filter(|k| !k.is_empty())?;
        crate::session::session_files::seg_feed(&fk, id, kind)
    }));
    h
}

/// A library `a` that knows an item of device `b` (its record, not its file); the
/// item's plaintext and its sealed original as `b` holds it.
fn remote_item(t: &Tmp, c: &Arc<Control>, ev: &Receiver<Event>, seed: u32) -> (Arc<Session>, String, Vec<u8>, Vec<u8>) {
    remote_file(t, c, ev, noise_png(seed, 360, 360), "noise.png")
}

/// [`remote_item`] for a file of these bytes.
fn remote_file(t: &Tmp, c: &Arc<Control>, ev: &Receiver<Event>, plain: Vec<u8>, name: &str) -> (Arc<Session>, String, Vec<u8>, Vec<u8>) {
    ok(c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Shared", "password": "password1"}));
    let a = c.session().unwrap();
    let offer = JoinOffer { lib: a.lib_id(), relay: String::new(), keys: a.store().keys().unwrap(), ..Default::default() };
    let b = Session::create_joined(&t.0.join("b"), &t.0.join("app-b"), &offer, "password1").unwrap();
    let x = b.add_file(&plain, name, None, "").unwrap();
    let sealed = {
        let n = b.store().blob_len(&x.id, BlobKind::Original).unwrap() as usize;
        b.store().read_blob(&x.id, BlobKind::Original, 0, n).unwrap()
    };
    let d = b.store().delta_for(&a.store().hello().v).unwrap();
    a.store().apply_delta(&d).unwrap();
    wait_event(ev, 10, |e| library_items(e).iter().any(|i| i["id"] == x.id.as_str()));
    drop(b);
    (a, x.id, plain, sealed)
}

#[test]
fn stream_reads_the_verified_front_of_an_original_that_is_arriving() {
    use gleanash_fileseal::{HEADER_LEN, TAG_LEN};
    let t = Tmp::new("part-stream");
    let c = ctl(&t);
    let ev = c.subscribe();
    let (a, id, plain, sealed) = remote_item(&t, &c, &ev, 1);
    let (seg, tt) = (1usize << gleanash_fileseal::SEG_LOG, (1usize << gleanash_fileseal::SEG_LOG) + TAG_LEN);
    assert!(plain.len() > 3 * seg, "several segments: {}", plain.len());
    let total = sealed.len() as u64;
    // Nothing arrives yet: not here, as before.
    assert_eq!(c.stream(&id, Which::Original, Some((0, Some(9)))).err().unwrap().code, "not_here");
    let mut h = downloader(&a);
    // Header and a bit: published, but not even the first segment is checked.
    h.write(&id, BlobKind::Original, 0, total, &sealed[..HEADER_LEN + 100]).unwrap();
    let e = c.stream(&id, Which::Original, Some((0, Some(9)))).err().unwrap();
    assert_eq!((e.code, e.generation.is_some()), ("not_yet", true), "{e:?}");
    let gen = e.generation.unwrap();
    // Two whole segments and part of a third: only the two checked ones read.
    let mut at = HEADER_LEN + 100;
    let upto = HEADER_LEN + 2 * tt + 1000;
    while at < upto {
        let to = (at + 4096).min(upto);
        h.write(&id, BlobKind::Original, at as u64, total, &sealed[at..to]).unwrap();
        at = to;
    }
    let ch = c.stream(&id, Which::Original, Some((5, Some(204)))).unwrap();
    assert_eq!((ch.start, ch.end, ch.total), (5, 205, plain.len() as u64));
    assert_eq!(ch.bytes(), &plain[5..205]);
    assert!(ch.partial());
    // A range reaching past the checked front is short, and still right.
    let ch = c.stream(&id, Which::Original, Some((2 * seg as u64 - 10, Some(2 * seg as u64 + 500)))).unwrap();
    assert_eq!((ch.start, ch.end), (2 * seg as u64 - 10, 2 * seg as u64));
    assert_eq!(ch.bytes(), &plain[2 * seg - 10..2 * seg]);
    // An open range from the start: the checked front only (never past it).
    let ch = c.stream(&id, Which::Original, Some((0, None))).unwrap();
    assert_eq!((ch.start, ch.end), (0, 2 * seg as u64));
    assert_eq!(ch.bytes(), &plain[..2 * seg]);
    // Beyond the front: not yet, with the generation; beyond the file: a range error; no whole file.
    let e = c.stream(&id, Which::Original, Some((2 * seg as u64, Some(2 * seg as u64 + 9)))).err().unwrap();
    assert_eq!((e.code, e.generation), ("not_yet", Some(gen)));
    let j = answer(&json!(7), Err(e.clone()));
    assert_eq!((j["code"].as_str(), j["generation"].as_u64()), (Some("not_yet"), Some(gen)));
    assert_eq!(c.stream(&id, Which::Original, Some((plain.len() as u64, None))).err().unwrap().code, "range");
    let e = c.stream(&id, Which::Original, None).err().unwrap();
    assert_eq!(e.code, "not_yet");
    // Never cached: opened originals are only held files.
    assert_eq!(c.cached_bytes(), 0);
    // The rest of the front arrives: the same range now reads.
    h.write(&id, BlobKind::Original, at as u64, total, &sealed[at..HEADER_LEN + 3 * tt + 1]).unwrap();
    let ch = c.stream(&id, Which::Original, Some((2 * seg as u64, Some(2 * seg as u64 + 9)))).unwrap();
    assert_eq!(ch.bytes(), &plain[2 * seg..2 * seg + 10]);
    // A blob taken now fails with a new generation once the download is dropped...
    let held = c.blob(&id, Which::Original).unwrap();
    assert!(held.is_partial());
    h.abort(&id, BlobKind::Original);
    let e = held.range(0, Some(9)).err().unwrap();
    assert_eq!(e.code, "part_changed");
    assert_ne!(e.generation, Some(gen));
    assert_eq!(c.stream(&id, Which::Original, Some((0, Some(9)))).err().unwrap().code, "not_here", "nothing arrives any more");
    // ...and the download starts over and completes: the placed file answers.
    let mut at = 0;
    while at < sealed.len() {
        let to = (at + 50_000).min(sealed.len());
        h.write(&id, BlobKind::Original, at as u64, total, &sealed[at..to]).unwrap();
        at = to;
    }
    let held = c.blob(&id, Which::Original).unwrap();
    assert!(held.is_partial());
    // The last segment (and the tail of the file) is never read from the part.
    let e = c.stream(&id, Which::Original, Some((plain.len() as u64 - 5, None))).err().unwrap();
    assert_eq!(e.code, "not_yet");
    h.finish(&id, BlobKind::Original, total, None).unwrap();
    assert_eq!(held.range(0, Some(9)).err().unwrap().code, "part_changed");
    assert!(a.store().has_blob(&id, BlobKind::Original));
    let ch = c.stream(&id, Which::Original, Some((plain.len() as u64 - 5, None))).unwrap();
    assert_eq!(ch.bytes(), &plain[plain.len() - 5..]);
    assert!(!c.blob(&id, Which::Original).unwrap().is_partial());
    assert_eq!(c.stream(&id, Which::Original, None).unwrap().bytes(), &plain[..]);
    ok(&c, json!({"cmd": "close"}));
}

#[test]
fn a_damaged_segment_in_an_arriving_original_stays_not_yet_and_nothing_is_put_aside() {
    use gleanash_fileseal::{HEADER_LEN, TAG_LEN};
    let t = Tmp::new("part-bad");
    let c = ctl(&t);
    let ev = c.subscribe();
    let (a, id, plain, mut sealed) = remote_item(&t, &c, &ev, 2);
    let (seg, tt) = (1usize << gleanash_fileseal::SEG_LOG, (1usize << gleanash_fileseal::SEG_LOG) + TAG_LEN);
    let total = sealed.len() as u64;
    sealed[HEADER_LEN + tt + 5] ^= 0x40; // inside segment 1
    let mut h = downloader(&a);
    let mut at = 0;
    while at < sealed.len() {
        let to = (at + 7000).min(sealed.len());
        h.write(&id, BlobKind::Original, at as u64, total, &sealed[at..to]).unwrap();
        at = to;
    }
    // Segment 0 reads; nothing of the damaged segment or what follows it.
    let ch = c.stream(&id, Which::Original, Some((0, Some(seg as u64 + 99)))).unwrap();
    assert_eq!((ch.start, ch.end), (0, seg as u64), "short: up to the damaged segment");
    assert_eq!(ch.bytes(), &plain[..seg]);
    for start in [seg as u64, seg as u64 + 7, 2 * seg as u64, plain.len() as u64 - 1] {
        let e = c.stream(&id, Which::Original, Some((start, Some(start + 3)))).err().unwrap();
        assert_eq!(e.code, "not_yet", "from {start}");
    }
    // The whole file does not open: the download is dropped (as the engine does on `Bad`),
    // not quarantined or healed from the reader's side.
    let part = a.store().part_pub(&id).unwrap();
    assert_eq!(part.state().readable, (HEADER_LEN + tt) as u64);
    assert!(!a.store().has_blob(&id, BlobKind::Original));
    let me = Arc::downgrade(&a);
    let verify: gleanash_sync::native::Verifier = Arc::new(move |id, kind, src| {
        let fk = me.upgrade().and_then(|s| s.item_of(id)).map(|i| i.fk).unwrap_or_default();
        let good = crate::session::session_files::verify_src(&fk, id, kind, src);
        (if good { gleanash_sync::Verdict::Good } else { gleanash_sync::Verdict::Bad }, String::new())
    });
    let (v, _) = h.finish(&id, BlobKind::Original, total, Some(&verify)).unwrap();
    assert_eq!(v, gleanash_sync::Verdict::Bad);
    assert!(!a.store().has_blob(&id, BlobKind::Original));
    assert_eq!(c.stream(&id, Which::Original, Some((0, Some(9)))).err().unwrap().code, "not_here");
    ok(&c, json!({"cmd": "close"}));
}

/// B'2: a range beyond the verified front is asked for, kept in
/// memory under the playback's tag, read through the segment opener, and dropped with the viewer.
#[test]
fn a_range_past_the_front_is_asked_for_held_in_memory_and_read_authenticated() {
    use gleanash_fileseal::{Geometry, HEADER_LEN, SEG_LOG, TAG_LEN};
    use gleanash_store::{range_window, RangeClaim};
    let t = Tmp::new("part-range");
    let c = ctl(&t);
    let ev = c.subscribe();
    let (a, id, plain, sealed) = remote_item(&t, &c, &ev, 3);
    let (seg, tt) = (1u64 << SEG_LOG, (1u64 << SEG_LOG) + TAG_LEN as u64);
    let total = sealed.len() as u64;
    let g = Geometry::of_sealed(SEG_LOG, total).unwrap();
    assert!(g.segments >= 5, "{g:?}");
    let mut h = downloader(&a);
    // The front: the header, one checked segment and a byte (the download goes on slowly).
    h.write(&id, BlobKind::Original, 0, total, &sealed[..HEADER_LEN + tt as usize + 1]).unwrap();
    let share = a.store().part_pub(&id).unwrap();
    // The file is small: the end is "near" the front and is not asked for ahead (the download is about to bring it).
    let tail = plain.len() as u64 - 50;
    assert_eq!(c.blob_tagged(&id, Which::Original, Some("near")).unwrap().range(tail, None).err().unwrap().code, "not_yet");
    assert_eq!(share.range_stats().slots, 0);
    share.set_range_near(0);
    // The player asks for the end of the file (a `moov` box there): not yet, and the range is asked
    // for (there is no sync engine in this test: it fails as "offline", which stays and is not asked again).
    let tag = Some("p1");
    let (off, len) = range_window(total, SEG_LOG, g.segment_offset(tail / seg)).unwrap();
    let blob = c.blob_tagged(&id, Which::Original, tag).unwrap();
    assert_eq!(blob.range(tail, None).err().unwrap().code, "not_yet");
    let st = share.range_stats();
    assert_eq!((st.slots, st.asked, st.failed.as_deref()), (1, len, Some("offline")), "one window from the segment holding `tail`: {st:?}");
    for _ in 0..3 {
        assert_eq!(blob.range(tail, None).err().unwrap().code, "not_yet");
    }
    assert_eq!(share.range_stats().slots, 1, "asked once");
    // The viewer closes: the failure is forgotten with the playback. Now play the sync engine's part:
    // the window from the segment holding `tail` arrives in pieces.
    c.release_ranges(Some(&["p1".to_string()]));
    assert_eq!(share.range_stats().slots, 0);
    assert_eq!(share.range_claim(tag, off, len), RangeClaim::Ask { off, len });
    let first_end = off + g.segment_plain_len(tail / seg) + TAG_LEN as u64;
    let mut at = off as usize;
    while at < (off + len) as usize {
        let to = (at + 7000).min((off + len) as usize);
        // Not all of the segment holding `tail` here yet: still not readable.
        if (at as u64) < first_end {
            assert_eq!(blob.range(tail, None).err().unwrap().code, "not_yet", "at {at}");
        }
        assert!(share.range_put(at as u64, &sealed[at..to]));
        at = to;
    }
    let ch = blob.range(tail, None).unwrap();
    assert_eq!((ch.start, ch.end, ch.total), (tail, plain.len() as u64, plain.len() as u64));
    assert_eq!(ch.bytes(), &plain[tail as usize..], "the last segment, from memory, authenticated as the last");
    assert_eq!(blob.range(tail - 3000, Some(tail - 3000 + 9)).unwrap().bytes(), &plain[tail as usize - 3000..tail as usize - 2990]);
    // The front is read from the part as before; a gap between is not yet, and the gap is asked for
    // only up to the range held (no overlap with what is asked already).
    assert_eq!(blob.range(0, Some(9)).unwrap().bytes(), &plain[..10]);
    assert_eq!(blob.range(2 * seg, Some(2 * seg + 9)).err().unwrap().code, "not_yet");
    // Another playback sees none of it.
    let other = c.blob_tagged(&id, Which::Original, Some("p2")).unwrap();
    assert_eq!(other.range(tail, None).err().unwrap().code, "not_yet");
    // The viewer closes: dropped, and the same range waits again.
    c.release_ranges(Some(&["p1".to_string()]));
    assert_eq!(blob.range(tail, None).err().unwrap().code, "not_yet");
    // A range that does not open is never played: thrown away, nothing put aside, nothing asked again.
    c.release_ranges(None);
    assert_eq!(share.range_claim(tag, off, len), RangeClaim::Ask { off, len });
    let mut bad = sealed[off as usize..(off + len) as usize].to_vec();
    let last = bad.len() - 1; // the tag of the last segment
    bad[last] ^= 0x01;
    assert!(share.range_put(off, &bad));
    assert_eq!(blob.range(tail, None).err().unwrap().code, "not_yet", "no plaintext of a segment that did not open");
    assert_eq!(share.range_stats().slots, 0, "its bytes are gone");
    assert_eq!(share.range_stats().failed.as_deref(), Some("unauthentic"));
    assert!(a.store().part_pub(&id).is_some(), "the download goes on");
    assert!(!a.store().has_blob(&id, BlobKind::Original) && a.store().blob_len(&id, BlobKind::Original).is_none(), "nothing quarantined or healed");
    assert_eq!(blob.range(tail, None).err().unwrap().code, "not_yet");
    assert_eq!(share.range_stats().slots, 0, "not asked again");
    // The download ends (the original is placed): ranges are released with it and the placed file answers.
    c.release_ranges(None);
    assert_eq!(share.range_claim(tag, off, len), RangeClaim::Ask { off, len });
    assert!(share.range_put(off, &sealed[off as usize..off as usize + 100]));
    let mut at = HEADER_LEN + tt as usize + 1;
    while at < sealed.len() {
        let to = (at + 50_000).min(sealed.len());
        h.write(&id, BlobKind::Original, at as u64, total, &sealed[at..to]).unwrap();
        at = to;
    }
    h.finish(&id, BlobKind::Original, total, None).unwrap();
    assert_eq!(share.range_stats().slots, 0, "released when the download ended");
    assert!(a.store().has_blob(&id, BlobKind::Original));
    assert_eq!(c.stream(&id, Which::Original, Some((tail, None))).unwrap().bytes(), &plain[tail as usize..]);
    ok(&c, json!({"cmd": "close"}));
}

/// An MP4 of `media` bytes of media data with an MV-HEVC `lhvC` box in its `moov` (the shared case's, padded
/// to at least `pad` bytes), in front or at the end. The bytes, the offset of the box type and of the `moov`.
fn mv_hevc_file(moov_first: bool, media: usize, pad: usize) -> (Vec<u8>, u64, usize) {
    let j: Value = serde_json::from_str(include_str!("../web/tests/fixtures/lhvc.json")).unwrap();
    let case = j["cases"].as_array().unwrap().iter().find(|c| c["name"] == "moov at the end").unwrap();
    let hex = case["hex"].as_str().unwrap();
    let f: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let moov_at = f.windows(4).rposition(|w| w == b"moov").unwrap() - 4;
    let in_moov = case["offsets"][0].as_u64().unwrap() as usize - moov_at;
    let bx = |ty: &[u8], payload: &[u8]| [&((payload.len() + 8) as u32).to_be_bytes()[..], ty, payload].concat();
    let moov = bx(b"moov", &[&f[moov_at + 8..], &bx(b"free", &vec![0; pad])].concat());
    // Noise: sealed, it stays that long.
    let mut x = 0x2545_f491u32;
    let mdat = bx(b"mdat", &(0..media).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x as u8 }).collect::<Vec<u8>>());
    let ftyp = f[..u32::from_be_bytes([f[0], f[1], f[2], f[3]]) as usize].to_vec();
    let at = ftyp.len() + if moov_first { 0 } else { mdat.len() };
    let out = if moov_first { [ftyp, moov, mdat].concat() } else { [ftyp, mdat, moov].concat() };
    (out, (at + in_moov) as u64, at)
}

/// The `lhvC` of an original that is arriving is looked for when the answered
/// bytes overlap its `moov`; while the `moov` does not read whole the answer waits and nothing is remembered.
#[test]
fn the_lhvc_box_of_an_arriving_original_is_found_when_its_moov_reads() {
    use gleanash_fileseal::{Geometry, HEADER_LEN, SEG_LOG, TAG_LEN};
    let (seg, tt) = (1usize << SEG_LOG, (1usize << SEG_LOG) + TAG_LEN);
    // `moov` in front, longer than a segment: the box is in the first, the rest of the `moov` is not.
    let t = Tmp::new("part-lhvc-front");
    let c = ctl(&t);
    let ev = c.subscribe();
    let (plain, p, _) = mv_hevc_file(true, 4 * seg, seg);
    let (a, id, plain, sealed) = remote_file(&t, &c, &ev, plain, "mv.mp4");
    let total = sealed.len() as u64;
    let mut h = downloader(&a);
    let upto = HEADER_LEN + tt + 1;
    h.write(&id, BlobKind::Original, 0, total, &sealed[..upto]).unwrap();
    let blob = c.blob(&id, Which::Original).unwrap();
    let chunk = blob.range(0, None).unwrap();
    assert_eq!(chunk.end, seg as u64);
    assert!(p + 4 < chunk.end, "the box is in these bytes: they must not be handed out as they are");
    assert_eq!(c.lhvc_patches(&blob, &chunk).err().unwrap().code, "not_yet");
    h.write(&id, BlobKind::Original, upto as u64, total, &sealed[upto..HEADER_LEN + 3 * tt + 1]).unwrap();
    assert_eq!(*c.lhvc_patches(&blob, &chunk).unwrap(), vec![p]);
    ok(&c, json!({"cmd": "close"}));
    assert!(lock(&c.blobs).lhvc.is_empty(), "forgotten with the library");

    // `moov` at the end: the first bytes have nothing to hide and nothing is asked of the end for them.
    let t = Tmp::new("part-lhvc-back");
    let c = ctl(&t);
    let ev = c.subscribe();
    let (plain, p, moov) = mv_hevc_file(false, 6 * seg, 0);
    let (a, id, plain, sealed) = remote_file(&t, &c, &ev, plain, "mv.mp4");
    let total = sealed.len() as u64;
    let g = Geometry::of_sealed(SEG_LOG, total).unwrap();
    let mut h = downloader(&a);
    h.write(&id, BlobKind::Original, 0, total, &sealed[..HEADER_LEN + tt + 1]).unwrap();
    let share = a.store().part_pub(&id).unwrap();
    share.set_range_near(0);
    let blob = c.blob_tagged(&id, Which::Original, Some("p1")).unwrap();
    let chunk = blob.range(0, None).unwrap();
    assert!(c.lhvc_patches(&blob, &chunk).unwrap().is_empty());
    assert_eq!(share.range_stats().slots, 0);
    assert!(lock(&c.blobs).lhvc.is_empty(), "not an answer for the file");
    // The end arrives as a range asked for by the player: found there, and remembered.
    let (off, len) = gleanash_store::range_window(total, SEG_LOG, g.segment_offset((moov / seg) as u64)).unwrap();
    assert_eq!(blob.range(moov as u64, None).err().unwrap().code, "not_yet");
    c.release_ranges(None);
    share.range_claim(Some("p1"), off, len);
    assert!(share.range_put(off, &sealed[off as usize..(off + len) as usize]));
    let chunk = blob.range(moov as u64, None).unwrap();
    let patches = c.lhvc_patches(&blob, &chunk).unwrap();
    assert_eq!(*patches, vec![p]);
    let mut body = chunk.bytes().to_vec();
    crate::moov::mask(&mut body, chunk.start, &patches);
    let at = (p - chunk.start) as usize;
    assert_eq!((&chunk.bytes()[at..at + 4], &body[at..at + 4]), (&b"lhvC"[..], &b"free"[..]));
    assert_eq!(lock(&c.blobs).lhvc.len(), 1);
    // The download ends: the item's blob arrived, what was read is dropped and read again from the file.
    let mut at = HEADER_LEN + tt + 1;
    while at < sealed.len() {
        let to = (at + 50_000).min(sealed.len());
        h.write(&id, BlobKind::Original, at as u64, total, &sealed[at..to]).unwrap();
        at = to;
    }
    h.finish(&id, BlobKind::Original, total, None).unwrap();
    let blob = c.blob(&id, Which::Original).unwrap();
    assert!(!blob.is_partial());
    assert_eq!(*c.lhvc_patches(&blob, &blob.range(0, None).unwrap()).unwrap(), vec![p]);
    assert_eq!(blob.range(0, None).unwrap().bytes(), &plain[..plain.len().min(MAX_CHUNK as usize)], "the file is not touched");
    ok(&c, json!({"cmd": "close"}));
}

/// A5 diagnostic: `moov_survey` counts the videos of the library by where their `moov` box is
/// and says nothing that names an item.
#[test]
fn moov_survey_counts_by_moov_position() {
    fn bx(ty: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(ty);
        v.extend_from_slice(payload);
        v
    }
    // `media` bytes of data and a moov, in the given order.
    let video = |moov_first: bool, media: usize| {
        let (moov, mdat) = (bx(b"moov", &vec![7u8; 3000]), bx(b"mdat", &vec![9u8; media]));
        let mut f = bx(b"ftyp", b"isom\0\0\x02\0isomiso2mp41");
        f.extend(if moov_first { [moov, mdat].concat() } else { [mdat, moov].concat() });
        f
    };
    let t = Tmp::new("moov");
    let c = ctl(&t);
    ok(&c, json!({"cmd": "create", "dir": t.0.join("lib"), "name": "Videos", "password": "password1"}));
    // Two moov-last videos (one large enough that its moov is past the first window), one moov-first,
    // a picture and a file called .mp4 that is not one.
    for (name, bytes) in [("front-secret.mp4", video(true, 4000)), ("end-secret.mov", video(false, 4000)), ("big-end-secret.mp4", video(false, 300_000)), ("fake-secret.mp4", vec![0xAB; 5000]), ("pic.png", png(5, 40, 40))] {
        let p = t.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        ok(&c, json!({"cmd": "add", "path": p}));
    }
    let r = ok(&c, json!({"cmd": "moov_survey"}));
    assert_eq!((r["candidates"].clone(), r["front"].clone(), r["back"].clone(), r["not_mp4"].clone(), r["not_here"].clone()), (json!(4), json!(1), json!(2), json!(1), json!(0)), "{r}");
    assert_eq!(r["back_ratio"], json!(0.667));
    assert_eq!(r["by_size"][0]["back"], json!(2), "{r}");
    // Not the files: the head of each and one skip, never the 300 kB whole.
    assert!(r["max_read_bytes"].as_u64().unwrap() < 70_000, "{r}");
    // Counts only: nothing in the answer carries a name.
    assert!(!r.to_string().contains("secret"), "{r}");
    ok(&c, json!({"cmd": "close"}));
}

// ---------------------------------------------------------------- the decrypted temp copies' triggers
// When the copies of originals go. The temp folder, the clock and the
// "another app has it open" probe belong to the test; the timer thread is off (`plain_tick` is called by hand)
// unless a test wants the real one.

use crate::plaincopies::Source;
use std::collections::HashSet;
use std::sync::atomic::AtomicU64;

struct PlainFx {
    now: Arc<AtomicU64>,
    open: Arc<Mutex<HashSet<PathBuf>>>,
    pc: Arc<PlainCopies>,
}

impl Drop for PlainFx {
    fn drop(&mut self) {
        // Read-only copies would keep the test folder from going.
        self.open.lock().unwrap().clear();
        self.pc.clear_all();
    }
}

const T0: u64 = 1_000_000;
const MIN: u64 = 60_000;

/// The copies of `t`'s app folder: in `t`'s own temp folder, with a clock that only the test moves (`real`: the real clock).
fn plain_fx(t: &Tmp, real: bool) -> PlainFx {
    let (app, temp) = (t.0.join("app"), t.0.join("plain-temp"));
    std::fs::create_dir_all(&temp).unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    let open: Arc<Mutex<HashSet<PathBuf>>> = Default::default();
    let (n, o) = (now.clone(), open.clone());
    let mut pc = PlainCopies::new(&app, &temp).with_in_use(move |p| o.lock().unwrap().contains(p)).with_legacy(vec![]);
    if !real {
        pc = pc.with_clock(move || n.load(Ordering::SeqCst));
    }
    PlainFx { now, open, pc: PlainCopies::register(&app, pc) }
}

/// A dispatcher on the copies of `plain_fx`, its timer thread off.
fn plain_ctl(t: &Tmp) -> (Arc<Control>, PlainFx) {
    let fx = plain_fx(t, false);
    let c = ctl(t);
    c.set_plain_timing(PlainTiming { tick_ms: 0, ..Default::default() });
    (c, fx)
}

/// A new library of `n` pictures; their ids.
fn plain_library(c: &Control, t: &Tmp, n: usize) -> Vec<String> {
    ok(c, json!({"cmd": "create", "dir": t.0.join("lib"), "name": "Plain", "password": "password1"}));
    (0..n)
        .map(|i| {
            let p = t.0.join(format!("p{i}.png"));
            std::fs::write(&p, png(40 * i as u8 + 5, 60 + i as u32, 50)).unwrap();
            ok(c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string()
        })
        .collect()
}

fn plain_paths(fx: &PlainFx, item: &str) -> Vec<PathBuf> {
    fx.pc.list().into_iter().filter(|c| c.item == item).map(|c| c.path).collect()
}

fn wait_until(secs: u64, what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "not within {secs} s: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn copies_go_when_the_library_closes_and_the_list_shows_no_path() {
    let t = Tmp::new("plain-close");
    let (c, fx) = plain_ctl(&t);
    let ev = c.subscribe();
    let ids = plain_library(&c, &t, 2);
    ok(&c, json!({"cmd": "open_external", "id": ids[0]}));
    assert_eq!(c.prepare_drag(&[ids[1].clone()]).unwrap(), 1);
    // The prepared drag is not counted: the person did not open, copy or drop anything of it.
    wait_event(&ev, 5, |e| matches!(e, Event::PlainCopies { n: 1, pending: 0, foreign: 0 }));
    let paths: Vec<PathBuf> = fx.pc.list().into_iter().map(|c| c.path).collect();
    assert!(paths.len() == 2 && paths.iter().all(|p| p.is_file()));
    // The list: item, name, purpose, times; never a path.
    let l = ok(&c, json!({"cmd": "plain_copies"}));
    assert_eq!((l["n"].clone(), l["pending"].clone(), l["foreign"].clone()), (json!(1), json!(0), json!(0)), "{l}");
    let row = |item: &str| l["copies"].as_array().unwrap().iter().find(|r| r["item"] == item).unwrap().clone();
    let (open, drag) = (row(&ids[0]), row(&ids[1]));
    assert_eq!((open["purpose"].clone(), drag["purpose"].clone()), (json!("open"), json!("drag")));
    assert_eq!((open["prepared"].clone(), drag["prepared"].clone()), (json!(false), json!(true)));
    assert_eq!(open["name"], "p0.png");
    assert_eq!(open["expires"], json!(T0 + 15 * MIN), "unused for 15 minutes: {open}");
    let text = l.to_string();
    assert!(!text.contains("gleanash-plain") && !text.contains("plain-temp") && !text.contains("\"path\""), "no path in {text}");
    ok(&c, json!({"cmd": "close"}));
    assert!(paths.iter().all(|p| !p.exists()), "nothing stays decrypted once the library is closed");
    assert!(fx.pc.list().is_empty());
    wait_event(&ev, 5, |e| matches!(e, Event::PlainCopies { n: 0, .. }));
    assert_eq!(ok(&c, json!({"cmd": "plain_copies"}))["copies"], json!([]));
}

#[test]
fn a_copy_made_ahead_of_a_drag_is_counted_only_once_it_was_dropped() {
    let t = Tmp::new("plain-uncounted");
    let (c, fx) = plain_ctl(&t);
    let ev = c.subscribe();
    let ids = plain_library(&c, &t, 3);
    let pick = |i: usize| vec![ids[i].clone()];
    // Pointer down on a picture: the file exists, the person is told of nothing (n 0), and "clear all" still takes it.
    c.prepare_drag(&pick(0)).unwrap();
    let l = ok(&c, json!({"cmd": "plain_copies"}));
    assert_eq!((l["n"].clone(), l["copies"][0]["prepared"].clone()), (json!(0), json!(true)), "{l}");
    assert_eq!(plain_paths(&fx, &ids[0]).len(), 1);
    // The drag starts: still not counted while it runs (it may end nowhere)...
    c.drag_files(&pick(0)).unwrap();
    assert_eq!(ok(&c, json!({"cmd": "plain_copies"}))["n"], json!(0));
    // ...and ends in a drop: now it counts, and the event says so.
    c.drag_done(&pick(0), DragTarget::Shell);
    wait_event(&ev, 5, |e| matches!(e, Event::PlainCopies { n: 1, .. }));
    let l = ok(&c, json!({"cmd": "plain_copies"}));
    assert_eq!((l["n"].clone(), l["copies"][0]["prepared"].clone()), (json!(1), json!(false)), "{l}");
    // A drag that ends nowhere never counted, and its copy is gone.
    c.prepare_drag(&pick(1)).unwrap();
    c.drag_files(&pick(1)).unwrap();
    c.drag_done(&pick(1), DragTarget::None);
    assert!(plain_paths(&fx, &ids[1]).is_empty());
    assert_eq!(ok(&c, json!({"cmd": "plain_copies"}))["n"], json!(1));
    // A prepared one that nothing follows goes after the grace time without ever having been counted.
    c.prepare_drag(&pick(2)).unwrap();
    fx.now.store(T0 + 30_000, Ordering::SeqCst);
    c.plain_tick();
    assert!(plain_paths(&fx, &ids[2]).is_empty());
    // "Clear all" removes a prepared copy too.
    c.prepare_drag(&pick(2)).unwrap();
    let r = ok(&c, json!({"cmd": "plain_copies_clear"}));
    assert_eq!(r["deleted"], json!(2), "{r}");
    assert!(fx.pc.list().is_empty());
}

#[test]
fn locking_a_folder_again_removes_its_copies_at_once() {
    let t = Tmp::new("plain-relock");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 2);
    let f = ok(&c, json!({"cmd": "folder", "name": "Secret"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [ids[0]], "edit": {"add_folders": [f]}}));
    ok(&c, json!({"cmd": "lock", "folder": f, "pw": "folderpw1"}));
    for id in &ids {
        ok(&c, json!({"cmd": "open_external", "id": id}));
    }
    assert_eq!(fx.pc.list().iter().find(|c| c.item == ids[0]).unwrap().vault.as_deref(), Some(f.as_str()), "the ledger knows the locked folder");
    let (secret, other) = (plain_paths(&fx, &ids[0]), plain_paths(&fx, &ids[1]));
    // A viewer has the secret one open: it stays, and the answer says so.
    fx.open.lock().unwrap().insert(secret[0].clone());
    let r = ok(&c, json!({"cmd": "relock", "folder": f}));
    assert_eq!((r["plain_left"].clone(), r["plain_foreign"].clone()), (json!(1), json!(0)), "{r}");
    assert!(secret[0].exists() && other[0].exists());
    assert!(fx.pc.list().iter().any(|c| c.item == ids[0] && c.pending));
    // The viewer closes: the timer removes it. The other folder's item is not part of it.
    fx.open.lock().unwrap().clear();
    c.plain_tick();
    assert!(!secret[0].exists() && other[0].exists());
    // Unlocked again, opened, locked again: gone with the call.
    ok(&c, json!({"cmd": "unlock", "folder": f, "pw": "folderpw1"}));
    ok(&c, json!({"cmd": "open_external", "id": ids[0]}));
    let again = plain_paths(&fx, &ids[0]);
    assert_eq!(again.len(), 1);
    let r = ok(&c, json!({"cmd": "relock", "folder": f}));
    assert_eq!(r["plain_left"], json!(0));
    assert!(!again[0].exists() && other[0].exists());
}

#[test]
fn trash_and_delete_remove_every_copy_of_the_item() {
    let t = Tmp::new("plain-trash");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 3);
    for id in &ids[..2] {
        ok(&c, json!({"cmd": "open_external", "id": id}));
    }
    c.drag_files(&[ids[0].clone()]).unwrap();
    let c2 = fx.pc.create(&c.session().unwrap(), &c.items_of(&[ids[2].clone()])[0], Purpose::Copy, &|_| {}).unwrap();
    assert_eq!(plain_paths(&fx, &ids[0]).len(), 2, "an open and a drag copy");
    let gone = plain_paths(&fx, &ids[0]);
    // Into the trash: all copies of that item (every purpose), no other item's.
    ok(&c, json!({"cmd": "edit", "ids": [ids[0]], "edit": {"trash": true}}));
    wait_until(5, "the trashed item's copies go", || plain_paths(&fx, &ids[0]).is_empty());
    assert!(gone.iter().all(|p| !p.exists()));
    assert_eq!(plain_paths(&fx, &ids[1]).len(), 1);
    // Deleted for good: the same.
    ok(&c, json!({"cmd": "edit", "ids": [ids[2]], "edit": {"trash": true}}));
    wait_until(5, "a clipboard copy goes with its item too", || !c2.exists());
    ok(&c, json!({"cmd": "batch", "req": {"ids": [ids[1]], "action": "delete"}}));
    wait_until(5, "the deleted item's copy goes", || plain_paths(&fx, &ids[1]).is_empty());
    assert!(fx.pc.list().is_empty());
}

#[test]
fn an_entry_merged_away_or_removed_takes_its_copies_along() {
    let t = Tmp::new("plain-merge");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 3);
    for id in &ids {
        ok(&c, json!({"cmd": "open_external", "id": id}));
    }
    // An update that names an entry as removed, and one that is shown under another id now.
    let up = |removed: Vec<String>, replaced: Vec<(String, String)>| crate::session::Update { removed, replaced, ..Default::default() };
    c.plain_items_gone(&up(vec![ids[0].clone()], vec![]));
    assert!(plain_paths(&fx, &ids[0]).is_empty() && plain_paths(&fx, &ids[1]).len() == 1);
    c.plain_items_gone(&up(vec![], vec![(ids[1].clone(), ids[2].clone())]));
    assert!(plain_paths(&fx, &ids[1]).is_empty(), "the old id of a merged entry");
    assert_eq!(plain_paths(&fx, &ids[2]).len(), 1, "the entry it is shown as now stays");
}

#[test]
fn unused_copies_go_after_fifteen_minutes_and_a_copy_in_use_stays() {
    let t = Tmp::new("plain-idle");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 3);
    let s = c.session().unwrap();
    ok(&c, json!({"cmd": "open_external", "id": ids[0]}));
    c.drag_files(&[ids[1].clone()]).unwrap();
    let clip = fx.pc.create(&s, &c.items_of(&[ids[2].clone()])[0], Purpose::Copy, &|_| {}).unwrap();
    let (p0, p1) = (plain_paths(&fx, &ids[0])[0].clone(), plain_paths(&fx, &ids[1])[0].clone());
    // 14 minutes: nothing yet.
    fx.now.store(T0 + 14 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(p0.exists() && p1.exists() && clip.exists());
    // A player holds the first one; at 28 minutes the unused drag copy is gone, the open one is "used" at 28.
    fx.open.lock().unwrap().insert(p0.clone());
    fx.now.store(T0 + 28 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(p0.exists() && !p1.exists(), "in use stays, unused goes");
    assert_eq!(fx.pc.list().iter().find(|c| c.path == p0).unwrap().used, T0 + 28 * MIN, "the time it was last seen in use");
    // The player lets go: 15 minutes from the last time it was seen.
    fx.open.lock().unwrap().clear();
    fx.now.store(T0 + 42 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(p0.exists());
    fx.now.store(T0 + 43 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!p0.exists());
    // A clipboard copy has no such rule (its trigger is the clipboard changing, below): two hours later it is still there...
    fx.now.store(T0 + 120 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(clip.exists());
    assert_eq!(ok(&c, json!({"cmd": "plain_copies"}))["copies"][0]["expires"], Value::Null);
    // ...closing the window leaves it (the clipboard may be pasted from after that)...
    let r = c.window_closed();
    assert_eq!((r.deleted, r.deferred), (0, 0));
    assert!(clip.exists());
    // ...and the library's end takes it.
    ok(&c, json!({"cmd": "close"}));
    assert!(!clip.exists());
}

/// macOS: the real "is it open" probe says "unknown", so the idle rule is
/// the only one: a copy a player holds goes 15 minutes after its last use like any other, and is never kept "in use"
/// or put off. (The test above injects a probe, which is what Windows's share-mode check gives.)
#[cfg(target_os = "macos")]
#[test]
fn on_the_mac_unused_copies_go_after_fifteen_minutes_whether_or_not_a_player_holds_them() {
    let t = Tmp::new("plain-idle-mac");
    let (app, temp) = (t.0.join("app"), t.0.join("plain-temp"));
    std::fs::create_dir_all(&temp).unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    let n = now.clone();
    let pc = PlainCopies::register(&app, PlainCopies::new(&app, &temp).with_clock(move || n.load(Ordering::SeqCst)).with_legacy(vec![]));
    let fx = PlainFx { now, open: Default::default(), pc };
    let c = ctl(&t);
    c.set_plain_timing(PlainTiming { tick_ms: 0, ..Default::default() });
    let ids = plain_library(&c, &t, 2);
    ok(&c, json!({"cmd": "open_external", "id": ids[0]}));
    c.drag_files(&[ids[1].clone()]).unwrap();
    let (p0, p1) = (plain_paths(&fx, &ids[0])[0].clone(), plain_paths(&fx, &ids[1])[0].clone());
    let held = std::fs::File::open(&p0).unwrap();
    fx.now.store(T0 + 14 * MIN + 59_999, Ordering::SeqCst);
    let r = c.plain_tick();
    assert_eq!((r.deleted, r.deferred), (0, 0));
    assert!(p0.exists() && p1.exists());
    // The player's hold is not seen, so it does not renew the time: at 15 minutes both go, none is "put off".
    fx.now.store(T0 + 15 * MIN, Ordering::SeqCst);
    let r = c.plain_tick();
    assert_eq!((r.deleted, r.deferred), (2, 0));
    assert!(!p0.exists() && !p1.exists());
    assert!(fx.pc.list().is_empty());
    // What the player had open it still reads (an unlinked file lives until it is closed).
    let mut got = Vec::new();
    std::io::Read::read_to_end(&mut &held, &mut got).unwrap();
    assert!(!got.is_empty());
    // The list says no copy is "open elsewhere" either: nothing is pending.
    assert_eq!(ok(&c, json!({"cmd": "plain_copies"}))["pending"], 0);
}

// ---- the clipboard as a trigger. The OS clipboard's counter is a number the
// test moves ("another app copied something" = a new number); a `copy` is made as the job does it (the copy's
// files, then the counter right after the write) without touching the real clipboard.

/// A dispatcher on the copies of `plain_fx` that reads the clipboard counter from the returned number.
fn clip_ctl(t: &Tmp) -> (Arc<Control>, PlainFx, Arc<std::sync::atomic::AtomicU32>) {
    let (c, fx) = plain_ctl(t);
    let seq = Arc::new(std::sync::atomic::AtomicU32::new(100));
    let s = seq.clone();
    c.set_clipboard_probe(move || Some(s.load(Ordering::SeqCst)));
    (c, fx, seq)
}

/// Ctrl+C on `id` as the job does it: the copy is made (or used again), the clipboard gets the next number.
fn clip_copy(c: &Control, seq: &std::sync::atomic::AtomicU32, id: &str) -> PathBuf {
    let job = c.clip_copy_begin();
    let p = c.plain.pc.create(&c.session().unwrap(), &c.items_of(&[id.to_string()])[0], Purpose::Copy, &|_| {}).unwrap();
    // arboard clears, then sets once or twice: the job's own changes, which the listener also hears.
    seq.fetch_add(1, Ordering::SeqCst);
    c.clipboard_updated();
    seq.fetch_add(1, Ordering::SeqCst);
    c.clipboard_updated();
    job.finish(Some(seq.load(Ordering::SeqCst)));
    p
}

#[test]
fn another_app_changing_the_clipboard_removes_the_copy_a_minute_later() {
    let t = Tmp::new("clip-change");
    let (c, fx, seq) = clip_ctl(&t);
    let ids = plain_library(&c, &t, 2);
    ok(&c, json!({"cmd": "open_external", "id": ids[1]}));
    let p = clip_copy(&c, &seq, &ids[0]);
    // Our own writes did not count: nothing is planned, and no time rule exists for a clipboard copy.
    assert!(lock(&c.plain.clip).due.is_empty());
    fx.now.store(T0 + 5 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(p.exists());
    // Another app copies something: a new number. The copy stays for the minute (a paste may be running)...
    fx.now.store(T0 + 10 * MIN, Ordering::SeqCst);
    seq.fetch_add(1, Ordering::SeqCst);
    c.clipboard_updated();
    fx.now.store(T0 + 10 * MIN + 59_999, Ordering::SeqCst);
    c.plain_tick();
    assert!(p.exists(), "not yet");
    // ...and then goes. The opened original of the other item is no clipboard business.
    fx.now.store(T0 + 11 * MIN, Ordering::SeqCst);
    let r = c.plain_tick();
    assert_eq!(r.deleted, 1);
    assert!(!p.exists());
    assert_eq!(plain_paths(&fx, &ids[1]).len(), 1);
    // Told once: more clipboard changes plan nothing.
    seq.fetch_add(1, Ordering::SeqCst);
    c.clipboard_updated();
    assert!(lock(&c.plain.clip).due.is_empty());
}

#[test]
fn a_copy_made_again_after_the_change_stays_and_an_older_one_goes() {
    let t = Tmp::new("clip-again");
    let (c, fx, seq) = clip_ctl(&t);
    let ids = plain_library(&c, &t, 2);
    let a = clip_copy(&c, &seq, &ids[0]);
    fx.now.store(T0 + MIN, Ordering::SeqCst);
    let b = clip_copy(&c, &seq, &ids[1]);
    assert!(a.exists() && b.exists());
    // Another app takes the clipboard at 2:00. At 2:30 the first item is copied again (the same file is used again).
    fx.now.store(T0 + 2 * MIN, Ordering::SeqCst);
    seq.fetch_add(1, Ordering::SeqCst);
    c.clipboard_updated();
    fx.now.store(T0 + 2 * MIN + 30_000, Ordering::SeqCst);
    let a2 = clip_copy(&c, &seq, &ids[0]);
    assert_eq!(a, a2, "the same copy is used again");
    // At 3:00 the change's minute is up: what was not copied since goes, the new copy stays.
    fx.now.store(T0 + 3 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(a.exists() && !b.exists());
    // The clipboard is ours again (the new number): a later change takes it a minute after that.
    fx.now.store(T0 + 4 * MIN, Ordering::SeqCst);
    seq.fetch_add(1, Ordering::SeqCst);
    c.clipboard_updated();
    fx.now.store(T0 + 5 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!a.exists());
}

#[test]
fn copying_something_else_ourselves_takes_the_earlier_copy_a_minute_later() {
    let t = Tmp::new("clip-replace");
    let (c, fx, seq) = clip_ctl(&t);
    let ids = plain_library(&c, &t, 3);
    let a = clip_copy(&c, &seq, &ids[0]);
    let b0 = clip_copy(&c, &seq, &ids[1]);
    // The first and the second item together (a paste into Explorer may still be running): the third replaces them.
    fx.now.store(T0 + 10_000, Ordering::SeqCst);
    let d = clip_copy(&c, &seq, &ids[2]);
    fx.now.store(T0 + 10_000 + 59_000, Ordering::SeqCst);
    c.plain_tick();
    assert!(a.exists() && b0.exists() && d.exists());
    fx.now.store(T0 + 10_000 + MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!a.exists() && !b0.exists(), "no longer on the clipboard");
    assert!(d.exists(), "the clipboard holds this one");
}

#[test]
fn a_change_while_the_copy_job_runs_is_found_when_it_ends() {
    let t = Tmp::new("clip-during");
    let (c, fx, seq) = clip_ctl(&t);
    let ids = plain_library(&c, &t, 1);
    let job = c.clip_copy_begin();
    let p = c.plain.pc.create(&c.session().unwrap(), &c.items_of(&[ids[0].clone()])[0], Purpose::Copy, &|_| {}).unwrap();
    fx.now.store(T0 + 1_000, Ordering::SeqCst);
    // Our write came out as number 101; another app wrote before the job returned: 102.
    seq.store(102, Ordering::SeqCst);
    c.clipboard_updated();
    assert!(lock(&c.plain.clip).due.is_empty(), "the job is still running: nothing is judged");
    job.finish(Some(101));
    fx.now.store(T0 + 1_000 + MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!p.exists());
}

#[test]
fn a_clipboard_copy_another_app_has_open_waits_and_the_window_closing_does_not_take_it() {
    let t = Tmp::new("clip-open");
    let (c, fx, seq) = clip_ctl(&t);
    let ids = plain_library(&c, &t, 1);
    let p = clip_copy(&c, &seq, &ids[0]);
    // The window closes: the copy is for pasting, it stays.
    assert_eq!(c.window_closed(), Report::default());
    assert!(p.exists());
    fx.open.lock().unwrap().insert(p.clone());
    fx.now.store(T0 + MIN, Ordering::SeqCst);
    seq.fetch_add(1, Ordering::SeqCst);
    c.clipboard_updated();
    fx.now.store(T0 + 2 * MIN, Ordering::SeqCst);
    let r = c.plain_tick();
    assert!(r.deleted == 0 && r.deferred >= 1, "an app has it open: put off ({r:?})");
    assert!(p.exists() && fx.pc.list()[0].pending);
    // The app lets go: the next round removes it.
    fx.open.lock().unwrap().clear();
    fx.now.store(T0 + 3 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!p.exists());
}

#[test]
fn without_a_clipboard_counter_nothing_is_planned() {
    let t = Tmp::new("clip-none");
    let (c, fx) = plain_ctl(&t);
    c.set_clipboard_probe(|| None);
    let ids = plain_library(&c, &t, 1);
    let job = c.clip_copy_begin();
    let p = c.plain.pc.create(&c.session().unwrap(), &c.items_of(&[ids[0].clone()])[0], Purpose::Copy, &|_| {}).unwrap();
    job.finish(None);
    c.clipboard_updated();
    fx.now.store(T0 + 60 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(p.exists(), "the library's end takes it, as before");
    ok(&c, json!({"cmd": "close"}));
    assert!(!p.exists());
}

#[test]
fn the_timer_thread_removes_the_copy_after_the_clipboard_changed() {
    let t = Tmp::new("clip-thread");
    let fx = plain_fx(&t, true);
    let c = ctl(&t);
    c.set_plain_timing(PlainTiming { tick_ms: 5_000, idle_ms: 60_000, prepare_ms: 60_000, clip_ms: 300 });
    let seq = Arc::new(std::sync::atomic::AtomicU32::new(7));
    let s = seq.clone();
    c.set_clipboard_probe(move || Some(s.load(Ordering::SeqCst)));
    let ids = plain_library(&c, &t, 1);
    let p = clip_copy(&c, &seq, &ids[0]);
    assert!(!c.plain.running.load(Ordering::SeqCst), "a clipboard copy alone needs no timer");
    seq.fetch_add(1, Ordering::SeqCst);
    c.clipboard_updated();
    assert!(c.plain.running.load(Ordering::SeqCst), "the removal is waited for");
    wait_until(10, "the copy goes a moment after the change", || !p.exists());
    wait_until(10, "the timer ends with nothing to wait for", || !c.plain.running.load(Ordering::SeqCst));
    ok(&c, json!({"cmd": "close"}));
    assert!(fx.pc.list().is_empty());
}

#[test]
fn opening_again_starts_the_fifteen_minutes_again() {
    let t = Tmp::new("plain-reuse");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 1);
    ok(&c, json!({"cmd": "open_external", "id": ids[0]}));
    let p = plain_paths(&fx, &ids[0])[0].clone();
    fx.now.store(T0 + 14 * MIN, Ordering::SeqCst);
    ok(&c, json!({"cmd": "open_external", "id": ids[0]}));
    assert_eq!(plain_paths(&fx, &ids[0]), vec![p.clone()], "the same file is used again");
    fx.now.store(T0 + 28 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(p.exists(), "14 minutes since the second open");
    fx.now.store(T0 + 29 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!p.exists());
}

#[test]
fn a_prepared_drag_that_never_starts_goes_after_thirty_seconds() {
    let t = Tmp::new("plain-prep");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 3);
    let pick = |i: usize| vec![ids[i].clone()];
    // Pointer down on the first, the second and the third.
    for i in 0..3 {
        assert_eq!(c.prepare_drag(&pick(i)).unwrap(), 1);
    }
    let paths: Vec<PathBuf> = (0..3).map(|i| plain_paths(&fx, &ids[i])[0].clone()).collect();
    // The second one's drag starts; the third's drag starts and ends nowhere.
    c.drag_files(&pick(1)).unwrap();
    c.drag_files(&pick(2)).unwrap();
    let r = c.drag_done(&pick(2), DragTarget::None);
    assert_eq!(r.report.deleted, 1);
    assert!(!paths[2].exists(), "dropped nowhere: gone at once");
    fx.now.store(T0 + 29_000, Ordering::SeqCst);
    c.plain_tick();
    assert!(paths[0].exists() && paths[1].exists(), "not yet");
    fx.now.store(T0 + 30_000, Ordering::SeqCst);
    c.plain_tick();
    assert!(!paths[0].exists(), "no drag came within 30 seconds");
    assert!(paths[1].exists(), "its drag started: the 15 minute rule now");
    // Dropped somewhere: stays for whoever reads it.
    assert_eq!(c.drag_done(&pick(1), DragTarget::Shell), DragDone::default());
    assert!(paths[1].exists());
    fx.now.store(T0 + 16 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!paths[1].exists());
    // A copy that was there before (dragged and dropped a minute ago) is not made short-lived by a new press.
    assert_eq!(c.drag_files(&pick(0)).unwrap().len(), 1);
    assert_eq!(c.prepare_drag(&pick(0)).unwrap(), 1);
    fx.now.store(T0 + 17 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert_eq!(plain_paths(&fx, &ids[0]).len(), 1);
}

#[test]
fn copies_another_app_has_open_are_kept_and_tried_again() {
    let t = Tmp::new("plain-pending");
    let (c, fx) = plain_ctl(&t);
    let ev = c.subscribe();
    let ids = plain_library(&c, &t, 2);
    for id in &ids {
        ok(&c, json!({"cmd": "open_external", "id": id}));
    }
    let (p0, p1) = (plain_paths(&fx, &ids[0])[0].clone(), plain_paths(&fx, &ids[1])[0].clone());
    fx.open.lock().unwrap().insert(p0.clone());
    // "Clear all": one stays, the answer counts what is left.
    let r = ok(&c, json!({"cmd": "plain_copies_clear"}));
    assert_eq!((r["deleted"].clone(), r["left"].clone(), r["foreign"].clone()), (json!(1), json!(1), json!(0)), "{r}");
    assert!(p0.exists() && !p1.exists());
    wait_event(&ev, 5, |e| matches!(e, Event::PlainCopies { n: 1, pending: 1, foreign: 0 }));
    // The minute timer tries again: still open.
    c.plain_tick();
    assert!(p0.exists());
    fx.open.lock().unwrap().clear();
    c.plain_tick();
    assert!(!p0.exists());
    wait_event(&ev, 5, |e| matches!(e, Event::PlainCopies { n: 0, .. }));
    // A file an app saved beside a copy is told as foreign and is never deleted by a clear.
    ok(&c, json!({"cmd": "open_external", "id": ids[0]}));
    let p = plain_paths(&fx, &ids[0])[0].clone();
    let saved = p.parent().unwrap().join("saved.png");
    std::fs::write(&saved, b"my work").unwrap();
    let r = ok(&c, json!({"cmd": "plain_copies_clear"}));
    assert_eq!((r["deleted"].clone(), r["left"].clone(), r["foreign"].clone()), (json!(1), json!(0), json!(1)), "{r}");
    assert!(saved.exists());
    wait_event(&ev, 5, |e| matches!(e, Event::PlainCopies { n: 0, pending: 0, foreign: 1 }));
    let l = ok(&c, json!({"cmd": "plain_copies"}));
    assert_eq!(l["foreign"], json!(1));
    assert_eq!(l["copies"][0]["foreign"], json!(true));
    assert!(!l.to_string().contains("saved.png"));
}

/// An app saved a file next to the copy of `item`: the line of the list that says so.
fn plain_foreign_line(c: &Control, fx: &PlainFx, item: &str, name: &str, bytes: &[u8]) -> (PathBuf, String) {
    ok(c, json!({"cmd": "open_external", "id": item}));
    let p = plain_paths(fx, item)[0].clone();
    let saved = p.parent().unwrap().join(name);
    std::fs::write(&saved, bytes).unwrap();
    ok(c, json!({"cmd": "plain_copies_clear"}));
    let l = ok(c, json!({"cmd": "plain_copies"}));
    let row = l["copies"].as_array().unwrap().iter().find(|r| r["foreign"] == json!(true)).unwrap_or_else(|| panic!("no foreign line: {l}")).clone();
    assert!(row["id"].as_str().is_some_and(|i| i.len() == 16), "{row}");
    assert!(!l.to_string().contains("gleanash-plain") && !l.to_string().contains(name), "no path, no file name: {l}");
    (saved, row["id"].as_str().unwrap().to_string())
}

#[test]
fn a_file_an_app_saved_can_be_added_exported_or_discarded() {
    let t = Tmp::new("plain-keep");
    let (c, fx) = plain_ctl(&t);
    let ev = c.subscribe();
    let ids = plain_library(&c, &t, 1);
    // Added: into the library, and gone from the temp folder and the list.
    let before = ok(&c, json!({"cmd": "counts"}))["all"].as_i64().unwrap();
    let (saved, id) = plain_foreign_line(&c, &fx, &ids[0], "edited.png", &png(200, 90, 40));
    ok(&c, json!({"cmd": "plain_copy_keep", "id": id, "action": "add"}));
    assert!(!saved.exists());
    assert_eq!(ok(&c, json!({"cmd": "counts"}))["all"].as_i64().unwrap(), before + 1);
    assert_eq!(ok(&c, json!({"cmd": "plain_copies"}))["foreign"], json!(0));
    wait_event(&ev, 5, |e| matches!(e, Event::PlainCopies { n: 0, pending: 0, foreign: 0 }));
    // Exported: moved into the chosen folder (a name that is taken gets a number).
    let out = t.0.join("out");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("kept.png"), b"older").unwrap();
    let (saved, id) = plain_foreign_line(&c, &fx, &ids[0], "kept.png", b"my work");
    ok(&c, json!({"cmd": "plain_copy_keep", "id": id, "action": "export", "dir": out}));
    assert!(!saved.exists());
    assert_eq!(std::fs::read(out.join("kept.png")).unwrap(), b"older");
    assert_eq!(std::fs::read(out.join("kept (2).png")).unwrap(), b"my work");
    assert_eq!(ok(&c, json!({"cmd": "plain_copies"}))["foreign"], json!(0));
    // Discarded; an unknown or used line is refused, and a file another app has open stays.
    let (saved, id) = plain_foreign_line(&c, &fx, &ids[0], "junk.png", b"junk");
    fx.open.lock().unwrap().insert(saved.clone());
    assert!(call(&c, json!({"cmd": "plain_copy_keep", "id": id, "action": "discard"})).is_err());
    assert!(saved.exists());
    fx.open.lock().unwrap().clear();
    ok(&c, json!({"cmd": "plain_copy_keep", "id": id, "action": "discard"}));
    assert!(!saved.exists());
    assert_eq!(call(&c, json!({"cmd": "plain_copy_keep", "id": id, "action": "discard"})).unwrap_err().code, "not_found");
    assert_eq!(call(&c, json!({"cmd": "plain_copy_keep", "id": "0123456789abcdef", "action": "add"})).unwrap_err().code, "not_found");
    assert_eq!(ok(&c, json!({"cmd": "plain_copies"}))["foreign"], json!(0));
}

#[test]
fn startup_removes_what_the_last_run_left() {
    let t = Tmp::new("plain-start");
    let fx = plain_fx(&t, false);
    let src = Source { id: "abcd1234", lib: "gone-lib", file_name: "a.png", ext: "png", vault: None, link: false };
    let left = fx.pc.create_with(&src, Purpose::Open, &|p| std::fs::write(p, b"x").map_err(|e| e.to_string())).unwrap();
    let clip = fx.pc.create_with(&src, Purpose::Copy, &|p| std::fs::write(p, b"x").map_err(|e| e.to_string())).unwrap();
    assert!(left.exists() && clip.exists());
    // The dispatcher alone removes nothing (a second start of the program makes one too, and ends)...
    let c = ctl(&t);
    assert!(left.exists() && clip.exists());
    // ...the app's start does: no library is open yet, and what was left is gone.
    let r = c.plain_startup();
    assert_eq!(r.deleted, 2);
    assert!(!left.exists() && !clip.exists());
    assert!(fx.pc.list().is_empty());
}

#[test]
fn quitting_and_a_lost_connection_remove_the_copies() {
    let t = Tmp::new("plain-exit");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 2);
    ok(&c, json!({"cmd": "open_external", "id": ids[0]}));
    let lib = c.session().unwrap().lib_id();
    // Another library's copy, another run's: only the end of the app takes it.
    let other = fx.pc.create_with(&Source { id: "zzzz9999", lib: "other-lib", file_name: "o.png", ext: "png", vault: None, link: false }, Purpose::Copy, &|p| std::fs::write(p, b"x").map_err(|e| e.to_string())).unwrap();
    // This device was disconnected: the library's copies go (once per opening).
    let removed = || crate::backend::Reply::Peers(crate::sync::PeerStatus { removed_by: Some("the other phone".into()), ..Default::default() });
    c.feed(&removed());
    assert!(plain_paths(&fx, &ids[0]).is_empty() && other.exists(), "this library's only ({lib})");
    ok(&c, json!({"cmd": "open_external", "id": ids[1]}));
    c.feed(&removed());
    assert_eq!(plain_paths(&fx, &ids[1]).len(), 1, "told once: the flag is per opening");
    // The app ends: everything.
    c.shutdown();
    assert!(fx.pc.list().is_empty() && !other.exists());
}

#[test]
fn the_timer_thread_removes_unused_copies_and_stops_when_nothing_waits() {
    let t = Tmp::new("plain-thread");
    let fx = plain_fx(&t, true);
    let c = ctl(&t);
    c.set_plain_timing(PlainTiming { tick_ms: 100, idle_ms: 600, prepare_ms: 300, ..Default::default() });
    let ev = c.subscribe();
    let ids = plain_library(&c, &t, 2);
    assert!(!c.plain.running.load(Ordering::SeqCst), "no copy, no timer");
    // A pointer-down without a drag: gone after the grace time without anyone calling.
    c.prepare_drag(&[ids[0].clone()]).unwrap();
    assert!(c.plain.running.load(Ordering::SeqCst));
    let p = plain_paths(&fx, &ids[0])[0].clone();
    wait_until(10, "the prepared copy goes", || !p.exists());
    wait_event(&ev, 5, |e| matches!(e, Event::PlainCopies { n: 0, .. }));
    // An opened original that nobody uses: after the idle time.
    ok(&c, json!({"cmd": "open_external", "id": ids[1]}));
    let q = plain_paths(&fx, &ids[1])[0].clone();
    wait_until(10, "the unused copy goes", || !q.exists());
    wait_until(10, "the timer ends with nothing to wait for", || !c.plain.running.load(Ordering::SeqCst));
    // And starts again with the next copy.
    ok(&c, json!({"cmd": "open_external", "id": ids[1]}));
    assert!(c.plain.running.load(Ordering::SeqCst));
    ok(&c, json!({"cmd": "close"}));
    assert!(fx.pc.list().is_empty());
}

// ---- the "find open copies" setting (OpenAlex)

#[test]
fn open_copy_defaults_on_and_is_saved() {
    let t = Tmp::new("open-copy");
    let c = ctl(&t);
    assert_eq!(ok(&c, json!({"cmd": "settings"}))["open_copy"], true);
    let r = ok(&c, json!({"cmd": "set_settings", "open_copy": false}));
    assert_eq!(r["open_copy"], false);
    let saved: Value = serde_json::from_slice(&std::fs::read(t.0.join("app").join("config.json")).unwrap()).unwrap();
    assert_eq!(saved["open_copy"], false);
    assert_eq!(ok(&c, json!({"cmd": "settings"}))["open_copy"], false);
    // Saved: a new dispatcher on the same profile reads it back.
    let c2 = ctl(&t);
    assert_eq!(ok(&c2, json!({"cmd": "settings"}))["open_copy"], false);
    // An old config without the field keeps the default (on).
    let old = t.0.join("app-old");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("config.json"), br#"{"lang":"ko"}"#).unwrap();
    let c3 = Control::owned(Options { app: old, sync: false, dpapi: false, relay: None, roles: false });
    assert_eq!(ok(&c3, json!({"cmd": "settings"}))["open_copy"], true);
}

// ---- kept dragged-out files: the keep folder setting (GL-441)

#[test]
fn drag_keep_settings_are_saved_read_back_and_bad_folders_refused() {
    let t = Tmp::new("keep-settings");
    let c = ctl(&t);
    let s = ok(&c, json!({"cmd": "settings"}));
    assert_eq!(s["drag_keep_dir"], Value::Null);
    assert_eq!(s["drag_keep_supported"], json!(cfg!(windows)));
    let default = s["drag_keep_default"].as_str().expect("a default folder").to_string();
    assert!(default.ends_with("Gleanash"), "{default}");
    assert!(Path::new(&default).is_absolute(), "{default}");

    let keep = t.0.join("nested").join("keep");
    let r = ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": keep.display().to_string()}));
    assert_eq!(r["drag_keep_dir"], json!(keep.display().to_string()));
    assert!(keep.is_dir(), "the missing folder is made");
    assert!(std::fs::read_to_string(t.0.join("app").join("config.json")).unwrap().contains("drag_keep_dir"));
    // Saved: a new dispatcher on the same profile reads it back.
    let c2 = ctl(&t);
    assert_eq!(ok(&c2, json!({"cmd": "settings"}))["drag_keep_dir"], json!(keep.display().to_string()));
    // Absent: unchanged. null: off.
    ok(&c, json!({"cmd": "set_settings", "keep_running": true}));
    assert_eq!(ok(&c, json!({"cmd": "settings"}))["drag_keep_dir"], json!(keep.display().to_string()));
    let r = ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": null}));
    assert_eq!(r["drag_keep_dir"], Value::Null);
    assert_eq!(ok(&ctl(&t), json!({"cmd": "settings"}))["drag_keep_dir"], Value::Null);

    // A file, a folder below a file, an empty path: refused and nothing saved.
    let file = t.0.join("a-file");
    std::fs::write(&file, b"x").unwrap();
    for bad in [file.display().to_string(), file.join("sub").display().to_string(), String::new()] {
        let e = call(&c, json!({"cmd": "set_settings", "drag_keep_dir": bad})).unwrap_err();
        assert_eq!(e.code, "bad_request", "{bad}");
        assert_eq!(ok(&c, json!({"cmd": "settings"}))["drag_keep_dir"], Value::Null, "not saved: {bad}");
    }
}

#[cfg(windows)]
#[test]
fn a_drag_kept_in_the_keep_folder_survives_tick_window_close_startup_and_quit() {
    let t = Tmp::new("keep-app");
    let (c, fx) = plain_ctl(&t);
    let keep = t.0.join("Kept");
    ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": keep.display().to_string()}));
    let ids = plain_library(&c, &t, 2);
    let files = c.drag_files(&[ids[0].clone()]).unwrap();
    assert_eq!(files.len(), 1);
    let p = files[0].clone();
    assert_eq!(p.parent().unwrap(), keep.as_path(), "written directly in the keep folder");
    assert_eq!(p.file_name().unwrap().to_string_lossy(), "p0.png", "named after the item");
    assert_eq!(plain_paths(&fx, &ids[0]), vec![p.clone()], "tracked until the drop is known");
    let done = c.drag_done(&[ids[0].clone()], DragTarget::App);
    assert_eq!((done.kept, done.report), (1, Report::default()));
    assert!(p.is_file());
    assert!(fx.pc.list().iter().all(|c| c.path != p), "out of the ledger once kept");

    // The 15-minute tick, closing the window, the next start and quitting: none removes it.
    fx.now.store(T0 + 60 * MIN, Ordering::SeqCst);
    assert_eq!(c.plain_tick().deleted, 0);
    assert!(p.exists());
    assert_eq!(c.window_closed().deleted, 0);
    assert!(p.exists());
    assert_eq!(c.plain_startup().deleted, 0);
    assert!(p.exists());
    c.shutdown();
    assert!(p.exists());
}

#[cfg(windows)]
#[test]
fn a_second_kept_drag_of_the_same_file_gets_a_number() {
    let t = Tmp::new("keep-name");
    let (c, fx) = plain_ctl(&t);
    let keep = t.0.join("Kept");
    ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": keep.display().to_string()}));
    let ids = plain_library(&c, &t, 1);
    let p1 = c.drag_files(&[ids[0].clone()]).unwrap()[0].clone();
    assert_eq!(p1.file_name().unwrap().to_string_lossy(), "p0.png");
    assert_eq!(c.drag_done(&[ids[0].clone()], DragTarget::App).kept, 1);
    let p2 = c.drag_files(&[ids[0].clone()]).unwrap()[0].clone();
    assert_eq!(p2.file_name().unwrap().to_string_lossy(), "p0 (2).png");
    assert_ne!(p1, p2);
    assert_eq!(c.drag_done(&[ids[0].clone()], DragTarget::App).kept, 1);
    assert!(p1.exists() && p2.exists());
    assert!(fx.pc.list().is_empty(), "both kept");
}

#[cfg(windows)]
#[test]
fn a_kept_drag_copy_of_a_locked_folder_stays_when_the_folder_locks_again() {
    let t = Tmp::new("keep-relock");
    let (c, _fx) = plain_ctl(&t);
    let keep = t.0.join("Kept");
    ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": keep.display().to_string()}));
    let ids = plain_library(&c, &t, 1);
    let f = ok(&c, json!({"cmd": "folder", "name": "Secret"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [ids[0]], "edit": {"add_folders": [f]}}));
    ok(&c, json!({"cmd": "lock", "folder": f, "pw": "folderpw1"}));
    let p = c.drag_files(&[ids[0].clone()]).unwrap()[0].clone();
    assert_eq!(c.drag_done(&[ids[0].clone()], DragTarget::App).kept, 1);
    let r = ok(&c, json!({"cmd": "relock", "folder": f}));
    assert_eq!((r["plain_left"].clone(), r["plain_foreign"].clone()), (json!(0), json!(0)), "{r}");
    assert!(p.exists());
}

#[cfg(windows)]
#[test]
fn a_drag_to_the_shell_folder_in_the_keep_folder_expires_after_fifteen_minutes() {
    let t = Tmp::new("keep-shell");
    let (c, fx) = plain_ctl(&t);
    let keep = t.0.join("Kept");
    ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": keep.display().to_string()}));
    let ids = plain_library(&c, &t, 1);
    let p = c.drag_files(&[ids[0].clone()]).unwrap()[0].clone();
    assert!(p.starts_with(&keep));
    assert_eq!(c.drag_done(&[ids[0].clone()], DragTarget::Shell).kept, 0);
    assert!(p.exists());
    fx.now.store(T0 + 14 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(p.exists());
    fx.now.store(T0 + 15 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!p.exists(), "a shell drop follows the usual 15-minute rule");
}

#[cfg(windows)]
#[test]
fn a_cancelled_drag_in_the_keep_folder_goes_at_once() {
    let t = Tmp::new("keep-cancel");
    let (c, _fx) = plain_ctl(&t);
    let keep = t.0.join("Kept");
    ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": keep.display().to_string()}));
    let ids = plain_library(&c, &t, 1);
    let p = c.drag_files(&[ids[0].clone()]).unwrap()[0].clone();
    assert!(p.starts_with(&keep));
    let done = c.drag_done(&[ids[0].clone()], DragTarget::None);
    assert_eq!((done.kept, done.report.deleted), (0, 1));
    assert!(!p.exists());
}

#[test]
fn without_the_setting_a_drag_to_an_app_stays_in_temp_and_expires() {
    let t = Tmp::new("keep-off");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 1);
    let p = c.drag_files(&[ids[0].clone()]).unwrap()[0].clone();
    assert!(p.starts_with(fx.pc.root()), "the temp folder");
    let done = c.drag_done(&[ids[0].clone()], DragTarget::App);
    assert_eq!(done.kept, 0);
    assert!(p.exists());
    fx.now.store(T0 + 15 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!p.exists());
}

/// Where dragging out hands over file promises (macOS), the setting is stored but does nothing: the files are temp copies.
#[cfg(not(windows))]
#[test]
fn the_keep_folder_does_nothing_where_the_system_takes_promises() {
    let t = Tmp::new("keep-unsupported");
    let (c, fx) = plain_ctl(&t);
    let keep = t.0.join("Kept");
    ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": keep.display().to_string()}));
    let ids = plain_library(&c, &t, 1);
    let p = c.drag_files(&[ids[0].clone()]).unwrap()[0].clone();
    assert!(p.starts_with(fx.pc.root()), "the temp folder: {}", p.display());
    assert_eq!(c.drag_done(&[ids[0].clone()], DragTarget::App).kept, 0);
    fx.now.store(T0 + 15 * MIN, Ordering::SeqCst);
    c.plain_tick();
    assert!(!p.exists());
    assert_eq!(std::fs::read_dir(&keep).unwrap().count(), 0, "nothing was written in the keep folder");
}

#[cfg(windows)]
#[test]
fn an_undecided_drag_file_in_the_keep_folder_goes_at_the_next_start() {
    let t = Tmp::new("keep-start");
    let (c, fx) = plain_ctl(&t);
    let keep = t.0.join("Kept");
    ok(&c, json!({"cmd": "set_settings", "drag_keep_dir": keep.display().to_string()}));
    let ids = plain_library(&c, &t, 1);
    assert_eq!(c.prepare_drag(&[ids[0].clone()]).unwrap(), 1);
    let p = plain_paths(&fx, &ids[0])[0].clone();
    assert!(p.starts_with(&keep) && p.is_file());
    // The drag started but never ended (the app died): a fresh instance's startup removes the undecided file.
    let (now, open) = (fx.now.clone(), fx.open.clone());
    let next = PlainCopies::new(&t.0.join("app"), &t.0.join("plain-temp")).with_clock(move || now.load(Ordering::SeqCst)).with_in_use(move |p| open.lock().unwrap().contains(p)).with_legacy(vec![]);
    let r = next.startup();
    assert_eq!(r.deleted, 1, "{r:?}");
    assert!(!p.exists());
    assert!(next.list().is_empty());
}

// ------------------------------------------------------------ links

use crate::fetch::Page;

/// A library whose "web" is the given table (an address not in it does not answer); returns what was asked.
/// The background fill is off: the tests run it themselves.
fn link_library(t: &Tmp, web: Vec<(&'static str, Page)>) -> (Arc<Control>, Arc<Session>, Arc<Mutex<Vec<String>>>) {
    let c = ctl(t);
    ok(&c, json!({"cmd": "create", "dir": t.0.join("a"), "name": "Links", "password": "password1"}));
    let s = c.session().unwrap();
    s.auto_fill.store(false, std::sync::atomic::Ordering::Relaxed);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    *s.fetcher.lock().unwrap() = Arc::new(move |u: &str, _| {
        seen.lock().unwrap().push(u.to_string());
        web.iter().find(|(a, _)| *a == u).map(|(_, p)| p.clone()).ok_or_else(|| "offline".to_string())
    });
    (c, s, asked)
}

fn video(title: &str, red: u8, final_url: &str) -> Page {
    Page::Link { title: title.into(), thumb: Some((png(red, 64, 36), "t.png".into())), final_url: final_url.into() }
}

const SHORT: &str = "https://youtu.be/M7lc1UVf-VE";
const WATCH: &str = "https://www.youtube.com/watch?v=M7lc1UVf-VE";
const OTHER: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

/// "웹 주소에서 가져오기": a video page is a link item, any other page a picture named by its title, a file
/// itself; an address that does not answer is kept.
#[test]
fn import_url_makes_what_the_address_holds() {
    let t = Tmp::new("importlink");
    let web = vec![
        (SHORT, video("A video", 1, WATCH)),
        (WATCH, video("A video", 1, WATCH)),
        ("https://blog.example/post", Page::Image(png(2, 40, 30), "og.png".into(), "AC/DC v1.2 live".into())),
        ("https://example.com/cat.png", Page::Media(png(3, 20, 10), "cat.png".into())),
        ("https://example.com/text", Page::NoImage("Text".into())),
    ];
    let (c, s, _) = link_library(&t, web);
    ok(&c, json!({"cmd": "folder", "name": "Videos"}));
    let folder = s.library().folders[0].id.clone();
    let import = |url: &str| call(&c, json!({"cmd": "import_url", "url": url}));
    let said = |url: &str| import(url).unwrap()["message"].as_str().unwrap().to_string();

    // A video page: a link item at the address the redirects ended at (an upper-case scheme in lower case).
    assert_eq!(said("HTTPS://youtu.be/M7lc1UVf-VE"), trf!("'{0}'을(를) 추가했습니다", "A video"));
    let v = s.library().items[0].clone();
    assert!(v.link && v.has_thumb && !v.has_original() && v.ext == "url" && v.url == WATCH && v.name == "A video" && v.width == 64, "{v:?}");
    // The same link again, written another way: no new record; the folder is added, out of the trash.
    ok(&c, json!({"cmd": "batch", "req": {"ids": [v.id], "action": "trash"}}));
    ok(&c, json!({"cmd": "import_url", "url": WATCH, "folder": folder}));
    let items = s.library().items;
    assert_eq!(items.len(), 1);
    assert!(items[0].members.is_empty() && !items[0].deleted && items[0].folders == [folder.clone()], "{:?}", items[0]);

    // Another page: its picture, named by the page (not read as a path or an extension).
    said("https://blog.example/post");
    let p = s.library().items.into_iter().find(|i| i.url == "https://blog.example/post").unwrap();
    assert!(!p.link && p.has_original() && p.name == "AC/DC v1.2 live" && p.ext == "png", "{p:?}");
    said("https://example.com/cat.png");
    let m = s.library().items.into_iter().find(|i| i.url.ends_with("cat.png")).unwrap();
    assert!(!m.link && m.name == "cat" && m.ext == "png", "{m:?}");

    // A page with no picture is refused; an address that does not answer is kept as it is.
    assert_eq!(import("https://example.com/text").unwrap_err().message, crate::fetch::not_found());
    said("HTTPS://offline.example/clip");
    let a = s.library().items.into_iter().find(|i| i.url.contains("offline")).unwrap();
    assert!(a.url == "https://offline.example/clip" && a.name == "clip" && a.fk.is_empty() && !a.link, "{a:?}");
    ok(&c, json!({"cmd": "close"}));
}

/// Address-only items (added on a phone) are filled: a video page becomes a link item, a post with only photos a
/// picture; a name a person gave stays, also when the same link is already there.
#[test]
fn address_items_are_filled_as_links_or_pictures() {
    let t = Tmp::new("filllink");
    let post = "https://x.com/SpaceX/status/1960812698037518540";
    let web = vec![
        (SHORT, video("A video", 1, WATCH)),
        (WATCH, video("A video", 1, WATCH)),
        (OTHER, video("Another", 4, OTHER)),
        (post, Page::Image(png(2, 40, 30), "p.jpg".into(), "@SpaceX: Photos".into())),
        ("https://example.com/text", Page::NoImage("Text".into())),
    ];
    let (c, s, asked) = link_library(&t, web);
    let a = s.add_address(SHORT, None).unwrap();
    let x = s.add_address(post, None).unwrap();
    let n = s.add_address("https://example.com/text", None).unwrap();
    let mine = s.add_address(OTHER, None).unwrap();
    ok(&c, json!({"cmd": "edit", "ids": [mine.id], "edit": {"name": "my favourite"}}));
    assert_eq!(s.fill_address_items(), 3);
    assert_eq!(s.fill_address_items(), 0, "tried once");
    let it = s.item_of(&a.id).unwrap();
    assert!(it.link && it.url == WATCH && it.name == "A video" && it.has_thumb, "{it:?}");
    assert_eq!(s.link_title(&a.id), "A video");
    let p = s.item_of(&x.id).unwrap();
    assert!(!p.link && p.has_original() && p.url == post && p.name == "1960812698037518540", "a picture item, as before: {p:?}");
    assert!(s.item_of(&n.id).unwrap().fk.is_empty(), "no picture: the address stays");
    let m = s.item_of(&mine.id).unwrap();
    assert!(m.link && m.name == "my favourite", "{m:?}");

    // The same link again from the phone (its name made from the address): one entry, still named by the person.
    let again = s.add_address("https://youtu.be/dQw4w9WgXcQ?x=1", None).unwrap();
    let w = "https://youtu.be/dQw4w9WgXcQ?x=1";
    let fetch = s.fetcher.lock().unwrap().clone();
    *s.fetcher.lock().unwrap() = Arc::new(move |u: &str, g| if u == w { Ok(video("Another", 4, OTHER)) } else { fetch(u, g) });
    assert_eq!(s.fill_address_items(), 1);
    let entry = s.library().items.into_iter().find(|i| i.members.contains(&again.id)).expect("merged");
    assert!(entry.members.contains(&mine.id) && entry.name == "my favourite", "{entry:?}");
    assert!(!asked.lock().unwrap().is_empty());
    ok(&c, json!({"cmd": "close"}));
}

/// A PDF address becomes a PDF item, both when imported here and when an
/// address-only item added on a phone is filled.
#[test]
fn pdf_addresses_become_pdf_items() {
    let t = Tmp::new("pdfitem");
    let filled_url = "https://arxiv.org/pdf/1706.03762";
    let peer_url = "https://example.org/paper";
    let import_url = "https://aclanthology.org/N19-1423.pdf";
    let pdf1 = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n".to_vec();
    let mut pdf2 = pdf1.clone();
    pdf2.extend_from_slice(b"% second\n");
    let web = vec![
        (filled_url, Page::Media(pdf1.clone(), "1706.03762.pdf".into())),
        (peer_url, Page::Media(pdf1.clone(), "paper.pdf".into())),
        (import_url, Page::Media(pdf2.clone(), "N19-1423.pdf".into())),
    ];
    let (c, s, _) = link_library(&t, web);
    // An address-only item (added on a phone) is filled with the PDF.
    let a = s.add_address(filled_url, None).unwrap();
    assert_eq!(s.fill_address_items(), 1);
    let it = s.item_of(&a.id).unwrap();
    assert!(!it.link && it.has_original() && it.ext == "pdf" && it.mime == "application/pdf", "{it:?}");
    // A connected device asks for the same address of a record it made.
    let peer = s.add_address(peer_url, None).unwrap();
    s.fetch_for_peer(peer_url, &peer.id).unwrap();
    let it = s.item_of(&peer.id).unwrap();
    assert!(!it.link && it.has_original() && it.ext == "pdf" && it.mime == "application/pdf", "{it:?}");
    // Importing a PDF address makes a PDF item directly.
    ok(&c, json!({"cmd": "import_url", "url": import_url}));
    let it = s.library().items.into_iter().find(|i| i.url == import_url).unwrap();
    assert!(!it.link && it.has_original() && it.ext == "pdf" && it.mime == "application/pdf" && it.name == "N19-1423", "{it:?}");
    ok(&c, json!({"cmd": "close"}));
}

fn paper_cite(title: &str, doi: &str, arxiv: &str) -> gleanash_core::cite::Cite {
    gleanash_core::cite::Cite {
        r#type: "article-journal".into(),
        title: title.into(),
        doi: doi.into(),
        arxiv: arxiv.into(),
        ..Default::default()
    }
}

/// Importing a paper makes a PDF item when a PDF was found (title as its
/// name, `cite` stored) and a link item with `cite` and no preview when not.
#[test]
fn paper_imports_with_and_without_a_pdf() {
    let t = Tmp::new("paperimport");
    let pdf_url = "https://arxiv.org/abs/1706.03762";
    let link_url = "https://doi.org/10.1234/blocked";
    let pdf = b"%PDF-1.4 paper\n%%EOF\n".to_vec();
    let web = vec![
        (
            pdf_url,
            Page::Paper {
                pdf: Some((pdf.clone(), "1706.03762.pdf".into())),
                cite: paper_cite("Attention Is All You Need", "", "1706.03762v7"),
                page_url: pdf_url.into(),
            },
        ),
        (
            link_url,
            Page::Paper {
                pdf: None,
                cite: paper_cite("A Blocked Paper", "10.1234/blocked", ""),
                page_url: link_url.into(),
            },
        ),
    ];
    let (c, s, _) = link_library(&t, web);
    let r = ok(&c, json!({"cmd": "import_url", "url": pdf_url}));
    assert_eq!(r["message"], json!(trf!("'{0}'을(를) 추가했습니다", "Attention Is All You Need")), "{r}");
    let it = s.item_of(r["ids"][0].as_str().unwrap()).unwrap();
    assert!(!it.link && it.has_original() && it.ext == "pdf" && it.mime == "application/pdf", "{it:?}");
    assert_eq!(it.name, "Attention Is All You Need");
    assert_eq!(it.url, pdf_url);
    assert_eq!(it.cite.as_ref().unwrap().arxiv, "1706.03762v7");
    assert_eq!(it.cite.as_ref().unwrap().title, "Attention Is All You Need");
    assert_eq!(s.read_file(&it.id, "original").unwrap(), pdf);
    assert_eq!(s.library().items.len(), 1, "one record");

    let r = ok(&c, json!({"cmd": "import_url", "url": link_url}));
    assert_eq!(
        r["message"],
        json!(tr("PDF는 받지 못해 논문 정보만 저장했습니다. 브라우저에서 PDF를 받아 끌어 놓으세요")),
        "{r}"
    );
    let it = s.item_of(r["ids"][0].as_str().unwrap()).unwrap();
    assert!(it.link && !it.has_original() && !it.has_thumb && it.ext == "url", "{it:?}");
    assert_eq!(it.name, "A Blocked Paper");
    assert_eq!(it.url, link_url);
    assert_eq!(it.cite.as_ref().unwrap().doi, "10.1234/blocked");
    assert_eq!(s.library().items.len(), 2);
    ok(&c, json!({"cmd": "close"}));
}

/// Filling an address-only item from a paper stores the original, `cite` and
/// the title name in one edit; without a PDF it becomes a paper link item.
/// A name a person gave stays, and a paper link is not retried automatically.
#[test]
fn paper_address_items_are_filled_with_cite_and_keep_a_person_name() {
    let t = Tmp::new("paperfill");
    let pdf_url = "https://example.org/paper";
    let link_url = "https://example.org/blocked";
    let named_url = "https://example.org/named";
    let pdf = b"%PDF-1.4 filled\n%%EOF\n".to_vec();
    let web = vec![
        (
            pdf_url,
            Page::Paper {
                pdf: Some((pdf.clone(), "paper.pdf".into())),
                cite: paper_cite("Paper Title", "10.1234/paper", ""),
                page_url: pdf_url.into(),
            },
        ),
        (
            link_url,
            Page::Paper {
                pdf: None,
                cite: paper_cite("Blocked Title", "10.1234/blocked", ""),
                page_url: link_url.into(),
            },
        ),
        (
            named_url,
            Page::Paper {
                pdf: Some((b"%PDF-1.4 named\n".to_vec(), "named.pdf".into())),
                cite: paper_cite("A Title", "10.1234/named", ""),
                page_url: named_url.into(),
            },
        ),
    ];
    let (c, s, asked) = link_library(&t, web);
    let a = s.add_address(pdf_url, None).unwrap();
    let b = s.add_address(link_url, None).unwrap();
    let m = s.add_address(named_url, None).unwrap();
    ok(&c, json!({"cmd": "edit", "ids": [m.id], "edit": {"name": "my name"}}));
    assert_eq!(s.fill_address_items(), 3);
    let it = s.item_of(&a.id).unwrap();
    assert!(!it.link && it.has_original() && it.ext == "pdf", "{it:?}");
    assert_eq!(it.name, "Paper Title");
    assert_eq!(it.cite.as_ref().unwrap().doi, "10.1234/paper");
    assert_eq!(s.read_file(&a.id, "original").unwrap(), pdf);
    let it = s.item_of(&b.id).unwrap();
    assert!(it.link && !it.has_original() && !it.has_thumb, "{it:?}");
    assert_eq!(it.name, "Blocked Title");
    assert_eq!(it.cite.as_ref().unwrap().doi, "10.1234/blocked");
    let it = s.item_of(&m.id).unwrap();
    assert!(!it.link && it.has_original() && it.name == "my name", "a person's name stays: {it:?}");
    assert_eq!(it.cite.as_ref().unwrap().doi, "10.1234/named");

    // A paper link that has its metadata is not downloaded again automatically.
    asked.lock().unwrap().clear();
    edit_url(&c, &b.id, "https://example.org/blocked-again");
    assert_eq!(s.fill_address_items(), 0);
    assert!(asked.lock().unwrap().is_empty(), "not retried: {:?}", *asked.lock().unwrap());
    ok(&c, json!({"cmd": "close"}));
}

fn edit_url(c: &Control, id: &str, url: &str) {
    ok(c, json!({"cmd": "edit", "ids": [id], "edit": {"url": url}}));
}

/// The same DOI again (from another address) is not downloaded: the folders go
/// to the item that is there and it leaves the trash.
#[test]
fn importing_the_same_paper_twice_merges_without_downloading() {
    let t = Tmp::new("paperdup");
    let first = "https://doi.org/10.5555/abc";
    let second = "https://dx.doi.org/10.5555/ABC";
    let page_url = "https://example.org/page-paper";
    let page_url2 = "https://example.org/page-paper-2";
    let web = vec![
        (
            first,
            Page::Paper {
                pdf: Some((b"%PDF-1.4 one\n".to_vec(), "one.pdf".into())),
                cite: paper_cite("First Paper", "10.5555/abc", ""),
                page_url: first.into(),
            },
        ),
        (
            page_url,
            Page::Paper {
                pdf: Some((b"%PDF-1.4 page\n".to_vec(), "page.pdf".into())),
                cite: paper_cite("Page Paper", "10.5555/page", ""),
                page_url: page_url.into(),
            },
        ),
        (
            page_url2,
            Page::Paper {
                pdf: Some((b"%PDF-1.4 page two\n".to_vec(), "page2.pdf".into())),
                cite: paper_cite("Page Paper", "10.5555/page", ""),
                page_url: page_url2.into(),
            },
        ),
    ];
    let (c, s, asked) = link_library(&t, web);
    ok(&c, json!({"cmd": "folder", "name": "Papers"}));
    let folder = s.library().folders[0].id.clone();
    let id = added(&c, json!({"cmd": "import_url", "url": first}));
    ok(&c, json!({"cmd": "batch", "req": {"ids": [id], "action": "trash"}}));
    asked.lock().unwrap().clear();
    let r = ok(&c, json!({"cmd": "import_url", "url": second, "folder": folder}));
    assert_eq!(r["message"], json!(tr("이미 스크랩북에 있어 합쳤습니다")), "{r}");
    assert_eq!(r["ids"], json!([id]), "the existing item");
    assert!(asked.lock().unwrap().is_empty(), "the second address is not downloaded: {:?}", *asked.lock().unwrap());
    let items = s.library().items;
    assert_eq!(items.len(), 1);
    let it = &items[0];
    assert!(!it.deleted && it.folders == [folder.clone()], "{it:?}");

    // A same DOI learned only from the page's metadata merges after the page is read.
    let p1 = added(&c, json!({"cmd": "import_url", "url": page_url}));
    let r = ok(&c, json!({"cmd": "import_url", "url": page_url2}));
    assert_eq!(r["message"], json!(tr("이미 스크랩북에 있어 합쳤습니다")), "{r}");
    assert_eq!(r["ids"], json!([p1]));
    assert_eq!(s.library().items.len(), 2);
    ok(&c, json!({"cmd": "close"}));
}

/// Different arXiv versions are different papers; the versioned address only
/// matches that version.
#[test]
fn different_arxiv_versions_are_separate_items() {
    let t = Tmp::new("paperarxiv");
    let v1 = "https://arxiv.org/pdf/1706.03762v1";
    let v2 = "https://arxiv.org/pdf/1706.03762v2";
    let web = vec![
        (
            v1,
            Page::Paper {
                pdf: Some((b"%PDF-1.4 v1\n".to_vec(), "1706.03762v1.pdf".into())),
                cite: paper_cite("Paper v1", "", "1706.03762v1"),
                page_url: "https://arxiv.org/abs/1706.03762v1".into(),
            },
        ),
        (
            v2,
            Page::Paper {
                pdf: Some((b"%PDF-1.4 v2\n".to_vec(), "1706.03762v2.pdf".into())),
                cite: paper_cite("Paper v2", "", "1706.03762v2"),
                page_url: "https://arxiv.org/abs/1706.03762v2".into(),
            },
        ),
    ];
    let (c, s, asked) = link_library(&t, web);
    let a = added(&c, json!({"cmd": "import_url", "url": v1}));
    let b = added(&c, json!({"cmd": "import_url", "url": v2}));
    assert_ne!(a, b);
    assert_eq!(s.library().items.len(), 2, "two versions stay apart");
    assert_eq!(s.item_of(&a).unwrap().cite.as_ref().unwrap().arxiv, "1706.03762v1");
    assert_eq!(s.item_of(&b).unwrap().cite.as_ref().unwrap().arxiv, "1706.03762v2");
    // The same version again merges without downloading.
    asked.lock().unwrap().clear();
    let r = ok(&c, json!({"cmd": "import_url", "url": v1}));
    assert_eq!(r["message"], json!(tr("이미 스크랩북에 있어 합쳤습니다")), "{r}");
    assert_eq!(r["ids"], json!([a]));
    assert!(asked.lock().unwrap().is_empty());
    ok(&c, json!({"cmd": "close"}));
}

/// "PDF 다시 찾기" on a paper link item (the desktop command and a peer's
/// `fetch_url`): the resolver runs again and a PDF replaces the link's file
/// group in one commit, keeping `cite`, name, tags, folders and address. With
/// no PDF the command fails with the sentence and the record stays a link,
/// ready to be asked again.
#[test]
fn refind_pdf_runs_the_resolver_again_and_keeps_the_record() {
    let t = Tmp::new("refindpdf");
    let link_url = "https://doi.org/10.1234/blocked";
    let peer_url = "https://example.org/peer-blocked-again";
    let pdf = b"%PDF-1.4 found again\n%%EOF\n".to_vec();
    let blocked = Page::Paper {
        pdf: None,
        cite: paper_cite("Blocked Paper", "10.1234/blocked", "1706.03762v7"),
        page_url: link_url.into(),
    };
    let web = vec![
        (link_url, blocked.clone()),
        (
            peer_url,
            Page::Paper {
                pdf: None,
                cite: paper_cite("Peer Blocked Again", "10.1234/peeragain", ""),
                page_url: peer_url.into(),
            },
        ),
    ];
    let (c, s, asked) = link_library(&t, web);
    ok(&c, json!({"cmd": "folder", "name": "Papers"}));
    let folder = s.library().folders[0].id.clone();
    let r = ok(&c, json!({"cmd": "import_url", "url": link_url, "folder": folder}));
    let id = r["ids"][0].as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [id], "edit": {"name": "my paper", "add_tags": ["read"]}}));
    let before = s.item_of(&id).unwrap();
    assert!(before.link && !before.has_original() && before.cite.is_some(), "{before:?}");
    assert_eq!(before.name, "my paper");
    assert_eq!(before.tags, vec!["read".to_string()]);
    assert_eq!(before.folders, vec![folder.clone()]);

    // No PDF but the page answers: the command says so and writes nothing.
    let r = call(&c, json!({"cmd": "refind_pdf", "id": id})).unwrap_err();
    assert_eq!(r.code, "failed");
    assert_eq!(r.message, tr("PDF를 찾지 못했습니다"));
    let after = s.item_of(&id).unwrap();
    assert!(after.link && !after.has_original() && after.cite.is_some() && after.name == "my paper", "{after:?}");
    assert_eq!(after.tags, vec!["read".to_string()]);
    assert_eq!(after.folders, vec![folder.clone()]);
    assert_eq!(after.url, link_url);

    // Now the resolver finds a PDF: the record becomes a PDF item in one edit,
    // keeping its cite, name, address, tags and folder.
    let fetch = s.fetcher.lock().unwrap().clone();
    let found_pdf = pdf.clone();
    let seen_refind = asked.clone();
    *s.fetcher.lock().unwrap() = Arc::new(move |u: &str, g| {
        if u == link_url {
            seen_refind.lock().unwrap().push(u.to_string());
            Ok(Page::Paper {
                pdf: Some((found_pdf.clone(), "1706.03762.pdf".into())),
                cite: paper_cite("Different Title", "10.9999/new", ""),
                page_url: link_url.into(),
            })
        } else {
            fetch(u, g)
        }
    });
    asked.lock().unwrap().clear();
    let r = ok(&c, json!({"cmd": "refind_pdf", "id": id}));
    assert_eq!(r["message"], json!(""));
    assert_eq!(*asked.lock().unwrap(), [link_url]);
    let it = s.item_of(&id).unwrap();
    assert!(!it.link && it.has_original() && it.ext == "pdf" && it.mime == "application/pdf", "{it:?}");
    assert_eq!(it.name, "my paper", "a person's name stays");
    assert_eq!(it.url, link_url);
    assert_eq!(it.tags, vec!["read".to_string()]);
    assert_eq!(it.folders, vec![folder.clone()]);
    assert_eq!(it.cite.as_ref().unwrap().title, "Blocked Paper", "the record's own cite stays");
    assert_eq!(it.cite.as_ref().unwrap().doi, "10.1234/blocked");
    assert_eq!(s.read_file(&id, "original").unwrap(), pdf);
    assert_eq!(s.library().items.len(), 1, "one record, no new item");

    // A peer's fetch_url on a paper link is an explicit retry too (Gleanash Go's button).
    let r = ok(&c, json!({"cmd": "import_url", "url": peer_url}));
    let pid = r["ids"][0].as_str().unwrap().to_string();
    let fetch2 = s.fetcher.lock().unwrap().clone();
    *s.fetcher.lock().unwrap() = Arc::new(move |u: &str, g| {
        if u == peer_url {
            Ok(Page::Paper {
                pdf: Some((b"%PDF-1.4 peer again\n".to_vec(), "peer.pdf".into())),
                cite: paper_cite("Peer Blocked Again", "10.1234/peeragain", ""),
                page_url: peer_url.into(),
            })
        } else {
            fetch2(u, g)
        }
    });
    s.fetch_for_peer(peer_url, &pid).unwrap();
    let it = s.item_of(&pid).unwrap();
    assert!(!it.link && it.has_original() && it.ext == "pdf" && it.name == "Peer Blocked Again", "{it:?}");
    assert_eq!(it.cite.as_ref().unwrap().doi, "10.1234/peeragain");
    ok(&c, json!({"cmd": "close"}));
}

/// `fetch_url` for a paper: filling an address item and making a new paper
/// link item when no PDF was found both succeed.
#[test]
fn a_peer_asks_for_a_paper() {
    let t = Tmp::new("peerpaper");
    let pdf_url = "https://example.org/peer-paper";
    let link_url = "https://example.org/peer-blocked";
    let web = vec![
        (
            pdf_url,
            Page::Paper {
                pdf: Some((b"%PDF-1.4 peer\n".to_vec(), "peer.pdf".into())),
                cite: paper_cite("Peer Paper", "10.1234/peer", ""),
                page_url: pdf_url.into(),
            },
        ),
        (
            link_url,
            Page::Paper {
                pdf: None,
                cite: paper_cite("Peer Blocked", "10.1234/peerblocked", ""),
                page_url: link_url.into(),
            },
        ),
    ];
    let (c, s, asked) = link_library(&t, web);
    let a = s.add_address(pdf_url, None).unwrap();
    s.fetch_for_peer(pdf_url, &a.id).unwrap();
    let it = s.item_of(&a.id).unwrap();
    assert!(!it.link && it.has_original() && it.ext == "pdf" && it.name == "Peer Paper", "{it:?}");
    assert_eq!(it.cite.as_ref().unwrap().doi, "10.1234/peer");
    s.fetch_for_peer(pdf_url, &a.id).unwrap();
    assert_eq!(asked.lock().unwrap().len(), 1, "filled already");

    let b = s.add_address(link_url, None).unwrap();
    s.fetch_for_peer(link_url, &b.id).unwrap();
    let it = s.item_of(&b.id).unwrap();
    assert!(it.link && !it.has_original() && it.name == "Peer Blocked", "{it:?}");
    assert_eq!(it.cite.as_ref().unwrap().doi, "10.1234/peerblocked");
    ok(&c, json!({"cmd": "close"}));
}

/// §3.4: a link item whose address changed gets a new preview; its name only when nobody renamed it, and it stays a
/// link item whatever the new address holds.
#[test]
fn a_changed_link_address_is_fetched_again() {
    let t = Tmp::new("relink");
    let blog = "https://blog.example/post";
    let text = "https://example.com/text";
    let file = "https://example.com/cat.png";
    let web = vec![
        (WATCH, video("A video", 1, WATCH)),
        (OTHER, video("Another", 4, OTHER)),
        (blog, Page::Image(png(2, 40, 30), "og.png".into(), "A post".into())),
        (text, Page::NoImage(String::new())),
        (file, Page::Media(png(3, 20, 10), "cat.png".into())),
    ];
    let (c, s, asked) = link_library(&t, web);
    ok(&c, json!({"cmd": "import_url", "url": WATCH}));
    let id = s.library().items[0].id.clone();
    let edit = |id: &str, url: &str| ok(&c, json!({"cmd": "edit", "ids": [id], "edit": {"url": url}}));
    let item = || s.item_of(&id).unwrap();
    let change = |url: &str| {
        let old = item().fk;
        edit(&id, url);
        assert_eq!(item().fk, old, "the old preview until the new one is here");
        assert_eq!(s.fill_address_items(), 1, "{url}");
        let it = item();
        assert!(it.link && it.fk != old && it.url == url && !it.has_original(), "{it:?}");
        assert_eq!(s.verify_blob(&id, gleanash_sync::BlobKind::Thumb), it.has_thumb.then_some(true), "{url}");
        it
    };
    assert_eq!(change(OTHER).name, "Another");
    // Not a video page any more, a file, a page with nothing: still a link item.
    let it = change(blog);
    assert!(it.name == "A post" && it.width == 40, "{it:?}");
    let it = change(file);
    assert!(it.name == "cat" && it.width == 20, "{it:?}");
    let it = change(text);
    assert!(it.name == "cat" && !it.has_thumb, "no title: the name stays: {it:?}");
    assert_eq!(change(OTHER).name, "Another", "…and is still one it got by itself");
    // Back to an address tried before: fetched again.
    assert_eq!(change(WATCH).name, "A video");

    // A name a person gave stays.
    ok(&c, json!({"cmd": "edit", "ids": [id], "edit": {"name": "mine"}}));
    assert_eq!(change(OTHER).name, "mine");
    assert_eq!(s.link_title(&id), "Another");

    // No answer: the old preview stays, and it is tried again when the address changes.
    let old = item().fk;
    edit(&id, "https://offline.example/a");
    assert_eq!(s.fill_address_items(), 0);
    assert_eq!(item().fk, old);
    asked.lock().unwrap().clear();
    assert_eq!(s.fill_address_items(), 0);
    assert!(asked.lock().unwrap().is_empty(), "once per address");

    // Changed again while downloading: what arrives is not written over the new address.
    edit(&id, blog);
    let me = s.clone();
    let target = id.clone();
    let fetch = s.fetcher.lock().unwrap().clone();
    *s.fetcher.lock().unwrap() = Arc::new(move |u: &str, g| {
        if u == blog {
            me.edit(std::slice::from_ref(&target), &crate::session::ItemEdit { url: Some(WATCH.into()), ..Default::default() }).unwrap();
        }
        fetch(u, g)
    });
    assert_eq!(s.fill_address_items(), 0);
    assert!(item().url == WATCH && item().fk == old, "{:?}", item());
    assert_eq!(s.fill_address_items(), 1);
    assert!(item().url == WATCH && item().fk != old);
    ok(&c, json!({"cmd": "close"}));
}

/// One download fills every record of a merged link.
#[test]
fn a_merged_link_is_fetched_once_for_all_its_records() {
    let t = Tmp::new("mergedlink");
    let (c, s, asked) = link_library(&t, vec![(OTHER, video("Another", 4, OTHER))]);
    let (a, b) = ("0000link000a".to_string(), "0000link000b".to_string());
    for id in [&a, &b] {
        assert!(s.set_link(id, WATCH, "A video", Some(&png(1, 64, 36))).unwrap());
    }
    ok(&c, json!({"cmd": "edit", "ids": [a], "edit": {"url": OTHER}}));
    assert_eq!(s.fill_address_items(), 2);
    assert_eq!(*asked.lock().unwrap(), [OTHER]);
    let it = s.item_of(&a).unwrap();
    assert!(it.members == [a.clone(), b.clone()] && it.name == "Another" && it.url == OTHER, "{it:?}");
    ok(&c, json!({"cmd": "close"}));
}

/// §3.4: a link's address is its content, so only a web address is taken. A media item's is only its source.
#[test]
fn a_link_takes_only_a_web_address() {
    let t = Tmp::new("linkedit");
    let (c, s, asked) = link_library(&t, vec![]);
    let link = "0000link0000".to_string();
    assert!(s.set_link(&link, WATCH, "A video", None).unwrap());
    let address = s.add_address(OTHER, None).unwrap();
    let media = s.add_file(&png(1, 40, 30), "photo.png", None, "").unwrap();
    let refused = tr("http:// 또는 https://로 시작하는 주소를 넣어 주세요");
    for id in [&link, &address.id] {
        let before = s.item_of(id).unwrap().url;
        for bad in ["", "   ", "file:///c:/x.exe", r"C:\x.exe", "javascript:alert(1)", "https://a b"] {
            let e = call(&c, json!({"cmd": "edit", "ids": [id], "edit": {"url": bad, "star": 3}})).unwrap_err();
            assert_eq!(e.message, refused, "edit {bad:?}");
            let e = call(&c, json!({"cmd": "patch", "item": id, "patch": {"url": bad}})).unwrap_err();
            assert_eq!(e.message, refused, "patch {bad:?}");
        }
        let it = s.item_of(id).unwrap();
        assert!(it.url == before && it.star == 0, "nothing of a refused edit is written: {it:?}");
    }
    ok(&c, json!({"cmd": "edit", "ids": [link], "edit": {"url": " HTTPS://example.com/new "}}));
    assert_eq!(s.item_of(&link).unwrap().url, "https://example.com/new");
    // A media item's source: anything, and nothing is asked of the web.
    for url in ["https://x.com/SpaceX/status/1649172873494556679", "a book, page 3", ""] {
        ok(&c, json!({"cmd": "edit", "ids": [media.id], "edit": {"url": url}}));
        assert_eq!(s.item_of(&media.id).unwrap().url, url);
        assert!(!s.item_of(&media.id).unwrap().link);
    }
    let before = asked.lock().unwrap().len();
    assert!(!asked.lock().unwrap().iter().any(|u| u.contains("x.com")), "{before}");
    ok(&c, json!({"cmd": "close"}));
}

/// `fetch_url` from a connected device (§7): the record is filled, or made under the id asked for.
#[test]
fn a_peer_asks_for_a_link() {
    let t = Tmp::new("peerlink");
    let (c, s, asked) = link_library(&t, vec![(SHORT, video("A video", 1, WATCH)), ("https://example.com/text", Page::NoImage("Text".into()))]);
    let a = s.add_address(SHORT, None).unwrap();
    s.fetch_for_peer(SHORT, &a.id).unwrap();
    let it = s.item_of(&a.id).unwrap();
    assert!(it.link && it.url == WATCH && it.name == "A video", "{it:?}");
    s.fetch_for_peer(SHORT, &a.id).unwrap();
    assert_eq!(asked.lock().unwrap().len(), 1, "filled already");
    let n = s.add_address("https://example.com/text", None).unwrap();
    assert_eq!(s.fetch_for_peer("https://example.com/text", &n.id), Err(crate::fetch::not_found()));
    ok(&c, json!({"cmd": "close"}));
}

/// "open with the default app" on a file item writes a copy and hands it to the shell only for a type
/// an app opens; a program, script or shortcut would be run. The extension is a record field any device of the
/// library can write, so it is judged as the copy would have it. (`open_path` starts nothing under test.)
#[test]
fn open_external_refuses_runnable_types_and_writes_no_copy() {
    let t = Tmp::new("open-runnable");
    let (c, fx) = plain_ctl(&t);
    ok(&c, json!({"cmd": "create", "dir": t.0.join("lib"), "name": "Run", "password": "password1"}));
    let add = |name: &str, bytes: Vec<u8>| {
        let p = t.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string()
    };
    for name in ["run.exe", "run.bat", "run.lnk", "run.cmd", "run.hta", "run.js", "run.msi", "run.ps1", "run.EXE", "run.ex e", "page.html", "macro.docm"] {
        let id = add(name, b"MZ not really a program".to_vec());
        let e = call(&c, json!({"cmd": "open_external", "id": id})).unwrap_err();
        assert!(e.message.contains("내보내기"), "{name}: {e:?}");
        assert!(plain_paths(&fx, &id).is_empty(), "{name}: no copy is written");
    }
    assert!(fx.pc.list().is_empty(), "no copy at all");
    for (name, bytes) in [("pic.jpg", png(9, 30, 20)), ("clip.mp4", vec![0xAB; 3000]), ("doc.pdf", b"%PDF-1.4 a document".to_vec())] {
        let id = add(name, bytes);
        ok(&c, json!({"cmd": "open_external", "id": id}));
        let paths = plain_paths(&fx, &id);
        assert_eq!(paths.len(), 1, "{name}: one copy");
        let want = name.rsplit_once('.').unwrap().1;
        assert_eq!(paths[0].extension().and_then(|e| e.to_str()), Some(want), "{name}: {:?}", paths[0]);
    }
}

// ------------------------------------------------------------ dropped and pasted pictures

/// Picture `seed` at any size: the same 8×8 pattern of blocks, so a smaller one is the same picture.
fn scene(seed: u32, w: u32, h: u32) -> image::RgbImage {
    image::RgbImage::from_fn(w, h, |x, y| {
        let v = (x * 8 / w + 8 * (y * 8 / h) + 64 * seed).wrapping_mul(2_654_435_761) >> 24;
        image::Rgb([v as u8, v as u8, (v / 2) as u8])
    })
}

fn encoded(img: &image::RgbImage, format: image::ImageFormat) -> Vec<u8> {
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), format).unwrap();
    out
}

fn png_of(seed: u32, w: u32, h: u32) -> Vec<u8> {
    encoded(&scene(seed, w, h), image::ImageFormat::Png)
}

fn jpeg_of(seed: u32, w: u32, h: u32) -> Vec<u8> {
    encoded(&scene(seed, w, h), image::ImageFormat::Jpeg)
}

fn drop_of(files: &[(&str, &[u8])], url: Option<&str>, src: Option<&str>, folder: Option<&str>) -> Value {
    let files: Vec<Value> = files.iter().map(|(n, b)| json!({"name": n, "data": crate::crypto::b64e(b)})).collect();
    json!({"cmd": "web_drop", "files": files, "url": url, "src": src, "folder": folder})
}

/// The one id an add answers with.
fn added(c: &Control, v: Value) -> String {
    let r = ok(c, v);
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1, "{r}");
    ids[0].as_str().unwrap().to_string()
}

const PAGE: &str = "https://blog.example/post";
const PIC: &str = "https://cdn.example/thumb.jpg";

#[test]
fn the_same_picture_at_another_size_or_compression() {
    use crate::backend::same_picture;
    let a = png_of(1, 640, 480);
    assert!(same_picture(&a, &png_of(1, 160, 120)), "scaled down");
    assert!(same_picture(&a, &jpeg_of(1, 640, 480)), "as JPEG");
    let mut low = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut low, 30).encode_image(&scene(1, 320, 240)).unwrap();
    assert!(same_picture(&a, &low), "scaled and compressed hard");
    assert!(!same_picture(&a, &png_of(2, 640, 480)), "another picture");
    let crop = |x, y, w, h| encoded(&image::imageops::crop_imm(&scene(1, 640, 480), x, y, w, h).to_image(), image::ImageFormat::Png);
    assert!(!same_picture(&a, &crop(0, 0, 440, 480)), "cut at one side: another shape");
    assert!(!same_picture(&a, &crop(80, 60, 480, 360)), "cut all round, the same shape");
    assert!(!same_picture(&a, b"not a picture"));
}

/// The item is there at once with the dragged bytes and nothing is downloaded; a failure, another picture or a
/// smaller one leaves it as it was, silently and once.
#[test]
fn a_dropped_picture_stays_when_nothing_better_comes() {
    let t = Tmp::new("dropstays");
    let web = vec![
        ("https://other.example/a.png", Page::Media(png_of(2, 640, 480), "a.png".into())),
        ("https://small.example/a.png", Page::Media(png_of(1, 80, 60), "a.png".into())),
        ("https://same.example/a.jpg", Page::Media(jpeg_of(1, 160, 120), "a.jpg".into())),
    ];
    let (c, s, asked) = link_library(&t, web);
    for (i, src) in ["https://same.example/a.jpg", "https://offline.example/a.png", "https://other.example/a.png", "https://small.example/a.png"].into_iter().enumerate() {
        let dragged = png_of(1, 160, 120 + i as u32); // another file each time: no merge
        let r = ok(&c, drop_of(&[("cat.png", &dragged)], Some(PAGE), Some(src), None));
        assert_eq!(r["message"], json!(trf!("'{0}'을(를) 추가했습니다", "cat")), "{r}");
        assert!(asked.lock().unwrap().is_empty(), "no network before the item is there");
        let id = r["ids"][0].as_str().unwrap();
        let before = s.item_of(id).unwrap();
        assert!(before.has_original() && !before.link && before.url == src && before.name == "cat" && before.width == 160, "{before:?}");
        assert_eq!(s.run_upgrades(), 0, "{src}");
        assert_eq!(*asked.lock().unwrap(), [src, PAGE], "the picture's address, then the link's");
        let after = s.item_of(id).unwrap();
        assert!(after.fk == before.fk && after.name == "cat", "{after:?}");
        assert_eq!(s.read_file(id, "original").unwrap(), dragged);
        asked.lock().unwrap().clear();
        assert_eq!(s.run_upgrades(), 0);
        assert!(asked.lock().unwrap().is_empty(), "not tried again");
    }
    ok(&c, json!({"cmd": "close"}));
}

/// The same picture, larger (here the link's page, the picture's own address giving what was dragged): the file is
/// replaced under the same id, in the same folder, also while the old one is open; the name follows.
#[test]
fn a_larger_one_replaces_the_dropped_picture() {
    let t = Tmp::new("droplarger");
    let (small, large) = (jpeg_of(1, 160, 120), png_of(1, 640, 480));
    let web = vec![(PIC, Page::Media(small.clone(), "thumb.jpg".into())), (PAGE, Page::Image(large.clone(), "original.php".into(), "A post".into()))];
    let (c, s, _) = link_library(&t, web);
    let ev = c.subscribe();
    ok(&c, json!({"cmd": "folder", "name": "Cats"}));
    let folder = s.library().folders[0].id.clone();
    let id = added(&c, drop_of(&[("cat.jpg", &small)], Some(PAGE), Some(PIC), Some(&folder)));
    let before = s.item_of(&id).unwrap();
    assert_eq!(c.stream(&id, Which::Original, None).unwrap().bytes(), &small[..]); // opened, and kept open
    assert_eq!(s.run_upgrades(), 1);
    wait_event(&ev, 5, |e| matches!(e, Event::Blob { id: x } if *x == id));
    let it = s.item_of(&id).unwrap();
    assert!(it.fk != before.fk && it.width == 640 && it.height == 480 && it.ext == "png", "{it:?}");
    assert!(it.name == "original" && it.url == PIC && it.folders == [folder] && it.added == before.added && s.library().items.len() == 1, "{it:?}");
    assert_eq!(c.stream(&id, Which::Original, None).unwrap().bytes(), &large[..]);
    assert_eq!(s.verify_blob(&id, gleanash_sync::BlobKind::Original), Some(true));
    assert_eq!(s.verify_blob(&id, gleanash_sync::BlobKind::Thumb), Some(true));
    ok(&c, json!({"cmd": "close"}));
}

/// What a person does while it downloads: a new name stays with the better file; a new address means nothing is
/// written; so does the trash.
#[test]
fn a_person_changes_the_item_while_it_downloads() {
    let t = Tmp::new("dropedit");
    let (c, s, _) = link_library(&t, vec![]);
    let during = |s: &Arc<Session>, id: &str, edit: crate::session::ItemEdit| {
        let (me, id) = (s.clone(), id.to_string());
        *s.fetcher.lock().unwrap() = Arc::new(move |_: &str, _| {
            me.edit(std::slice::from_ref(&id), &edit).unwrap();
            Ok(Page::Media(png_of(1, 640, 480), "original.png".into()))
        });
    };
    let drop = |h: u32| added(&c, drop_of(&[("cat.png", &png_of(1, 160, h))], None, Some(PIC), None));

    let id = drop(120);
    during(&s, &id, crate::session::ItemEdit { name: Some("my cat".into()), ..Default::default() });
    assert_eq!(s.run_upgrades(), 1);
    let it = s.item_of(&id).unwrap();
    assert!(it.name == "my cat" && it.width == 640, "{it:?}");

    for (h, edit) in [(121, crate::session::ItemEdit { url: Some(PAGE.into()), ..Default::default() }), (119, crate::session::ItemEdit { trash: Some(true), ..Default::default() })] {
        let id = drop(h);
        let fk = s.item_of(&id).unwrap().fk;
        during(&s, &id, edit);
        assert_eq!(s.run_upgrades(), 0);
        assert_eq!(s.item_of(&id).unwrap().fk, fk);
        assert_eq!(s.read_file(&id, "original").unwrap(), png_of(1, 160, h));
    }
    ok(&c, json!({"cmd": "close"}));
}

/// A video page: a link item with the dragged picture at once; the page's title afterwards. An X photo is a picture.
#[test]
fn a_dropped_video_thumbnail_is_a_link_item() {
    let t = Tmp::new("dropvideo");
    let thumb = png_of(1, 480, 360);
    let page = Page::Link { title: "A video".into(), thumb: Some((png_of(2, 1280, 720), "max.jpg".into())), final_url: WATCH.into() };
    let (c, s, asked) = link_library(&t, vec![(WATCH, page)]);
    let id = added(&c, drop_of(&[("hq.jpg", &thumb)], Some(WATCH), Some("https://i.ytimg.com/vi/M7lc1UVf-VE/hqdefault.jpg"), None));
    assert!(asked.lock().unwrap().is_empty());
    let v = s.item_of(&id).unwrap();
    assert!(v.link && v.has_thumb && !v.has_original() && v.url == WATCH && v.name == WATCH && v.width == 480, "{v:?}");
    assert_eq!(s.run_upgrades(), 1);
    assert_eq!(*asked.lock().unwrap(), [WATCH]);
    let it = s.item_of(&id).unwrap();
    // The page's picture is another one: the dragged one stays as the preview.
    assert!(it.link && it.name == "A video" && it.url == WATCH && it.width == 480 && s.link_title(&id) == "A video", "{it:?}");
    assert_eq!(s.verify_blob(&id, gleanash_sync::BlobKind::Thumb), Some(true));

    // A photo in an X post is a picture; a video of one a link.
    let post = "https://x.com/SpaceX/status/1960812698037518540/photo/1";
    let id = added(&c, drop_of(&[("a.jpg", &jpeg_of(3, 90, 60))], Some(post), Some("https://pbs.twimg.com/media/a.jpg"), None));
    assert!(!s.item_of(&id).unwrap().link);
    let post = "https://x.com/SpaceX/status/1960812698037518541";
    let id = added(&c, drop_of(&[("v.jpg", &jpeg_of(4, 90, 60))], Some(post), Some("https://pbs.twimg.com/amplify_video_thumb/1/a.jpg"), None));
    assert!(s.item_of(&id).unwrap().link);
    ok(&c, json!({"cmd": "close"}));
}

/// Ctrl+V of a web picture: in at once as pasted; the file at its address (the same size is enough, as the pasted
/// PNG is our own) replaces it afterwards, here by the background thread. An animation is never made a still.
#[test]
fn a_pasted_picture_is_in_before_its_original_is_downloaded() {
    let t = Tmp::new("pasteweb");
    let original = jpeg_of(1, 64, 48);
    let (c, s, asked) = link_library(&t, vec![("https://cdn.example/cat.jpg", Page::Media(original.clone(), "cat.jpg".into()))]);
    let rgba = image::DynamicImage::ImageRgb8(scene(1, 64, 48)).to_rgba8().into_raw();
    let paste = json!({"cmd": "paste_image", "width": 64, "height": 48, "rgba": crate::crypto::b64e(&rgba), "source": "https://cdn.example/cat.jpg"});
    let r = ok(&c, paste);
    assert!(asked.lock().unwrap().is_empty());
    let id = r["ids"][0].as_str().unwrap().to_string();
    let it = s.item_of(&id).unwrap();
    assert!(it.ext == "png" && it.url == "https://cdn.example/cat.jpg" && r["message"] == json!(trf!("'{0}'을(를) 붙여넣었습니다", it.name)), "{it:?} {r}");
    // The thread this time: the next add starts it.
    s.auto_fill.store(true, std::sync::atomic::Ordering::Relaxed);
    added(&c, drop_of(&[("b.png", &png_of(5, 30, 30))], None, Some("https://offline.example/b.png"), None));
    wait_until(10, "the original replaces the pasted picture", || s.item_of(&id).is_some_and(|i| i.ext == "jpg" && i.name == "cat"));
    assert_eq!(s.read_file(&id, "original").unwrap(), original);

    // A GIF of two frames stays, however large the still at its address is.
    let mut gif = vec![];
    {
        let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
        for seed in [1, 2] {
            e.encode_frame(image::Frame::new(image::DynamicImage::ImageRgb8(scene(seed, 64, 48)).to_rgba8())).unwrap();
        }
    }
    s.auto_fill.store(false, std::sync::atomic::Ordering::Relaxed);
    *s.fetcher.lock().unwrap() = Arc::new(|_: &str, _| Ok(Page::Media(png_of(1, 640, 480), "still.png".into())));
    let id = added(&c, drop_of(&[("move.gif", &gif)], None, Some(PIC), None));
    assert_eq!(s.run_upgrades(), 0);
    assert_eq!(s.read_file(&id, "original").unwrap(), gif);
    ok(&c, json!({"cmd": "close"}));
}

/// A GIF on a web page copied with "Copy image": the clipboard holds a still of the frame shown at that moment, not
/// the first one. The GIF at its address replaces it, so the viewer plays it; a GIF none of whose frames is the
/// pasted picture does not.
#[test]
fn a_pasted_frame_of_a_gif_becomes_the_gif() {
    let t = Tmp::new("pastegif");
    let gif_of = |seeds: &[u32]| {
        let mut gif = vec![];
        {
            let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
            e.set_repeat(image::codecs::gif::Repeat::Infinite).unwrap();
            for seed in seeds {
                e.encode_frame(image::Frame::new(image::DynamicImage::ImageRgb8(scene(*seed, 64, 48)).to_rgba8())).unwrap();
            }
        }
        gif
    };
    let (gif, other) = (gif_of(&[1, 2, 3]), gif_of(&[4, 5]));
    let web = vec![("https://cdn.example/move.gif", Page::Media(gif.clone(), "move.gif".into())), ("https://cdn.example/other.gif", Page::Media(other, "other.gif".into()))];
    let (c, s, _) = link_library(&t, web);
    let paste = |seed: u32, source: &str| {
        let rgba = image::DynamicImage::ImageRgb8(scene(seed, 64, 48)).to_rgba8().into_raw();
        let r = ok(&c, json!({"cmd": "paste_image", "width": 64, "height": 48, "rgba": crate::crypto::b64e(&rgba), "source": source}));
        r["ids"][0].as_str().unwrap().to_string()
    };
    // The second frame was on screen.
    let id = paste(2, "https://cdn.example/move.gif");
    assert_eq!(s.item_of(&id).unwrap().ext, "png");
    assert_eq!(s.run_upgrades(), 1);
    let it = s.item_of(&id).unwrap();
    assert!(it.ext == "gif" && it.mime == "image/gif" && it.name == "move" && it.width == 64 && it.height == 48, "{it:?}");
    assert_eq!(s.read_file(&id, "original").unwrap(), gif);
    // Another animation at the address: the pasted picture stays.
    let id = paste(2, "https://cdn.example/other.gif");
    assert_eq!(s.run_upgrades(), 0);
    assert_eq!(s.item_of(&id).unwrap().ext, "png");
    ok(&c, json!({"cmd": "close"}));
}

/// Names the browser did not give, several files, a file already there, a drag of addresses only, bad bytes.
#[test]
fn web_drop_names_merges_and_addresses_only() {
    let t = Tmp::new("dropmisc");
    let (c, s, asked) = link_library(&t, vec![(PIC, Page::Media(png_of(1, 640, 480), "thumb.jpg".into()))]);
    let (a, b) = (jpeg_of(1, 160, 120), png_of(2, 40, 40));
    let r = ok(&c, drop_of(&[("image.png", &a), ("", &b)], None, None, None));
    assert_eq!(r["message"], json!(trf!("{0}개를 추가했습니다", 2)), "{r}");
    let pasted = crate::clip::pasted_name();
    let stem = pasted.split(' ').next().unwrap();
    for (i, ext) in [(0, "jpg"), (1, "png")] {
        let it = s.item_of(r["ids"][i].as_str().unwrap()).unwrap();
        assert!(it.name.starts_with(stem) && it.ext == ext && it.url.is_empty(), "{it:?}");
    }
    assert_eq!(s.run_upgrades(), 0, "no address, nothing to look at");

    // Already in the library: merged into that entry, which is not looked up (it was the person's already).
    let r = ok(&c, drop_of(&[("a.jpg", &a)], None, Some(PIC), None));
    assert_eq!(r["message"], json!(tr("이미 스크랩북에 있어 합쳤습니다")), "{r}");
    assert_eq!(s.run_upgrades(), 0);
    assert!(asked.lock().unwrap().is_empty() && s.library().items.len() == 2);

    // No bytes: downloaded, as an address would be.
    let id = added(&c, drop_of(&[], Some(PAGE), Some(PIC), None));
    assert_eq!(*asked.lock().unwrap(), [PIC]);
    assert_eq!(s.item_of(&id).unwrap().width, 640);
    // Only web addresses are kept.
    let id = added(&c, drop_of(&[("c.png", &png_of(3, 20, 20))], Some("file:///c:/c.png"), Some("data:image/png;base64,AAAA"), None));
    assert!(s.item_of(&id).unwrap().url.is_empty());
    assert_eq!(call(&c, json!({"cmd": "web_drop", "files": [{"data": "***"}]})).unwrap_err().code, "bad_request");
    assert!(call(&c, json!({"cmd": "web_drop"})).is_err());
    ok(&c, json!({"cmd": "close"}));
}

/// A drag out that hands over file promises (macOS): what is offered, and what the receiver's ask writes.
/// Nothing is decrypted before the ask, and the ask leaves no temp copy.
#[test]
fn a_file_promise_writes_the_original_at_the_receivers_folder_under_its_name() {
    let t = Tmp::new("promise");
    let (c, fx) = plain_ctl(&t);
    let ids = plain_library(&c, &t, 2);
    let s = c.session().unwrap();
    // A link: no file, only an address (a fetch in a test would go to the web).
    *s.fetcher.lock().unwrap() = std::sync::Arc::new(|_, _| Err("offline".into()));
    let link = "0000link0000".to_string();
    assert!(s.set_link(&link, "https://example.com/a?x=1&y=2", "A <post>", Some(&png(9, 64, 36))).unwrap());

    let all = vec![ids[0].clone(), ids[1].clone(), link.clone()];
    let ps = c.drag_promises(&all).unwrap();
    assert_eq!(ps.iter().map(|p| p.file_name.as_str()).collect::<Vec<_>>(), ["p0.png", "p1.png", "A _post_.webloc"], "{ps:?}");
    assert_eq!(ps.iter().map(|p| p.ext.as_str()).collect::<Vec<_>>(), ["png", "png", "webloc"]);
    assert_eq!(ps.iter().map(|p| p.url.clone()).collect::<Vec<_>>(), [None, None, Some("https://example.com/a?x=1&y=2".to_string())]);
    assert!(fx.pc.list().is_empty(), "offering a promise decrypts nothing");

    // The receiver asks: its folder, the promised name; the bytes are the original's.
    let dir = t.0.join("receiver");
    std::fs::create_dir_all(&dir).unwrap();
    let written = c.write_promise(&ids[0], &dir.join("p0.png")).unwrap();
    assert_eq!(written, dir.join("p0.png"));
    assert_eq!(std::fs::read(&written).unwrap(), std::fs::read(t.0.join("p0.png")).unwrap(), "the original's bytes");
    assert!(fx.pc.list().is_empty(), "no temp copy: the file goes straight to the receiver");

    // A name that is taken (not empty): the next free one, the way Finder numbers.
    let again = c.write_promise(&ids[0], &dir.join("p0.png")).unwrap();
    let third = c.write_promise(&ids[0], &dir.join("p0.png")).unwrap();
    assert_eq!((again, third), (dir.join("p0 2.png"), dir.join("p0 3.png")));
    // An empty file there (a placeholder the receiver made) is written into.
    std::fs::write(dir.join("p1.png"), b"").unwrap();
    assert_eq!(c.write_promise(&ids[1], &dir.join("p1.png")).unwrap(), dir.join("p1.png"));
    assert_eq!(std::fs::read(dir.join("p1.png")).unwrap(), std::fs::read(t.0.join("p1.png")).unwrap());

    // A link: a property list with the address, `&` written as an entity.
    let w = c.write_promise(&link, &dir.join("A _post_.webloc")).unwrap();
    let text = std::fs::read_to_string(&w).unwrap();
    assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC"), "{text}");
    assert!(text.contains("<key>URL</key>\n\t<string>https://example.com/a?x=1&amp;y=2</string>"), "{text}");
    assert!(text.ends_with("</dict>\n</plist>\n"));

    // An item the library does not show (gone or hidden since the offer, e.g. a locked folder shut): refused, and
    // nothing is left at the destination.
    let gone = dir.join("gone.png");
    assert!(c.write_promise("0000nothere0", &gone).is_err() && !gone.exists());
    ok(&c, json!({"cmd": "close"}));
}

#[test]
fn a_webloc_holds_only_a_web_address() {
    let ok_ = |u: &str| crate::export::webloc(u).map(|b| String::from_utf8(b).unwrap());
    assert!(ok_("https://example.com/").unwrap().contains("<string>https://example.com/</string>"));
    assert_eq!(ok_("file:///etc/passwd"), None);
    assert_eq!(ok_("https://example.com/\n<key>x</key>"), None);
    assert_eq!(ok_("/Users/x/file"), None);
    assert!(ok_("https://example.com/?a=<b>&c").is_none_or(|t| !t.contains("<b>")), "markup is escaped");
}

/// `backup_pin` pins and releases a dated copy; what is not a copy is `bad_request`.
#[test]
fn backup_pin_command() {
    let t = Tmp::new("backup-pin");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let p = t.0.join("a.png");
    std::fs::write(&p, png(10, 40, 30)).unwrap();
    ok(&c, json!({"cmd": "add", "path": p}));
    assert!(call(&c, json!({"cmd": "backup_pin", "day": "2026-12-11", "pinned": true})).is_err(), "no backup folder yet");
    std::fs::create_dir_all(t.0.join("usb")).unwrap();
    ok(&c, json!({"cmd": "set_backup", "dest": t.0.join("usb").join("backup"), "every": "off"}));
    let last = ok(&c, json!({"cmd": "backup_now"}));
    assert_eq!(last["ok"], json!(true), "{last}");
    assert_eq!(last["pinned"], json!(""), "an ordinary backup pins nothing: {last}");
    let day = last["gen"].as_str().unwrap().to_string();
    assert_eq!(ok(&c, json!({"cmd": "backup_pin", "day": day, "pinned": true})), json!({"day": day, "pinned": true, "until": 0}));
    assert_eq!(ok(&c, json!({"cmd": "backup_pin", "day": day, "pinned": false})), json!({"day": day, "pinned": false, "until": 0}));
    assert!(call(&c, json!({"cmd": "backup_pin", "day": "1999-01-01", "pinned": true})).is_err(), "no copy of that day");
    assert!(call(&c, json!({"cmd": "backup_pin", "day": "../x", "pinned": true})).is_err());
    ok(&c, json!({"cmd": "close"}));
}

/// `backup_generations` lists the dated copies with their pins; none before a backup; `sync_status` carries
/// `relay_resting`.
#[test]
fn backup_generations_command() {
    let t = Tmp::new("backup-gens");
    let c = ctl(&t);
    assert!(call(&c, json!({"cmd": "backup_generations"})).is_err(), "no library open");
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"}));
    let p = t.0.join("a.png");
    std::fs::write(&p, png(10, 40, 30)).unwrap();
    ok(&c, json!({"cmd": "add", "path": p}));
    assert_eq!(ok(&c, json!({"cmd": "backup_generations"})), json!([]), "no folder chosen");
    std::fs::create_dir_all(t.0.join("usb")).unwrap();
    ok(&c, json!({"cmd": "set_backup", "dest": t.0.join("usb").join("backup"), "every": "off"}));
    assert_eq!(ok(&c, json!({"cmd": "backup_generations"})), json!([]), "nothing backed up yet");
    let last = ok(&c, json!({"cmd": "backup_now"}));
    assert_eq!(last["ok"], json!(true), "{last}");
    let day = last["gen"].as_str().unwrap().to_string();
    let g = ok(&c, json!({"cmd": "backup_generations"}));
    assert_eq!(g.as_array().unwrap().len(), 1, "{g}");
    assert_eq!((g[0]["day"].as_str(), g[0]["docs"].as_u64(), g[0]["pinned"].clone(), g[0]["until"].as_u64()), (Some(day.as_str()), last["docs"].as_u64(), json!(false), Some(0)), "{g}");
    assert!(g[0]["at"].as_u64().unwrap() > 0, "{g}");
    ok(&c, json!({"cmd": "backup_pin", "day": day, "pinned": true}));
    let g = ok(&c, json!({"cmd": "backup_generations"}));
    assert_eq!((g[0]["pinned"].clone(), g[0]["until"].as_u64()), (json!(true), Some(0)), "{g}");
    ok(&c, json!({"cmd": "backup_pin", "day": day, "pinned": false}));
    assert_eq!(ok(&c, json!({"cmd": "backup_generations"}))[0]["pinned"], json!(false));
    assert_eq!(ok(&c, json!({"cmd": "sync_status"}))["relay_resting"], json!(false));
    ok(&c, json!({"cmd": "close"}));
}

// ------------------------------------------------------------ date taken

const TAKEN_EXIF_MS: i64 = 1_714_606_200_000;
const TAKEN_APPLE_MS: i64 = 1_710_498_030_250;

fn taken_box(ty: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + payload.len());
    v.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    v.extend_from_slice(ty);
    v.extend_from_slice(payload);
    v
}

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
    // IFD0: one ExifIFDPointer (0x8769).
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x8769u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&exif_off.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    // The Exif IFD.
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

fn exif_heif(date: &str, offset: Option<&str>) -> Vec<u8> {
    let tiff = exif_tiff_le(date, offset);
    let ftyp = taken_box(b"ftyp", b"mif1\0\0\0\0mif1");
    let mut exif_payload = Vec::new();
    exif_payload.extend_from_slice(&6u32.to_be_bytes());
    exif_payload.extend_from_slice(b"Exif\0\0");
    exif_payload.extend_from_slice(&tiff);
    let make_meta = |mdat_payload_off: u32| -> Vec<u8> {
        let mut infe_payload = Vec::new();
        infe_payload.extend_from_slice(&[2, 0, 0, 0]);
        infe_payload.extend_from_slice(&1u16.to_be_bytes());
        infe_payload.extend_from_slice(&0u16.to_be_bytes());
        infe_payload.extend_from_slice(b"Exif");
        let infe = taken_box(b"infe", &infe_payload);
        let mut iinf_payload = Vec::new();
        iinf_payload.extend_from_slice(&[0, 0, 0, 0]);
        iinf_payload.extend_from_slice(&1u16.to_be_bytes());
        iinf_payload.extend_from_slice(&infe);
        let iinf = taken_box(b"iinf", &iinf_payload);
        let mut iloc_payload = Vec::new();
        iloc_payload.extend_from_slice(&[0, 0, 0, 0]);
        iloc_payload.push(0x44);
        iloc_payload.push(0x00);
        iloc_payload.extend_from_slice(&1u16.to_be_bytes());
        iloc_payload.extend_from_slice(&1u16.to_be_bytes());
        iloc_payload.extend_from_slice(&0u16.to_be_bytes());
        iloc_payload.extend_from_slice(&1u16.to_be_bytes());
        iloc_payload.extend_from_slice(&mdat_payload_off.to_be_bytes());
        iloc_payload.extend_from_slice(&(exif_payload.len() as u32).to_be_bytes());
        let iloc = taken_box(b"iloc", &iloc_payload);
        let mut meta_payload = Vec::new();
        meta_payload.extend_from_slice(&[0, 0, 0, 0]);
        meta_payload.extend_from_slice(&iinf);
        meta_payload.extend_from_slice(&iloc);
        taken_box(b"meta", &meta_payload)
    };
    let meta_len = make_meta(0).len();
    let meta = make_meta((ftyp.len() + meta_len + 8) as u32);
    let mdat = taken_box(b"mdat", &exif_payload);
    let mut out = Vec::new();
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&meta);
    out.extend_from_slice(&mdat);
    out
}

fn mp4_with_creationdate(s: &str) -> Vec<u8> {
    let ftyp = taken_box(b"ftyp", b"isom\0\0\0\0isommp41");
    let mut hdlr_payload = Vec::new();
    hdlr_payload.extend_from_slice(&[0u8; 8]);
    hdlr_payload.extend_from_slice(b"mdta");
    hdlr_payload.push(0);
    let hdlr = taken_box(b"hdlr", &hdlr_payload);
    let name = b"com.apple.quicktime.creationdate";
    let mut keys_payload = Vec::new();
    keys_payload.extend_from_slice(&[0, 0, 0, 0]);
    keys_payload.extend_from_slice(&1u32.to_be_bytes());
    keys_payload.extend_from_slice(&((8 + name.len()) as u32).to_be_bytes());
    keys_payload.extend_from_slice(b"mdta");
    keys_payload.extend_from_slice(name);
    let keys = taken_box(b"keys", &keys_payload);
    let mut data_payload = Vec::new();
    data_payload.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
    data_payload.extend_from_slice(s.as_bytes());
    let data = taken_box(b"data", &data_payload);
    let item = taken_box(&1u32.to_be_bytes(), &data);
    let ilst = taken_box(b"ilst", &item);
    let mut meta_payload = Vec::new();
    meta_payload.extend_from_slice(&[0, 0, 0, 0]);
    meta_payload.extend_from_slice(&hdlr);
    meta_payload.extend_from_slice(&keys);
    meta_payload.extend_from_slice(&ilst);
    let meta = taken_box(b"meta", &meta_payload);
    let moov = taken_box(b"moov", &meta);
    let mut out = Vec::new();
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out
}

fn mp4_with_mvhd(utc_ms: i64) -> Vec<u8> {
    let secs = (utc_ms / 1000 + 2_082_844_800) as u32;
    let mut p = Vec::new();
    p.extend_from_slice(&[0, 0, 0, 0]);
    p.extend_from_slice(&secs.to_be_bytes());
    p.extend_from_slice(&secs.to_be_bytes());
    let mvhd = taken_box(b"mvhd", &p);
    let moov = taken_box(b"moov", &mvhd);
    let ftyp = taken_box(b"ftyp", b"isom\0\0\0\0isom");
    let mut out = Vec::new();
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out
}

fn list_items(c: &Control) -> Vec<Value> {
    ok(c, json!({"cmd": "list", "query": {"view": "all"}, "limit": 100}))["items"].as_array().unwrap().clone()
}

fn by_name<'a>(all: &'a [Value], name: &str) -> &'a Value {
    all.iter().find(|i| i["name"] == name).unwrap_or_else(|| panic!("no item {name}: {all:?}"))
}

#[test]
fn adding_files_fills_the_date_taken() {
    let t = Tmp::new("taken-add");
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "Dates", "password": "password1"}));
    let jpg = exif_jpeg("2024:05:01 23:30:00", Some("+09:00"));
    let heic = exif_heif("2024:05:01 23:30:00", Some("+09:00"));
    let mp4 = mp4_with_creationdate("2024-03-15T10:20:30.250+09:00");
    let mvhd = mp4_with_mvhd(1_704_067_200_000);
    let add = |name: &str, bytes: &[u8]| {
        let p = t.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        ok(&c, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string()
    };
    let item = |id: &str| ok(&c, json!({"cmd": "item", "id": id}));

    let id = add("photo.jpg", &jpg);
    let v = item(&id);
    assert_eq!((v["taken"].as_i64(), v["taken_off"].as_i64()), (Some(TAKEN_EXIF_MS), Some(540)), "{v}");
    let id = add("photo.heic", &heic);
    let v = item(&id);
    assert_eq!((v["taken"].as_i64(), v["taken_off"].as_i64()), (Some(TAKEN_EXIF_MS), Some(540)), "{v}");
    let id = add("movie.mp4", &mp4);
    let v = item(&id);
    assert_eq!((v["taken"].as_i64(), v["taken_off"].as_i64()), (Some(TAKEN_APPLE_MS), Some(540)), "{v}");
    let id = add("clock.mp4", &mvhd);
    let v = item(&id);
    let off = v["taken_off"].as_i64().expect("mvhd offset");
    let taken = v["taken"].as_i64().expect("mvhd taken");
    assert!((-12 * 60..=14 * 60).contains(&off), "{v}");
    assert_eq!(taken - off * 60_000, 1_704_067_200_000, "{v}");

    // In memory too (a dropped or downloaded file): the explorer answers from the slice.
    let s = c.session().unwrap();
    let mvhd_mem = mp4_with_mvhd(1_709_000_000_000);
    let it = s.add_file(&mvhd_mem, "mem-clock.mp4", None, "").unwrap();
    let off = it.taken_off.expect("mvhd offset");
    assert_eq!(it.taken - off as i64 * 60_000, 1_709_000_000_000, "{it:?}");

    // No metadata date: neither field is written.
    let id = add("plain.png", &png(7, 20, 10));
    let v = item(&id);
    assert!(v.get("taken").is_none() && v.get("taken_off").is_none(), "{v}");
    ok(&c, json!({"cmd": "close"}));
}

#[test]
fn folder_import_fills_the_date_taken() {
    let t = Tmp::new("taken-folder");
    let root = t.0.join("Pictures");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("exif.jpg"), exif_jpeg("2024:05:01 23:30:00", Some("+09:00"))).unwrap();
    std::fs::write(root.join("heic.heic"), exif_heif("2024:05:01 23:30:00", Some("+09:00"))).unwrap();
    std::fs::write(root.join("movie.mp4"), mp4_with_creationdate("2024-03-15T10:20:30.250+09:00")).unwrap();
    std::fs::write(root.join("plain.png"), png(11, 16, 12)).unwrap();
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "D", "password": "password1"}));
    let r = ok(&c, json!({"cmd": "folder_import", "path": root}));
    assert_eq!((r["added"].as_u64(), r["failed"].as_u64(), r["stopped"].as_str()), (Some(4), Some(0), Some("")), "{r}");
    let all = list_items(&c);
    for name in ["exif", "heic"] {
        let v = by_name(&all, name);
        assert_eq!((v["taken"].as_i64(), v["taken_off"].as_i64()), (Some(TAKEN_EXIF_MS), Some(540)), "{name}: {v}");
    }
    let v = by_name(&all, "movie");
    assert_eq!((v["taken"].as_i64(), v["taken_off"].as_i64()), (Some(TAKEN_APPLE_MS), Some(540)), "{v}");
    let v = by_name(&all, "plain");
    assert!(v.get("taken").is_none() && v.get("taken_off").is_none(), "{v}");
    ok(&c, json!({"cmd": "close"}));
}

#[test]
fn eagle_import_fills_the_date_taken() {
    let t = Tmp::new("taken-eagle");
    let root = t.0.join("Made.library");
    std::fs::create_dir_all(root.join("images")).unwrap();
    let meta = json!({"folders": [], "smartFolders": [], "quickAccess": [], "tagsGroups": [], "applicationVersion": "4.0.0"});
    std::fs::write(root.join("metadata.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
    let item = |id: &str, name: &str, ext: &str, bytes: &[u8]| {
        let d = root.join("images").join(format!("{id}.info"));
        std::fs::create_dir_all(&d).unwrap();
        let meta = json!({
            "id": id, "name": name, "size": bytes.len(), "btime": 1_600_000_000_000i64, "mtime": 1_600_000_000_000i64,
            "ext": ext, "tags": [], "folders": [], "isDeleted": false, "url": "", "annotation": "",
            "modificationTime": 1_600_000_000_000i64, "lastModified": 1_600_000_000_000i64,
        });
        std::fs::write(d.join("metadata.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        std::fs::write(d.join(format!("{name}.{ext}")), bytes).unwrap();
    };
    item("EAGLEEXIF001", "photo", "jpg", &exif_jpeg("2024:05:01 23:30:00", Some("+09:00")));
    item("EAGLEMP40001", "movie", "mp4", &mp4_with_creationdate("2024-03-15T10:20:30.250+09:00"));
    item("EAGLEPLAIN1", "plain", "png", &png(12, 16, 12));
    let c = ctl(&t);
    ok(&c, json!({"v": 1, "cmd": "create", "dir": t.0.join("lib"), "name": "E", "password": "password1"}));
    let o = ok(&c, json!({"cmd": "eagle_import", "path": root}));
    assert_eq!((o["added"].as_u64(), o["failed"].as_u64(), o["stopped"].as_str()), (Some(3), Some(0), Some("")), "{o}");
    let all = list_items(&c);
    let v = by_name(&all, "photo");
    assert_eq!((v["taken"].as_i64(), v["taken_off"].as_i64()), (Some(TAKEN_EXIF_MS), Some(540)), "{v}");
    let v = by_name(&all, "movie");
    assert_eq!((v["taken"].as_i64(), v["taken_off"].as_i64()), (Some(TAKEN_APPLE_MS), Some(540)), "{v}");
    let v = by_name(&all, "plain");
    assert!(v.get("taken").is_none() && v.get("taken_off").is_none(), "{v}");
    ok(&c, json!({"cmd": "close"}));
}

#[test]
fn an_address_only_item_gets_the_date_taken_when_filled() {
    let t = Tmp::new("taken-address");
    let jpg = exif_jpeg("2024:05:01 23:30:00", Some("+09:00"));
    let web = vec![("https://example.com/photo.jpg", Page::Media(jpg, "photo.jpg".into()))];
    let (c, s, _) = link_library(&t, web);
    let a = s.add_address("https://example.com/photo.jpg", None).unwrap();
    assert!(a.taken == 0 && a.taken_off.is_none());
    assert_eq!(s.fill_address_items(), 1);
    let it = s.item_of(&a.id).unwrap();
    assert!(!it.link && it.has_original(), "{it:?}");
    assert_eq!((it.taken, it.taken_off), (TAKEN_EXIF_MS, Some(540)), "{it:?}");
    ok(&c, json!({"cmd": "close"}));
}
