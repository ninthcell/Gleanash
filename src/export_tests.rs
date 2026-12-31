//! Export and import formats: every format
//! round-trips (exported, imported again, the same fields and contents),
//! a wrong password writes nothing, a damaged or cut archive is refused, a
//! stopped export leaves nothing, and importing the same thing again adds
//! nothing.

use super::*;
use crate::archive;
use crate::control::{Control, Options as CtlOptions};
use serde_json::json;
use std::sync::Arc;

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join("gleanash-export-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    fn dir(&self, name: &str) -> PathBuf {
        let d = self.0.join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        for _ in 0..30 {
            let _ = std::fs::remove_dir_all(&self.0);
            if !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

const PW: &str = "password1";
/// The password of an archive: its own, not the library's.
const APW: &str = "archive-pw-1";
const LOCK_PW: &str = "folder-pw-1";

fn picture(seed: u8, w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([seed, (x * 7 + seed as u32) as u8, (y * 5) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn ok(c: &Control, v: Value) -> Value {
    let what = v.to_string();
    c.handle_value(v).unwrap_or_else(|e| panic!("{what}: {e:?}"))
}

/// A new library in `<t>/<name>` with its own app data.
fn library(t: &Tmp, name: &str) -> Arc<Control> {
    let c = Control::owned(CtlOptions { app: t.dir(&format!("{name}-app")), sync: false, dpapi: false, relay: None, roles: false });
    ok(&c, json!({"cmd": "create", "dir": t.0.join(name), "name": name, "password": PW}));
    c
}

fn items(c: &Control, view: &str) -> Vec<Value> {
    ok(c, json!({"cmd": "list", "query": {"view": view}, "limit": 1000}))["items"].as_array().unwrap().clone()
}

fn folders(c: &Control) -> Vec<Value> {
    ok(c, json!({"cmd": "folders"})).as_array().unwrap().clone()
}

/// A folder's path of names ("Travel/Sea").
fn folder_path(fs: &[Value], id: &str) -> String {
    let mut parts = vec![];
    let mut cur = Some(id.to_string());
    while let Some(i) = cur {
        let Some(f) = fs.iter().find(|f| f["id"] == i.as_str()) else { break };
        parts.push(f["name"].as_str().unwrap().to_string());
        cur = f["parent"].as_str().map(String::from);
    }
    parts.reverse();
    parts.join("/")
}

/// What should survive a format, by item name: sorted tags, folder paths,
/// star, note, address, added, trashed, size.
fn view(c: &Control, view_name: &str) -> BTreeMap<String, Value> {
    let fs = folders(c);
    items(c, view_name)
        .into_iter()
        .map(|i| {
            let mut tags: Vec<String> = serde_json::from_value(i["tags"].clone()).unwrap_or_default();
            tags.sort();
            let mut paths: Vec<String> = i["folders"].as_array().into_iter().flatten().map(|f| folder_path(&fs, f.as_str().unwrap())).collect();
            paths.sort();
            (i["name"].as_str().unwrap().to_string(), json!({"tags": tags, "folders": paths, "star": i["star"], "annotation": i["annotation"], "url": i["url"], "added": i["added"], "size": i["size"], "ext": i["ext"]}))
        })
        .collect()
}

fn add(c: &Control, t: &Tmp, name: &str, bytes: &[u8], folder: Option<&str>) -> String {
    let src = t.dir("src").join(name);
    std::fs::write(&src, bytes).unwrap();
    ok(c, json!({"cmd": "add", "path": src, "folder": folder})).as_str().unwrap().to_string()
}

fn folder(c: &Control, name: &str, parent: Option<&str>) -> String {
    ok(c, json!({"cmd": "folder", "name": name, "parent": parent}));
    let fs = folders(c);
    fs.iter().find(|f| f["name"] == name && f["parent"].as_str() == parent).unwrap()["id"].as_str().unwrap().to_string()
}

/// The standard library: nested folders, an item in two folders, fields of
/// every kind, a trashed item, a locked folder (open) with one item.
struct Std {
    c: Arc<Control>,
    locked: String,
}

fn standard(t: &Tmp, name: &str) -> Std {
    let c = library(t, name);
    let travel = folder(&c, "Travel", None);
    let sea = folder(&c, "Sea", Some(&travel));
    let other = folder(&c, "Other", None);
    let a = add(&c, t, "alpha.png", &picture(10, 64, 48), Some(&sea));
    ok(&c, json!({"cmd": "patch", "item": a, "patch": {"tags": ["sky", "blue"], "star": 4, "annotation": "note for alpha", "url": "https://example.com/alpha", "folders": [sea, other]}}));
    let b = add(&c, t, "bravo.png", &picture(20, 50, 80), Some(&travel));
    ok(&c, json!({"cmd": "patch", "item": b, "patch": {"tags": ["sea"], "star": 2}}));
    let ch = add(&c, t, "charlie.png", &picture(30, 30, 30), None);
    ok(&c, json!({"cmd": "patch", "item": ch, "patch": {"tags": ["c"]}}));
    // Same name as alpha, other content, other folder: a name clash only in a flat folder.
    let d = add(&c, t, "alpha.jpg.png", &picture(35, 20, 20), Some(&sea));
    ok(&c, json!({"cmd": "patch", "item": d, "patch": {"name": "delta"}}));
    let e = add(&c, t, "echo.png", &picture(40, 40, 40), None);
    ok(&c, json!({"cmd": "batch", "req": {"ids": [e], "action": "trash"}}));
    let locked = folder(&c, "Private", None);
    add(&c, t, "foxtrot.png", &picture(50, 40, 40), Some(&locked));
    ok(&c, json!({"cmd": "lock", "folder": locked, "pw": LOCK_PW}));
    Std { c, locked }
}

fn export(c: &Control, dir: &Path, format: &str, extra: Value) -> Value {
    let mut v = json!({"cmd": "export_library", "dir": dir, "format": format});
    if format == "archive" {
        v["archive_password"] = json!(APW);
        v["archive_password2"] = json!(APW);
    }
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    ok(c, v)
}

fn vector(c: &Control) -> String {
    let s = c.session().unwrap();
    let v = s.store().with(|r| format!("{:?}", r.vector()));
    v
}

/// Every file under `d`, relative, sorted.
fn listing(d: &Path) -> Vec<String> {
    fn walk(root: &Path, d: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                walk(root, &e.path(), out);
            } else {
                out.push(e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut v = vec![];
    walk(d, d, &mut v);
    v.sort();
    v
}

/// The `.part` names directly in `d`.
fn parts(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".part")).collect();
    v.sort();
    v
}

// ---------------------------------------------------------------- E1 → I1

#[test]
fn eagle_export_round_trips_through_the_eagle_import() {
    let t = Tmp::new("eagle");
    let a = standard(&t, "A");
    let out = t.dir("out");
    let p = ok(&a.c, json!({"cmd": "export_probe", "format": "eagle", "include_deleted": true}));
    assert_eq!((p["items"].as_u64(), p["trashed"].as_u64(), p["locked_closed"].as_u64()), (Some(6), Some(1), Some(0)), "{p}");
    let o = export(&a.c, &out, "eagle", json!({"include_deleted": true}));
    assert_eq!(o["items"], 6, "{o}");
    let lib = PathBuf::from(o["path"].as_str().unwrap());
    assert_eq!(lib.file_name().unwrap(), "A.library");
    assert_eq!(o["unlocked"], json!(["Private"]), "the open locked folder goes as an ordinary one and is named: {o}");
    assert_eq!(parts(&out), Vec::<String>::new());
    for f in ["metadata.json", "tags.json", "mtime.json", "saved-filters.json", "actions.json"] {
        assert!(lib.join(f).is_file(), "{f}");
    }
    // Into a new library through the existing Eagle import.
    let b = library(&t, "B");
    let r = ok(&b, json!({"cmd": "eagle_import", "path": lib, "include_deleted": true}));
    assert_eq!((r["added"].as_u64(), r["failed"].as_u64(), r["trashed"].as_u64()), (Some(6), Some(0), Some(1)), "{r}");
    let (va, vb) = (view(&a.c, "all"), view(&b, "all"));
    assert_eq!(va, vb, "every field of every live item");
    assert_eq!(view(&a.c, "trash"), view(&b, "trash"), "the trash as Eagle's deleted items");
    // The same library exported again: the same Eagle ids (a second import finds them in its map).
    let o2 = export(&a.c, &out, "eagle", json!({"include_deleted": true}));
    let lib2 = PathBuf::from(o2["path"].as_str().unwrap());
    assert_eq!(lib2.file_name().unwrap(), "A (2).library");
    let ids = |d: &Path| -> Vec<String> { listing(d).into_iter().filter(|f| f.ends_with("metadata.json") && f.starts_with("images/")).collect() };
    assert_eq!(ids(&lib), ids(&lib2));
    // Locked folder closed: its item is counted, not written.
    ok(&a.c, json!({"cmd": "relock", "folder": a.locked}));
    let p = ok(&a.c, json!({"cmd": "export_probe", "format": "eagle"}));
    assert_eq!(p["locked_closed"], 1, "{p}");
    let o3 = export(&a.c, &out, "eagle", json!({}));
    assert_eq!((o3["items"].as_u64(), o3["skipped_locked"].as_u64()), (Some(4), Some(1)), "{o3}");
}

/// Eagle's colour ratios are the recorded shares (`palette_w`); an item without them splits evenly.
#[test]
fn eagle_palette_ratios_are_the_recorded_shares() {
    let t = Tmp::new("eagleratio");
    let c = library(&t, "A");
    // The back-fill would give the second one shares.
    c.session().unwrap().auto_backfill.store(false, std::sync::atomic::Ordering::Relaxed);
    // Two videos (no picture in their bytes), each given a frame: one with shares, one without.
    let frame = crate::crypto::b64e(&picture(10, 64, 48));
    for (name, w) in [("shared.mp4", json!([70, 30])), ("plain.mp4", json!([]))] {
        let id = add(&c, &t, name, format!("\0\0\0\x18ftypmp42 {name}").as_bytes(), None);
        ok(&c, json!({"cmd": "set_preview", "id": id, "width": 64, "height": 48, "palette": [[200, 10, 10], [10, 10, 200]], "palette_w": w, "data": frame}));
    }
    let o = export(&c, &t.dir("out"), "eagle", json!({}));
    let lib = PathBuf::from(o["path"].as_str().unwrap());
    let ratios: std::collections::BTreeMap<String, Vec<u64>> = listing(&lib)
        .into_iter()
        .filter(|f| f.starts_with("images/") && f.ends_with("metadata.json"))
        .map(|f| {
            let m: Value = serde_json::from_slice(&std::fs::read(lib.join(f)).unwrap()).unwrap();
            (m["name"].as_str().unwrap().to_string(), m["palettes"].as_array().unwrap().iter().map(|p| p["ratio"].as_u64().unwrap()).collect())
        })
        .collect();
    assert_eq!(ratios, [("plain".to_string(), vec![50, 50]), ("shared".to_string(), vec![70, 30])].into_iter().collect());
}

// ---------------------------------------------------------------- clips

/// The Eagle library and the media folder leave a clip out (its original is
/// written whole) and count it; the archive carries the clip's record, and a library restored from it has the clip.
#[test]
fn clips_are_skipped_by_eagle_and_folder_and_kept_by_the_archive() {
    let t = Tmp::new("clipexp");
    let c = library(&t, "A");
    let v = t.dir("src").join("dance_ref.mp4");
    std::fs::write(&v, b"\0\0\0\x18ftypmp42 not really a video").unwrap();
    let vid = ok(&c, json!({"cmd": "add", "path": v})).as_str().unwrap().to_string();
    add(&c, &t, "pic.png", &picture(5, 20, 20), None);
    let clip = ok(&c, json!({"cmd": "add_clip", "src": vid, "a": 1000, "b": 4000}))["id"].as_str().unwrap().to_string();
    let p = ok(&c, json!({"cmd": "export_probe", "format": "folder"}));
    assert_eq!((p["items"].as_u64(), p["clips"].as_u64()), (Some(2), Some(1)), "{p}");
    let o = export(&c, &t.dir("out"), "folder", json!({}));
    assert_eq!((o["items"].as_u64(), o["skipped_clips"].as_u64()), (Some(2), Some(1)), "{o}");
    assert_eq!(listing(&PathBuf::from(o["path"].as_str().unwrap())), vec!["dance_ref.mp4", "pic.png"], "the original, once, whole");
    let o = export(&c, &t.dir("out"), "eagle", json!({"include_deleted": true}));
    assert_eq!((o["items"].as_u64(), o["skipped_clips"].as_u64()), (Some(2), Some(1)), "{o}");
    // The archive keeps the record: three entries come back.
    let p = ok(&c, json!({"cmd": "export_probe", "format": "archive"}));
    assert_eq!((p["items"].as_u64(), p["clips"].as_u64()), (Some(3), Some(0)), "{p}");
    let o = export(&c, &t.dir("out"), "archive", json!({}));
    assert_eq!((o["items"].as_u64(), o["skipped_clips"].as_u64()), (Some(3), Some(0)), "{o}");
    let to = t.0.join("restored");
    let pc = Control::owned(CtlOptions { app: t.dir("pc2-app"), sync: false, dpapi: false, relay: None, roles: false });
    ok(&pc, json!({"cmd": "archive_open", "path": o["path"], "password": APW, "dir": to, "new_password": PW}));
    let back = items(&pc, "all");
    assert_eq!(back.len(), 3, "{back:?}");
    let restored = back.iter().find(|i| i["id"] == clip.as_str()).expect("the clip is back");
    assert_eq!((restored["clip"]["src"].clone(), restored["clip"]["a"].clone(), restored["clip"]["b"].clone()), (json!(vid), json!(1000), json!(4000)));
    assert_eq!(restored["file"], json!(false), "still no file of its own");
}

/// The archive holds the originals of recently deleted items too, so the size the dialog shows counts them.
#[test]
fn archive_probe_size_counts_recently_deleted_originals() {
    let t = Tmp::new("archsize");
    let c = library(&t, "A");
    let keep = add(&c, &t, "keep.png", &picture(5, 40, 40), None);
    // Noise, so that the PNG stays large and its original outweighs the journal's growth.
    let mut x = 0x9e37_79b9u32;
    let noise = image::RgbImage::from_fn(300, 300, |_, _| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        image::Rgb([x as u8, (x >> 8) as u8, (x >> 16) as u8])
    });
    let mut big = vec![];
    noise.write_to(&mut std::io::Cursor::new(&mut big), image::ImageFormat::Png).unwrap();
    let gone = add(&c, &t, "gone.png", &big, None);
    let before = ok(&c, json!({"cmd": "export_probe", "format": "archive"}))["bytes"].as_u64().unwrap();
    ok(&c, json!({"cmd": "edit", "ids": [gone], "edit": {"trash": true}}));
    ok(&c, json!({"cmd": "empty_trash"}));
    assert_eq!(ok(&c, json!({"cmd": "recently_deleted"})).as_array().unwrap().len(), 1, "kept for the grace period");
    let p = ok(&c, json!({"cmd": "export_probe", "format": "archive"}));
    assert_eq!(p["items"].as_u64(), Some(1), "only {keep} is visible: {p}");
    let after = p["bytes"].as_u64().unwrap();
    assert!(after >= big.len() as u64, "the deleted original is still in the archive, counted: {p}");
    assert!(after >= before / 2, "not shrunk to the visible items alone: {before} -> {after}");
    let o = export(&c, &t.dir("out"), "archive", json!({}));
    let real = o["bytes"].as_u64().unwrap();
    assert!(after >= real / 2 && after <= real * 2, "the shown size is near the file's: shown {after}, file {real}");
    assert!(real >= big.len() as u64, "the file holds the deleted original: {o}");

    // "지금 지우기" takes it out of "recently deleted"; its original stays on disk for the file grace, but the
    // archive holds the present state only, and the dialog's size says so.
    let gone_path = t.0.join("A").join(gleanash_store::backup::original_name(&gone));
    assert_eq!(ok(&c, json!({"cmd": "forget_deleted", "ids": [gone]})), json!(1));
    assert!(gone_path.exists(), "still on disk until the sweep: {}", gone_path.display());
    let p = ok(&c, json!({"cmd": "export_probe", "format": "archive"}));
    let forgotten = p["bytes"].as_u64().unwrap();
    assert!(forgotten + big.len() as u64 * 9 / 10 <= after, "the forgotten original is not counted: {after} -> {forgotten} ({} bytes)", big.len());
    let o = export(&c, &t.dir("out2"), "archive", json!({}));
    let real2 = o["bytes"].as_u64().unwrap();
    assert!(real2 + big.len() as u64 * 9 / 10 <= real, "the archive leaves it out: {real} -> {real2} ({} bytes)", big.len());
    assert_eq!((o["items"].as_u64(), o["files"].as_u64(), o["stopped"].as_str()), (Some(1), Some(1), Some("")), "{o}");
    let to = t.0.join("restored");
    let pc = Control::owned(CtlOptions { app: t.dir("pc2-app"), sync: false, dpapi: false, relay: None, roles: false });
    ok(&pc, json!({"cmd": "archive_open", "path": o["path"], "password": APW, "dir": to, "new_password": PW}));
    assert_eq!(items(&pc, "all").iter().map(|i| i["id"].clone()).collect::<Vec<_>>(), vec![json!(keep)]);
    assert!(!to.join(gleanash_store::backup::original_name(&gone)).exists(), "not in the archive");
}

// ---------------------------------------------------------------- link items

/// A link item has no original: the media folder writes it as a link file, and an import of the archive makes a link
/// item again, with its preview.
#[test]
fn link_items_are_exported_as_links_and_imported_as_links() {
    let t = Tmp::new("linkexp");
    let c = library(&t, "A");
    let into = folder(&c, "Watch", None);
    let s = c.session().unwrap();
    let url = "https://youtu.be/dQw4w9WgXcQ";
    let id = gleanash_store::new_id();
    let preview = crate::backend::make_preview(&picture(12, 64, 36));
    assert!(s.write_link(&id, crate::session::LinkWrite { url, name: "A video", title: "A video", preview, folders: &[into], ..Default::default() }).unwrap());
    let dir = t.dir("folder-out");
    let p = ok(&c, json!({"cmd": "export_probe", "format": "folder"}));
    assert_eq!((p["items"].as_u64(), p["missing"].as_u64()), (Some(1), Some(0)), "{p}");
    let o = export(&c, &dir, "folder", json!({}));
    assert_eq!((o["items"].as_u64(), o["skipped_missing"].as_u64(), o["failed"].as_u64()), (Some(1), Some(0), Some(0)), "{o}");
    let written = Path::new(o["path"].as_str().unwrap()).join("Watch").join("A video.url");
    assert_eq!(std::fs::read_to_string(&written).unwrap(), format!("[InternetShortcut]\r\nURL={url}\r\n"));

    let pr = ok(&c, json!({"cmd": "export_probe", "format": "archive"}));
    assert_eq!((pr["items"].as_u64(), pr["missing"].as_u64()), (Some(1), Some(0)), "{pr}");
    let o = export(&c, &t.dir("archive-out"), "archive", json!({}));
    assert_eq!((o["items"].as_u64(), o["skipped_missing"].as_u64(), o["stopped"].as_str()), (Some(1), Some(0), Some("")), "no original is missing: {o}");
    let p = PathBuf::from(o["path"].as_str().unwrap());
    let b = library(&t, "B");
    let r = ok(&b, json!({"cmd": "archive_import", "path": p, "password": APW}));
    assert_eq!(r["added"].as_u64(), Some(1), "{r}");
    let got = items(&b, "all");
    assert_eq!(got.len(), 1, "{got:?}");
    let g = &got[0];
    assert_eq!((g["name"].clone(), g["url"].clone(), g["link"].clone(), g["file"].clone(), g["has_thumb"].clone(), g["width"].clone()), (json!("A video"), json!(url), json!(true), json!(false), json!(true), json!(64)), "{g}");
    assert_eq!(g["folders"].as_array().map(|f| f.len()), Some(1), "{g}");
    let sb = b.session().unwrap();
    let gid = g["id"].as_str().unwrap();
    assert_eq!(sb.read_file(gid, "thumb").unwrap(), s.read_file(&id, "thumb").unwrap(), "the same preview, under B's key");
}

// ---------------------------------------------------------------- E2 → I2

#[test]
fn folder_export_round_trips_names_folders_and_dates() {
    let t = Tmp::new("folder");
    let a = standard(&t, "A");
    let out = t.dir("out");
    let p = ok(&a.c, json!({"cmd": "export_probe", "format": "folder"}));
    assert_eq!((p["items"].as_u64(), p["multi_folder"].as_u64()), (Some(5), Some(1)), "{p}");
    let o = export(&a.c, &out, "folder", json!({}));
    let root = PathBuf::from(o["path"].as_str().unwrap());
    assert_eq!((o["items"].as_u64(), o["files"].as_u64()), (Some(5), Some(6)), "alpha is in two folders: {o}");
    assert_eq!(
        listing(&root),
        vec!["Other/alpha.png", "Private/foxtrot.png", "Travel/Sea/alpha.png", "Travel/Sea/delta.png", "Travel/bravo.png", "charlie.png"],
        "the tree, a copy per folder, no trash"
    );
    // The file's time is the item's added date.
    let added = items(&a.c, "all").iter().find(|i| i["name"] == "bravo").unwrap()["added"].as_i64().unwrap();
    let mt = std::fs::metadata(root.join("Travel/bravo.png")).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    assert_eq!(mt, added);
    // Into a new library: the folder becomes a top folder named like it.
    let b = library(&t, "B");
    let pr = ok(&b, json!({"cmd": "folder_probe", "path": root}));
    assert_eq!((pr["files"].as_u64(), pr["folders"].as_u64()), (Some(6), Some(4)), "{pr}");
    let r = ok(&b, json!({"cmd": "folder_import", "path": root}));
    assert_eq!((r["added"].as_u64(), r["merged"].as_u64(), r["failed"].as_u64()), (Some(5), Some(1), Some(0)), "the copy merges back: {r}");
    let vb = view(&b, "all");
    let va = view(&a.c, "all");
    assert_eq!(vb.len(), 5);
    for (name, x) in &va {
        let y = &vb[name];
        assert_eq!((x["size"].clone(), x["added"].clone(), x["ext"].clone()), (y["size"].clone(), y["added"].clone(), y["ext"].clone()), "{name}");
        let want: Vec<String> = x["folders"].as_array().unwrap().iter().map(|f| format!("A/{}", f.as_str().unwrap())).collect();
        let want = if want.is_empty() { vec!["A".to_string()] } else { want };
        assert_eq!(serde_json::from_value::<Vec<String>>(y["folders"].clone()).unwrap(), want, "{name}");
        assert_eq!(y["tags"], json!([]), "tags are lost");
    }
    // Again: nothing new, no commit.
    let before = vector(&b);
    let r2 = ok(&b, json!({"cmd": "folder_import", "path": root}));
    assert_eq!((r2["added"].as_u64(), r2["unchanged"].as_u64()), (Some(0), Some(6)), "{r2}");
    assert_eq!(vector(&b), before);
}

/// A closed locked folder goes out with its password: the probe names it and checks a password without
/// opening anything, a wrong one leaves it out and is named, a right one writes it as an ordinary folder, and the
/// folder is closed again afterwards.
#[test]
fn closed_locked_folders_export_with_their_password() {
    let t = Tmp::new("locked");
    let a = standard(&t, "A");
    let out = t.dir("out");
    ok(&a.c, json!({"cmd": "relock", "folder": a.locked}));
    let p = ok(&a.c, json!({"cmd": "export_probe", "format": "folder"}));
    assert_eq!((p["locked"].clone(), p["locked_closed"].as_u64(), p["wrong_password"].clone()), (json!([{"id": a.locked, "name": "Private"}]), Some(1), json!([])), "{p}");
    let bad = ok(&a.c, json!({"cmd": "export_probe", "format": "folder", "passwords": {a.locked.clone(): "nope"}}));
    assert_eq!(bad["wrong_password"], json!([a.locked]), "{bad}");
    let good = ok(&a.c, json!({"cmd": "export_probe", "format": "folder", "passwords": {a.locked.clone(): LOCK_PW}}));
    assert_eq!((good["wrong_password"].clone(), good["locked_closed"].as_u64()), (json!([]), Some(1)), "a probe opens nothing: {good}");
    let arch = ok(&a.c, json!({"cmd": "export_probe", "format": "archive"}));
    assert_eq!(arch["locked"], json!([]), "the archive carries them sealed: {arch}");
    // A wrong password: the folder is left out and named.
    let o = export(&a.c, &out, "folder", json!({"passwords": {a.locked.clone(): "nope"}}));
    assert_eq!((o["skipped_locked"].as_u64(), o["wrong_password"].clone(), o["unlocked"].clone()), (Some(1), json!(["Private"]), json!([])), "{o}");
    assert!(!listing(Path::new(o["path"].as_str().unwrap())).iter().any(|f| f.starts_with("Private/")), "{o}");
    // The right one: written as an ordinary folder, closed again after.
    let o = export(&a.c, &out, "folder", json!({"passwords": {a.locked.clone(): LOCK_PW}}));
    assert_eq!((o["items"].as_u64(), o["skipped_locked"].as_u64(), o["wrong_password"].clone(), o["unlocked"].clone()), (Some(5), Some(0), json!([]), json!(["Private"])), "{o}");
    assert!(listing(Path::new(o["path"].as_str().unwrap())).contains(&"Private/foxtrot.png".to_string()), "{o}");
    let after = ok(&a.c, json!({"cmd": "export_probe", "format": "eagle"}));
    assert_eq!((after["locked_closed"].as_u64(), after["locked"].as_array().map(|v| v.len())), (Some(1), Some(1)), "closed again: {after}");
    let o = export(&a.c, &out, "eagle", json!({"passwords": {a.locked.clone(): LOCK_PW}}));
    assert_eq!((o["items"].as_u64(), o["skipped_locked"].as_u64()), (Some(5), Some(0)), "{o}");
    // An open locked folder is not asked for.
    ok(&a.c, json!({"cmd": "unlock", "folder": a.locked, "pw": LOCK_PW}));
    let open = ok(&a.c, json!({"cmd": "export_probe", "format": "folder"}));
    assert_eq!(open["locked"], json!([]), "{open}");
    let o = export(&a.c, &out, "folder", json!({"passwords": {a.locked.clone(): "nope"}}));
    assert_eq!((o["skipped_locked"].as_u64(), o["wrong_password"].clone()), (Some(0), json!([])), "{o}");
    assert_eq!(ok(&a.c, json!({"cmd": "export_probe", "format": "folder"}))["locked_closed"], 0, "a folder the person opened stays open");
}

#[test]
fn folder_import_skips_hidden_links_and_other_files() {
    let t = Tmp::new("fimp");
    let root = t.dir("Pictures");
    std::fs::write(root.join("a.png"), picture(1, 9, 9)).unwrap();
    std::fs::write(root.join("report.pdf"), b"%PDF-1.4\n% test\n").unwrap();
    std::fs::write(root.join(".hidden.png"), picture(2, 9, 9)).unwrap();
    std::fs::write(root.join("Thumbs.db"), b"x").unwrap();
    std::fs::write(root.join("empty.png"), b"").unwrap();
    std::fs::write(root.join("notes.txt"), b"text").unwrap();
    std::fs::write(root.join("left.png.part"), picture(3, 9, 9)).unwrap();
    std::fs::create_dir_all(root.join("sub/deeper")).unwrap();
    std::fs::write(root.join("sub/deeper/b.jpg"), picture(4, 9, 9)).unwrap();
    std::fs::write(root.join("link.url"), b"[InternetShortcut]\r\nURL=https://example.org/x\r\n").unwrap();
    let hid = root.join("hid");
    std::fs::create_dir_all(&hid).unwrap();
    std::fs::write(hid.join("c.png"), picture(5, 9, 9)).unwrap();
    let hidden = std::process::Command::new("attrib").arg("+h").arg(&hid).status().is_ok_and(|s| s.success());
    let outside = t.dir("outside");
    std::fs::write(outside.join("d.png"), picture(6, 9, 9)).unwrap();
    let linked = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(root.join("junction")).arg(&outside).output().is_ok_and(|o| o.status.success());
    let c = library(&t, "L");
    let media = if hidden { 4 } else { 5 };
    let p = ok(&c, json!({"cmd": "folder_probe", "path": root}));
    assert_eq!((p["files"].as_u64(), p["other_files"].as_u64()), (Some(media), Some(1)), "{p}");
    assert_eq!(p["exts"]["pdf"], 1, "PDF is media: {p}");
    if linked {
        assert_eq!(p["links"], 1, "{p}");
    }
    let r = ok(&c, json!({"cmd": "folder_import", "path": root}));
    assert_eq!(r["added"], media, "{r}");
    let mut names: Vec<String> = items(&c, "all").iter().map(|i| i["name"].as_str().unwrap().to_string()).collect();
    names.sort();
    assert_eq!(names, if hidden { vec!["a", "b", "link", "report"] } else { vec!["a", "b", "c", "link", "report"] });
    let link = items(&c, "all").into_iter().find(|i| i["name"] == "link").unwrap();
    assert_eq!((link["ext"].as_str(), link["url"].as_str()), (Some("url"), Some("https://example.org/x")));
    let pdf = items(&c, "all").into_iter().find(|i| i["name"] == "report").unwrap();
    assert_eq!((pdf["ext"].as_str(), pdf["mime"].as_str()), (Some("pdf"), Some("application/pdf")));
    let fs = folders(&c);
    let mut paths: Vec<String> = fs.iter().map(|f| folder_path(&fs, f["id"].as_str().unwrap())).collect();
    paths.sort();
    let mut want = vec!["Pictures", "Pictures/sub", "Pictures/sub/deeper"];
    if !hidden {
        want.push("Pictures/hid");
        want.sort();
    }
    assert_eq!(paths, want);
    // Every file, with the choice.
    let r = ok(&c, json!({"cmd": "folder_import", "path": root, "all_files": true}));
    assert_eq!((r["added"].as_u64(), r["unchanged"].as_u64()), (Some(1), Some(media)), "{r}");
}

/// macOS takes the letters of names apart (`names::composed`). Files and folders come in under the names a person types, a
/// folder of that name is used again, and a search finds them, also an item that has the old form already.
#[test]
fn names_as_macos_writes_them_come_in_composed() {
    let t = Tmp::new("names");
    let photo = "\u{1109}\u{1161}\u{110C}\u{1175}\u{11AB}";
    let shot = "\u{1109}\u{1173}\u{110F}\u{1173}\u{1105}\u{1175}\u{11AB}\u{1109}\u{1163}\u{11BA}";
    let root = t.dir(photo);
    let sub = root.join("cafe\u{301}");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(root.join(format!("{shot} 1.png")), picture(1, 9, 9)).unwrap();
    std::fs::write(sub.join("\u{30AB}\u{3099}.png"), picture(2, 9, 9)).unwrap();
    let c = library(&t, "L");
    folder(&c, "사진", None);
    let r = ok(&c, json!({"cmd": "folder_import", "path": root}));
    assert_eq!((r["added"].as_u64(), r["folders_reused"].as_u64(), r["folders_created"].as_u64()), (Some(2), Some(1), Some(1)), "{r}");
    let fs = folders(&c);
    let mut paths: Vec<String> = fs.iter().map(|f| folder_path(&fs, f["id"].as_str().unwrap())).collect();
    paths.sort();
    assert_eq!(paths, ["사진", "사진/café"]);
    // Added one by one: a picture read whole, and a video, sealed while it is read.
    let one = add(&c, &t, &format!("{shot} 2.png"), &picture(3, 9, 9), None);
    add(&c, &t, &format!("{shot} 3.mp4"), b"not really a video", None);
    let mut names: Vec<String> = items(&c, "all").iter().map(|i| i["name"].as_str().unwrap().to_string()).collect();
    names.sort();
    assert_eq!(names, ["ガ", "스크린샷 1", "스크린샷 2", "스크린샷 3"]);
    let found = |q: &str| ok(&c, json!({"cmd": "list", "query": {"view": "all", "search": q}, "limit": 10}))["total"].as_u64().unwrap();
    assert_eq!((found("스크린샷"), found(shot), found("ガ"), found("café")), (3, 3, 1, 0));
    ok(&c, json!({"cmd": "patch", "item": one, "patch": {"name": "CAFE\u{301} noir"}}));
    assert_eq!((found("café"), found("cafe\u{301}"), found("스크린샷")), (1, 1, 2));
}

/// A folder stored with the letters of its name apart (it came in before names were composed) is still the folder of that
/// name, in whichever form the disk has it. Where two look the same, the one named exactly as in the source is used.
#[test]
fn a_folder_stored_with_its_letters_apart_is_used_again() {
    let t = Tmp::new("old-names");
    let (apart, typed) = ("\u{1109}\u{1161}\u{110C}\u{1175}\u{11AB}", "사진");
    let on_disk = |place: &str, name: &str, sub: &str, seed: u8| {
        let root = t.dir(place).join(name);
        std::fs::create_dir_all(root.join(sub)).unwrap();
        std::fs::write(root.join(sub).join("a.png"), picture(seed, 9, 9)).unwrap();
        root
    };
    let roots = [on_disk("mac", apart, "cafe\u{301}", 1), on_disk("pc", typed, "café", 2)];
    let counts = |r: &Value| ["added", "merged", "unchanged", "folders_reused", "folders_created"].map(|k| r[k].as_u64().unwrap());
    for (i, root) in roots.iter().enumerate() {
        let c = library(&t, &format!("one{i}"));
        let old = folder(&c, apart, None);
        let sub = folder(&c, "cafe\u{301}", Some(&old));
        let r = ok(&c, json!({"cmd": "folder_import", "path": root}));
        assert_eq!(counts(&r), [1, 0, 0, 2, 0], "{r}");
        assert_eq!((folders(&c).len(), &items(&c, "all")[0]["folders"]), (2, &json!([sub])));
    }
    let c = library(&t, "two");
    let both = [apart, typed].map(|name| folder(&c, name, None));
    for (root, id) in roots.iter().zip(&both) {
        let r = ok(&c, json!({"cmd": "folder_import", "path": root}));
        assert_eq!(counts(&r), [1, 0, 0, 1, 1], "{r}");
        assert_eq!(folders(&c).iter().filter(|f| f["parent"] == id.as_str()).count(), 1, "the new folder is in the one named as on the disk");
    }
    // An archive of that library, taken into it again: every item is in its folder already.
    let o = export(&c, &t.dir("out"), "archive_plain", json!({}));
    let r = ok(&c, json!({"cmd": "archive_import", "path": o["path"], "password": ""}));
    assert_eq!(counts(&r), [0, 0, 2, 4, 0], "{r}");
}

// ---------------------------------------------------------------- E3a, E3b → I3

/// The archive of the standard library: E3a (sealed under a password of its own), or E3b (`plain`: none).
fn archive_of(t: &Tmp, a: &Std, plain: bool) -> PathBuf {
    let out = t.dir(if plain { "out-plain" } else { "out" });
    let format = if plain { "archive_plain" } else { "archive" };
    let pr = ok(&a.c, json!({"cmd": "export_probe", "format": format}));
    assert_eq!((pr["items"].as_u64(), pr["missing"].as_u64()), (Some(6), Some(0)), "every live record, the closed locked one too: {pr}");
    let o = export(&a.c, &out, format, json!({}));
    assert_eq!(o["stopped"], "", "{o}");
    let p = PathBuf::from(o["path"].as_str().unwrap());
    assert!(p.extension().is_some_and(|e| e == "gleanash"), "{o}");
    assert_eq!(parts(&out), Vec::<String>::new());
    assert_eq!(o["items"], 6, "every live item record, the trashed and the locked one too: {o}");
    p
}

/// The encrypted archive of the standard library.
fn archive(t: &Tmp, a: &Std) -> PathBuf {
    archive_of(t, a, false)
}

/// The password an archive opens with: E3b has none.
fn pw_of(plain: bool) -> &'static str {
    if plain {
        ""
    } else {
        APW
    }
}

/// The documents of a library as a dump holds them, by (kind, id); `open_locks`: as a plain archive holds them
/// (the locked folders that are open here written open).
fn docs(c: &Control, open_locks: bool) -> BTreeMap<(String, String), Value> {
    let s = c.session().unwrap();
    let set = s.store().freeze_for_archive().unwrap();
    let (d, _, _) = s.dump_state(&gleanash_store::backup::DumpIn { lib: &set.lib, rep: &set.rep, kept: &set.kept, now: set.now }, open_locks);
    d.docs.into_iter().map(|x| ((x.kind.clone(), x.id.clone()), json!({"doc": x.doc, "sealed": x.sealed}))).collect()
}

/// `docs` without the file keys (an unsealed archive seals its originals under new ones).
fn without_fk(mut d: BTreeMap<(String, String), Value>) -> BTreeMap<(String, String), Value> {
    for v in d.values_mut() {
        if let Some(f) = v.get_mut("doc").and_then(|f| f.as_object_mut()) {
            f.remove("fk");
        }
    }
    d
}

/// A new library from an archive: the same documents with their stamps and ids,
/// every original opens, a locked folder is still locked; the library is a new one (id, device, member).
/// `lock_open` (E3b only): the locked folder was open when the archive was made.
fn opens_as_a_new_library(plain: bool, lock_open: bool) {
    let t = Tmp::new("arch-new");
    let a = standard(&t, "A");
    if !lock_open {
        ok(&a.c, json!({"cmd": "relock", "folder": a.locked}));
    }
    let p = archive_of(&t, &a, plain);
    let (va, vt) = (view(&a.c, "all"), view(&a.c, "trash"));
    let da = docs(&a.c, plain);
    let sa = a.c.session().unwrap();
    let (lib_a, me) = (sa.lib_id(), sa.store().device());
    // A new PC: no library open there.
    let c = Control::owned(CtlOptions { app: t.dir("pc2-app"), sync: false, dpapi: false, relay: None, roles: false });
    let to = t.0.join("restored");
    let h = ok(&c, json!({"cmd": "archive_head", "path": p}));
    assert_eq!((h["kind"].as_str(), h["lib"].as_str()), (Some(if plain { "plain" } else { "encrypted" }), Some(lib_a.as_str())), "{h}");
    if plain {
        // No password to fall back on: the new library's is asked for.
        let e = c.handle_value(json!({"cmd": "archive_open", "path": p, "dir": to})).unwrap_err();
        assert_eq!(e.code, "bad_request", "{e:?}");
    } else {
        // Not the library's password, not a wrong one.
        for pw in ["wrong-one", PW] {
            let e = c.handle_value(json!({"cmd": "archive_open", "path": p, "password": pw, "dir": to, "new_password": PW})).unwrap_err();
            assert_eq!(e.code, "wrong_password", "{pw}: {e:?}");
        }
    }
    assert!(!to.exists() || std::fs::read_dir(&to).unwrap().next().is_none(), "nothing written");
    // The new library is open when it is made (as one from a backup).
    let r = ok(&c, json!({"cmd": "archive_open", "path": p, "password": pw_of(plain), "dir": to, "new_password": PW}));
    assert_eq!((r["name"].as_str(), r["made"]["items"].as_u64(), r["made"]["originals"].as_u64()), (Some("A"), Some(6), Some(6)), "{r}");
    let s = c.session().unwrap();
    assert_ne!(s.lib_id(), lib_a, "a new library");
    assert_ne!(s.store().device(), me, "a new device (U3)");
    let dc = docs(&c, false);
    if plain {
        // The same documents, but for the file keys: the originals are sealed anew.
        assert_eq!(without_fk(dc.clone()), without_fk(da.clone()), "the documents, field stamps and all");
        assert!(da.iter().filter(|(k, v)| k.0 == "i" && v["doc"].get("fk").is_some()).all(|(k, v)| dc[k]["doc"].get("fk") != v["doc"].get("fk")), "new file keys");
    } else {
        assert_eq!(dc, da, "the documents, field stamps and all");
    }
    assert_eq!((view(&c, "all"), view(&c, "trash")), (va, vt));
    let fs = folders(&c);
    let locked = fs.iter().find(|f| f["name"] == "Private").unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(locked, a.locked, "the folders keep their ids");
    if lock_open {
        assert!(items(&c, "all").iter().any(|i| i["name"] == "foxtrot"), "an open locked folder comes as an ordinary one");
        assert!(da.keys().all(|k| k.0 != "v"), "{da:?}");
    } else {
        // Still locked; its password opens it.
        assert!(items(&c, "all").iter().all(|i| i["name"] != "foxtrot"));
        ok(&c, json!({"cmd": "unlock", "folder": locked, "pw": LOCK_PW}));
        assert!(items(&c, "all").iter().any(|i| i["name"] == "foxtrot"));
        ok(&a.c, json!({"cmd": "unlock", "folder": a.locked, "pw": LOCK_PW}));
    }
    // Every original is there, opens, and is the file it was; the previews too.
    for i in items(&c, "all").into_iter().chain(items(&c, "trash")) {
        let id = i["id"].as_str().unwrap();
        let o = s.read_file(id, "original").unwrap();
        assert!(!o.is_empty(), "{id}");
        assert_eq!(o, sa.read_file(id, "original").unwrap(), "{id}: the same file");
        let locked_item = i["name"] == "foxtrot" && !lock_open;
        if !locked_item {
            assert_eq!(i["has_thumb"], true, "{id}: {i}");
            assert!(!s.read_file(id, "thumb").unwrap().is_empty(), "{id}");
        }
    }
    // Not into a folder that is not empty.
    let e = c.handle_value(json!({"cmd": "archive_open", "path": p, "password": pw_of(plain), "dir": to, "new_password": PW})).unwrap_err();
    assert_eq!(e.code, "bad_request");
}

#[test]
fn encrypted_archive_opens_as_a_new_library() {
    opens_as_a_new_library(false, false);
}

#[test]
fn plain_archive_opens_as_a_new_library() {
    opens_as_a_new_library(true, false);
}

/// E3b writes a locked folder that is open here as the ordinary folder it is now.
#[test]
fn plain_archive_writes_an_open_locked_folder_in_the_clear() {
    opens_as_a_new_library(true, true);
}

/// Into another library, as new items under new ids (§6.2): their fields, re-sealed under B's keys, merged with
/// B's own copy of a picture, the trash and the locked folder only as asked, and again with nothing new.
fn into_another(plain: bool) {
    let t = Tmp::new("arch-into");
    let a = standard(&t, "A");
    ok(&a.c, json!({"cmd": "relock", "folder": a.locked}));
    let p = archive_of(&t, &a, plain);
    let apw = pw_of(plain);
    let b = library(&t, "B");
    // B already has charlie's picture, untagged, in no folder.
    add(&b, &t, "charlie-copy.png", &picture(30, 30, 30), None);
    if !plain {
        let e = b.handle_value(json!({"cmd": "archive_probe", "path": p, "password": "nope"})).unwrap_err();
        assert_eq!(e.code, "wrong_password");
        let e = b.handle_value(json!({"cmd": "archive_probe", "path": p, "password": PW})).unwrap_err();
        assert_eq!(e.code, "wrong_password", "the library's password does not open an archive of its own");
    }
    let pr = ok(&b, json!({"cmd": "archive_probe", "path": p, "password": apw}));
    assert_eq!((pr["items"].as_u64(), pr["trashed"].as_u64(), pr["locked_items"].as_u64(), pr["same_library"].as_bool()), (Some(4), Some(1), Some(1), Some(false)), "{pr}");
    assert_eq!(pr["kind"], if plain { "plain" } else { "encrypted" });
    assert_eq!(pr["locked"].as_array().unwrap().len(), 1, "{pr}");
    let locked_id = pr["locked"][0]["id"].as_str().unwrap().to_string();
    // A wrong folder password: that folder stays out, said so.
    let r = ok(&b, json!({"cmd": "archive_import", "path": p, "password": apw, "passwords": {locked_id.clone(): "bad"}}));
    assert_eq!((r["added"].as_u64(), r["merged"].as_u64(), r["skipped_deleted"].as_u64(), r["skipped_protected"].as_u64()), (Some(3), Some(1), Some(1), Some(1)), "{r}");
    assert_eq!(r["wrong_password"], json!(["Private"]), "{r}");
    // Every field of the items that came, re-sealed under B's keys (B has no other key).
    let (va, vb) = (view(&a.c, "all"), view(&b, "all"));
    for (name, x) in &va {
        if name == "charlie" || name == "foxtrot" {
            continue;
        }
        assert_eq!(&vb[name], x, "{name}");
    }
    let charlie = items(&b, "all").into_iter().find(|i| i["name"] == "charlie-copy").unwrap();
    assert!(vb.get("charlie").is_none(), "merged into B's own copy, not added");
    assert_eq!(charlie["tags"], json!(["c"]), "its tag from A was filled in: {charlie}");
    // Contents equal, under new ids.
    let sa = a.c.session().unwrap();
    let sb = b.session().unwrap();
    for i in items(&b, "all") {
        let name = i["name"].as_str().unwrap();
        let Some(ia) = items(&a.c, "all").into_iter().find(|x| x["name"] == name) else { continue };
        assert_ne!(ia["id"], i["id"]);
        assert_eq!(sa.read_file(ia["id"].as_str().unwrap(), "original").unwrap(), sb.read_file(i["id"].as_str().unwrap(), "original").unwrap(), "{name}");
        assert!(!sb.read_file(i["id"].as_str().unwrap(), "thumb").unwrap().is_empty(), "{name}: a preview");
    }
    // Again with the right folder password and the trash: only those come; the rest is in the map.
    let before = items(&b, "all").len();
    let r2 = ok(&b, json!({"cmd": "archive_import", "path": p, "password": apw, "passwords": {locked_id: LOCK_PW}, "include_deleted": true}));
    assert_eq!((r2["added"].as_u64(), r2["unchanged"].as_u64(), r2["trashed"].as_u64()), (Some(2), Some(4), Some(1)), "{r2}");
    assert_eq!(r2["protected"].as_array().unwrap().len(), 1, "the folder that came in without its lock: {r2}");
    assert_eq!(items(&b, "all").len(), before + 1);
    assert!(items(&b, "trash").iter().any(|i| i["name"] == "echo"));
    // A third time: nothing, not even a commit.
    let v = vector(&b);
    let r3 = ok(&b, json!({"cmd": "archive_import", "path": p, "password": apw, "passwords": {pr["locked"][0]["id"].as_str().unwrap(): LOCK_PW}, "include_deleted": true}));
    assert_eq!(r3["added"], 0, "{r3}");
    assert_eq!(vector(&b), v);
}

#[test]
fn encrypted_archive_into_another_library_reseals_and_dedupes() {
    into_another(false);
}

#[test]
fn plain_archive_into_another_library_reseals_and_dedupes() {
    into_another(true);
}

#[test]
fn archive_into_its_own_library_adds_nothing() {
    for plain in [false, true] {
        let t = Tmp::new("arch-self");
        let a = standard(&t, "A");
        let p = archive_of(&t, &a, plain);
        let n = items(&a.c, "all").len();
        let pr = ok(&a.c, json!({"cmd": "archive_probe", "path": p, "password": pw_of(plain)}));
        assert_eq!(pr["same_library"], true);
        let r = ok(&a.c, json!({"cmd": "archive_import", "path": p, "password": pw_of(plain), "passwords": {pr["locked"].get(0).and_then(|l| l["id"].as_str()).unwrap_or(""): LOCK_PW}}));
        assert_eq!(r["added"], 0, "{r}");
        assert_eq!(items(&a.c, "all").len(), n);
    }
}

/// The whole entries of an archive by name (the originals too), as its reader gives them.
fn entries_of(p: &Path, password: &str) -> Vec<(String, Vec<u8>)> {
    let a = archive::read_head(p).unwrap();
    let u = a.unlock(password).unwrap();
    let mut r = a.reader(&u).unwrap();
    let mut out = vec![];
    while let Some(e) = r.next().unwrap() {
        let b = r.read_all(&e).unwrap();
        out.push((e.name.clone(), b));
    }
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Neither kind carries what lets a reader into the room: no library key, no `wrapped_dk`, no `keys`, no
/// `keyring`; the head of E3a is the archive's password material and nothing of the library's.
#[test]
fn archives_hold_no_room_key() {
    let t = Tmp::new("arch-nokey");
    let a = standard(&t, "A");
    let s = a.c.session().unwrap();
    let dk = s.dk();
    let bundle = s.store().keys().unwrap();
    let secrets: Vec<(&str, Vec<u8>)> = vec![("dk", dk.to_vec()), ("dk b64", crate::crypto::b64e(&dk).into_bytes()), ("wrapped_dk", bundle.wrapped_dk.clone().into_bytes()), ("the key word", b"wrapped_dk".to_vec()), ("keyring", b"\"keyring\"".to_vec()), ("keys", b"\"keys\"".to_vec())];
    for plain in [false, true] {
        let p = archive_of(&t, &a, plain);
        let raw = std::fs::read(&p).unwrap();
        for (what, x) in &secrets {
            assert!(!contains(&raw, x), "plain={plain}: {what} is in the file");
        }
        let head = archive::read_head(&p).unwrap();
        let json = serde_json::to_string(&head.head).unwrap();
        assert!(json.contains(&head.head.lib));
        for k in ["keys", "keyring", "wrapped_dk", "\"ak\""] {
            assert!(!json.contains(k), "plain={plain}: {k} in the head {json}");
        }
        assert_eq!(json.contains("wrapped_ak"), !plain, "{json}");
        for (name, b) in entries_of(&p, pw_of(plain)) {
            for (what, x) in &secrets {
                assert!(!contains(&b, x), "plain={plain}: {what} is in {name}");
            }
        }
    }
    // Neither the library's password nor a room's secrets: the sealed head is the archive password's alone.
    let p = archive(&t, &a);
    let head = archive::read_head(&p).unwrap();
    assert!(head.unlock(PW).is_err());
    assert!(head.unlock(APW).is_ok());
}

/// The archive's password is its own and is asked for twice: a short one or two that differ write nothing, and
/// neither the scrapbook's password nor the old one is offered or taken from the library.
#[test]
fn an_encrypted_archive_needs_a_password_set_for_it() {
    let t = Tmp::new("arch-pwset");
    let a = standard(&t, "A");
    let out = t.dir("out");
    for (pw, pw2) in [("", ""), ("short", "short"), (APW, "archive-pw-2"), (APW, "")] {
        let e = a.c.handle_value(json!({"cmd": "export_library", "dir": out, "format": "archive", "archive_password": pw, "archive_password2": pw2})).unwrap_err();
        assert_eq!(e.code, "bad_request", "{pw:?} {pw2:?}: {e:?}");
    }
    // None given at all: not the library's password by default.
    let e = a.c.handle_value(json!({"cmd": "export_library", "dir": out, "format": "archive"})).unwrap_err();
    assert_eq!(e.code, "bad_request", "{e:?}");
    assert!(listing(&out).is_empty(), "nothing written: {:?}", listing(&out));
    // The scrapbook's own password typed twice is a password like any other: it is the person's choice.
    let o = export(&a.c, &out, "archive", json!({"archive_password": PW, "archive_password2": PW}));
    assert_eq!(o["stopped"], "", "{o}");
    ok(&a.c, json!({"cmd": "archive_probe", "path": o["path"], "password": PW}));
}

/// The format a person can read without the app, read here by hand: the head,
/// the entries, the end mark with its hash, the dump's fields, an original that is the file as it was.
#[test]
fn plain_archive_can_be_read_without_the_app() {
    use sha2::Digest;
    let t = Tmp::new("arch-handread");
    let a = standard(&t, "A");
    let p = archive_of(&t, &a, true);
    let b = std::fs::read(&p).unwrap();
    assert_eq!(&b[..9], &[0x89, b'G', b'L', b'A', b'R', b'C', b'\r', b'\n', 2]);
    let n = u32::from_be_bytes(b[9..13].try_into().unwrap()) as usize;
    let head: Value = serde_json::from_slice(&b[13..13 + n]).unwrap();
    assert_eq!(head["plain"], true);
    assert_eq!(head["lib"], a.c.session().unwrap().lib_id());
    assert_eq!(head.as_object().unwrap().len(), 2, "{head}");
    let mut at = 13 + n;
    let body_start = at;
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut dump: Option<Value> = None;
    let mut count = 0u64;
    let mut raw_total = 0u64;
    while b[at] == b'E' {
        let nl = u16::from_be_bytes(b[at + 1..at + 3].try_into().unwrap()) as usize;
        let name = String::from_utf8(b[at + 3..at + 3 + nl].to_vec()).unwrap();
        let m = at + 3 + nl;
        let (method, stored, raw) = (b[m], u64::from_be_bytes(b[m + 1..m + 9].try_into().unwrap()) as usize, u64::from_be_bytes(b[m + 9..m + 17].try_into().unwrap()));
        let data = &b[m + 17..m + 17 + stored];
        count += 1;
        raw_total += raw;
        if name == "dump.json" {
            assert_eq!(method, 1, "deflate");
            let mut j = vec![];
            std::io::Read::read_to_end(&mut flate2::read::DeflateDecoder::new(data), &mut j).unwrap();
            assert_eq!(j.len() as u64, raw);
            dump = Some(serde_json::from_slice(&j).unwrap());
        } else {
            assert_eq!(method, 0, "{name}: stored");
            files.insert(name, data.to_vec());
        }
        at = m + 17 + stored;
    }
    assert_eq!(b[at], b'Z');
    assert_eq!((u64::from_be_bytes(b[at + 1..at + 9].try_into().unwrap()), u64::from_be_bytes(b[at + 9..at + 17].try_into().unwrap())), (count, raw_total));
    assert_eq!(&b[at + 17..at + 49], &sha2::Sha256::digest(&b[body_start..at])[..], "the hash of every entry");
    assert_eq!(b.len(), at + 49, "nothing after it");
    let dump = dump.expect("dump.json first");
    assert_eq!((dump["v"].clone(), dump["lib"].clone(), dump["name"].clone()), (json!(1), head["lib"].clone(), json!("A")));
    let docs = dump["docs"].as_array().unwrap();
    // alpha: its fields in the clear, its file beside it, byte for byte what was added.
    let alpha = docs.iter().find(|d| d["kind"] == "i" && d["doc"]["name"] == "alpha").unwrap_or_else(|| panic!("alpha in {dump}"));
    let id = alpha["id"].as_str().unwrap();
    assert_eq!(alpha["doc"]["ext"], "png");
    assert_eq!(files[&format!("files/{}/{id}.bin", &id[..2])], picture(10, 64, 48), "the original, unsealed");
    // The closed folder's item (the vault) is the sealed bytes; the open locked one here is in the clear.
    assert!(docs.iter().all(|d| d["kind"] != "v"), "no lock setting for a folder that is open: it is an ordinary folder now");
    assert!(files.keys().all(|k| k.starts_with("files/") || k.starts_with("previews/")), "{:?}", files.keys().collect::<Vec<_>>());
}

/// A link item's preview is the picture it shows and there is no original to make it from: E3b carries it in the
/// clear (the one preview it holds), and a new library has it again.
#[test]
fn plain_archive_carries_the_preview_of_a_link_item() {
    let t = Tmp::new("arch-plain-link");
    let c = library(&t, "A");
    let s = c.session().unwrap();
    let url = "https://youtu.be/dQw4w9WgXcQ";
    let id = gleanash_store::new_id();
    let preview = crate::backend::make_preview(&picture(12, 64, 36));
    assert!(s.write_link(&id, crate::session::LinkWrite { url, name: "A video", title: "A video", preview, folders: &[], ..Default::default() }).unwrap());
    let pic = add(&c, &t, "pic.png", &picture(3, 40, 30), None);
    let o = export(&c, &t.dir("out"), "archive_plain", json!({}));
    let p = PathBuf::from(o["path"].as_str().unwrap());
    let names: Vec<String> = entries_of(&p, "").into_iter().map(|e| e.0).collect();
    assert_eq!(names.iter().filter(|n| n.starts_with("previews/")).count(), 1, "{names:?}");
    assert!(!names.iter().any(|n| n.contains(&pic) && n.starts_with("previews/")), "an item with an original has its preview made again");
    let to = t.0.join("restored");
    let pc = Control::owned(CtlOptions { app: t.dir("pc2-app"), sync: false, dpapi: false, relay: None, roles: false });
    ok(&pc, json!({"cmd": "archive_open", "path": p, "dir": to, "new_password": PW}));
    let sp = pc.session().unwrap();
    let got = items(&pc, "all");
    let link = got.iter().find(|i| i["id"] == id.as_str()).unwrap();
    assert_eq!((link["link"].clone(), link["has_thumb"].clone(), link["url"].clone()), (json!(true), json!(true), json!(url)), "{link}");
    assert_eq!(sp.read_file(&id, "thumb").unwrap(), s.read_file(&id, "thumb").unwrap(), "the same preview, sealed anew");
    let picture_back = got.iter().find(|i| i["id"] == pic.as_str()).unwrap();
    assert_eq!(picture_back["has_thumb"], true);
}

/// The first format (the library's keys in the head, opened by the library's password) is read: as a new library
/// and into another one. It is not written any more.
#[test]
fn an_archive_of_the_first_format_still_opens() {
    let t = Tmp::new("arch-legacy");
    let a = standard(&t, "A");
    ok(&a.c, json!({"cmd": "relock", "folder": a.locked}));
    let s = a.c.session().unwrap();
    let old = t.dir("old-backup");
    crate::backup_tests::old_format_backup(&s, &old);
    let p = t.0.join("old.gleanash");
    archive::tests_write_legacy(&old, s.data_key().last().unwrap(), &s.lib_id(), &p);
    let (va, vt) = (view(&a.c, "all"), view(&a.c, "trash"));
    let h = ok(&a.c, json!({"cmd": "archive_head", "path": p}));
    assert_eq!((h["kind"].as_str(), h["same_library"].as_bool()), (Some("legacy"), Some(true)), "{h}");
    // The library's password opens it, no other.
    let pc = Control::owned(CtlOptions { app: t.dir("pc2-app"), sync: false, dpapi: false, relay: None, roles: false });
    let to = t.0.join("restored");
    for pw in ["wrong-one", APW] {
        let e = pc.handle_value(json!({"cmd": "archive_open", "path": p, "password": pw, "dir": to, "new_password": PW})).unwrap_err();
        assert_eq!(e.code, "wrong_password", "{pw}");
    }
    assert!(!to.exists() || std::fs::read_dir(&to).unwrap().next().is_none(), "nothing written");
    // As a new library: a new one, not the old library's room.
    ok(&pc, json!({"cmd": "archive_open", "path": p, "password": PW, "dir": to, "new_password": "other-password-9"}));
    assert_ne!(pc.session().unwrap().lib_id(), s.lib_id());
    assert_eq!((view(&pc, "all"), view(&pc, "trash")), (va.clone(), vt));
    ok(&pc, json!({"cmd": "unlock", "folder": a.locked, "pw": LOCK_PW}));
    assert!(items(&pc, "all").iter().any(|i| i["name"] == "foxtrot"));
    // Into another library.
    let b = library(&t, "B");
    let pr = ok(&b, json!({"cmd": "archive_probe", "path": p, "password": PW}));
    assert_eq!((pr["kind"].as_str(), pr["items"].as_u64(), pr["trashed"].as_u64(), pr["locked_items"].as_u64()), (Some("legacy"), Some(4), Some(1), Some(1)), "{pr}");
    let r = ok(&b, json!({"cmd": "archive_import", "path": p, "password": PW, "passwords": {pr["locked"][0]["id"].as_str().unwrap(): LOCK_PW}}));
    assert_eq!((r["added"].as_u64(), r["failed"].as_u64()), (Some(5), Some(0)), "{r}");
    let fox = "foxtrot".to_string();
    let mut want: Vec<&String> = va.keys().chain(std::iter::once(&fox)).collect();
    want.sort();
    assert_eq!(view(&b, "all").keys().collect::<Vec<_>>(), want, "with the locked folder, opened with its password");
}

/// Rewrite one byte of a file.
fn flip(p: &Path, at: u64) {
    let mut b = std::fs::read(p).unwrap();
    b[at as usize] ^= 0x40;
    std::fs::write(p, b).unwrap();
}

/// The short form of the next test, for `tools/sweep fast`: one flipped byte and one cut, of each kind.
#[test]
fn a_flipped_or_cut_archive_is_refused() {
    let t = Tmp::new("arch-bad-short");
    let a = standard(&t, "A");
    let b = library(&t, "B");
    for plain in [false, true] {
        let p = archive_of(&t, &a, plain);
        let good = std::fs::read(&p).unwrap();
        let n = good.len();
        let refused = |name: &str, bytes: &[u8]| {
            let q = t.0.join(format!("{name}-{plain}.gleanash"));
            std::fs::write(&q, bytes).unwrap();
            let e = b.handle_value(json!({"cmd": "archive_import", "path": q, "password": pw_of(plain)})).unwrap_err();
            assert_eq!(e.code, "bad_request", "{name}: {e:?}");
        };
        let mut x = good.clone();
        x[n - 5] ^= 1;
        refused("flip", &x);
        refused("cut", &good[..n - 1]);
    }
}

#[test]
fn damaged_or_cut_archives_are_refused() {
    let t = Tmp::new("arch-bad");
    let a = standard(&t, "A");
    let b = library(&t, "B");
    for plain in [false, true] {
        let p = archive_of(&t, &a, plain);
        let apw = pw_of(plain);
        let good = std::fs::read(&p).unwrap();
        let head = archive::read_head(&p).unwrap();
        let body_at = 13 + serde_json::to_vec(&head.head).unwrap().len() as u64;
        let refused = |name: &str, bytes: &[u8]| {
            let name = format!("{name}-{plain}");
            let q = t.0.join(format!("{name}.gleanash"));
            std::fs::write(&q, bytes).unwrap();
            let e = b.handle_value(json!({"cmd": "archive_import", "path": q, "password": apw})).unwrap_err();
            // A changed `aid` is a wrapped archive key that does not open: the same answer as a wrong password.
            let code = if name.starts_with("aid") && !plain { "wrong_password" } else { "bad_request" };
            assert_eq!(e.code, code, "{name}: {e:?}");
            let to = t.0.join(format!("{name}-new"));
            assert!(b.handle_value(json!({"cmd": "archive_open", "path": q, "password": apw, "dir": to, "new_password": PW})).is_err(), "{name}");
            assert!(!to.join("library.json").exists(), "{name}: no library from a bad archive");
            assert!(std::fs::read_dir(&to).map(|d| d.flatten().all(|e| e.path().is_dir())).unwrap_or(true), "{name}: no file left");
            e.message
        };
        let n = good.len() as u64;
        // A byte of the body: early, middle, in the last segment (or in the hash).
        for at in [body_at + 40, body_at + (n - body_at) / 2, n - 5] {
            let mut x = good.clone();
            x[at as usize] ^= 1;
            refused(&format!("flip{at}"), &x);
        }
        // The head: its aid (the archive key's label; E3b: the library id), and the magic.
        let mut x = good.clone();
        let label = if plain { head.head.lib.clone() } else { head.head.aid.clone() };
        let at = good.windows(label.len()).position(|w| w == label.as_bytes()).unwrap();
        x[at] = if x[at] == b'A' { b'B' } else { b'A' };
        refused("aid", &x);
        let mut x = good.clone();
        x[1] = b'X';
        assert!(refused("magic", &x).contains(&tr("Gleanash 아카이브가 아닙니다").to_string()));
        // Cut: at a segment boundary of the body, in the middle of a segment, one byte short; one byte more.
        let seg = (1u64 << 16) + 16;
        let boundary = body_at + 33 + seg;
        if boundary < n {
            refused("cut-boundary", &good[..boundary as usize]);
        }
        refused("cut-middle", &good[..(n / 2) as usize]);
        refused("cut-one", &good[..(n - 1) as usize]);
        let mut x = good.clone();
        x.push(0);
        refused("longer", &x);
        // PBKDF2 iterations out of bounds in a forged head: refused before deriving (E3a).
        if !plain {
            let mut h = head.head.clone();
            h.iter = 4_000_000_000;
            let json = serde_json::to_vec(&h).unwrap();
            let mut x = archive::MAGIC.to_vec();
            x.push(archive::VERSION);
            x.extend_from_slice(&(json.len() as u32).to_be_bytes());
            x.extend_from_slice(&json);
            x.extend_from_slice(&good[body_at as usize..]);
            let t0 = std::time::Instant::now();
            refused("iter", &x);
            assert!(t0.elapsed() < Duration::from_secs(20));
        }
        // A head of the new format that carries library keys is no archive this app wrote.
        let mut h = head.head.clone();
        h.keys = Some(Default::default());
        let json = serde_json::to_vec(&h).unwrap();
        let mut x = archive::MAGIC.to_vec();
        x.push(archive::VERSION);
        x.extend_from_slice(&(json.len() as u32).to_be_bytes());
        x.extend_from_slice(&json);
        x.extend_from_slice(&good[body_at as usize..]);
        refused("keys-in-head", &x);
        // The good one still opens: nothing above was a false alarm of the reader.
        let q = t.0.join(format!("good-{plain}.gleanash"));
        std::fs::write(&q, &good).unwrap();
        ok(&b, json!({"cmd": "archive_probe", "path": q, "password": apw}));
        flip(&q, n - 1);
        assert!(b.handle_value(json!({"cmd": "archive_import", "path": q, "password": apw})).is_err());
    }
}

/// A metadata entry cannot name or inflate to more than its limit.
#[test]
fn bomb_metadata_is_refused() {
    use archive::Kind;
    use std::io::Write as _;
    let t = Tmp::new("arch-bomb");
    let p = t.0.join("x.body");
    let deflate = |raw: &[u8]| {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(raw).unwrap();
        z.finish().unwrap()
    };
    let zeros = deflate(&vec![0u8; 8 << 20]);
    // A stated length over the entry's limit: refused at the header.
    for (kind, name, over) in [
        (Kind::Legacy, "keys.json", 1u64 << 20),
        (Kind::Legacy, "keyring.json", 16 << 20),
        (Kind::Legacy, "graves.json", 64 << 20),
        (Kind::Legacy, "thumbs.idx", 256 << 20),
        (Kind::Legacy, "library.json", 1 << 30),
        (Kind::Encrypted, "thumbs.idx", 256 << 20),
        (Kind::Encrypted, "dump.json", 1 << 30),
        (Kind::Plain, "dump.json", 1 << 30),
    ] {
        for (method, stated) in [(1, over + 1), (1, u64::MAX)] {
            assert!(archive::tests_body(&p, kind, &[(name, method, &zeros, stated)]).next().is_err(), "{name} {stated}");
        }
    }
    assert!(archive::tests_body(&p, Kind::Legacy, &[("thumbs.pack", 1, &zeros, 8 << 20)]).next().is_err(), "files are never deflated");
    assert!(archive::tests_body(&p, Kind::Plain, &[("previews/ab/abc.bin", 1, &zeros, 8 << 20)]).next().is_err(), "nor are previews");
    assert!(archive::tests_body(&p, Kind::Encrypted, &[("files/ab/abc.bin", 1, &zeros, 8 << 20)]).next().is_err(), "nor originals");
    // A stream that inflates past what it states: stopped one byte past it.
    let mut r = archive::tests_body(&p, Kind::Encrypted, &[("dump.json", 1, &zeros, 1000)]);
    let e = r.next().unwrap().unwrap();
    let mut out = Vec::new();
    assert!(r.copy(&e, &mut out).is_err());
    assert_eq!(out.len(), 1001);
    // An honest one reads.
    let mut r = archive::tests_body(&p, Kind::Encrypted, &[("dump.json", 1, &zeros, 8 << 20)]);
    let e = r.next().unwrap().unwrap();
    assert_eq!(r.read_all(&e).unwrap().len(), 8 << 20);
    assert!(r.next().unwrap().is_none());
    // Stated lengths that overflow their sum: an error, not a panic.
    let mut r = archive::tests_body(&p, Kind::Legacy, &[("keys.json", 1, &zeros, 5), ("thumbs.pack", 0, b"x", u64::MAX)]);
    let e = r.next().unwrap().unwrap();
    assert!(r.read_all(&e).is_err());
    assert!(r.next().is_err());
}

#[test]
fn entry_names_cannot_leave_the_folder() {
    use archive::Kind;
    for kind in [Kind::Legacy, Kind::Encrypted, Kind::Plain] {
        for bad in ["../keys.json", "files/ab/../../x.bin", "files/ab/cd.bin", "files/xx/xx\\..\\y.bin", "files/ab/ab.bin/x", "library.json.bak", "/keys.json", "files/ab/ab:x.bin", "previews/ab/ab/x.bin", "dump.json/x", "files//abc.bin"] {
            assert!(!archive::tests_valid_name(bad, kind), "{kind:?} {bad}");
        }
    }
    // What each kind of archive may hold, and what it may not.
    for good in ["keys.json", "keyring.json", "graves.json", "library.json", "thumbs.idx", "thumbs.pack", "files/ab/abcdef.bin"] {
        assert!(archive::tests_valid_name(good, Kind::Legacy), "{good}");
    }
    for good in ["dump.json", "thumbs.idx", "thumbs.pack", "files/ab/abcdef.bin"] {
        assert!(archive::tests_valid_name(good, Kind::Encrypted), "{good}");
    }
    for good in ["dump.json", "previews/ab/abcdef.bin", "files/ab/abcdef.bin"] {
        assert!(archive::tests_valid_name(good, Kind::Plain), "{good}");
    }
    for (kind, bad) in [(Kind::Encrypted, "keys.json"), (Kind::Encrypted, "library.json"), (Kind::Encrypted, "previews/ab/abcdef.bin"), (Kind::Plain, "thumbs.pack"), (Kind::Plain, "thumbs.idx"), (Kind::Plain, "keys.json"), (Kind::Legacy, "dump.json")] {
        assert!(!archive::tests_valid_name(bad, kind), "{kind:?} {bad}");
    }
}

/// The new formats are read in one pass: the previews before the files, each group in the order of its names (the
/// first format has no order).
#[test]
fn entries_come_in_order() {
    use archive::Kind;
    let t = Tmp::new("arch-order");
    let p = t.0.join("x.body");
    let ok_entries: [(&str, u8, &[u8], u64); 4] = [("dump.json", 0, b"{}", 2), ("previews/ab/abc.bin", 0, b"x", 1), ("files/ab/abc.bin", 0, b"y", 1), ("files/cd/cde.bin", 0, b"z", 1)];
    let mut r = archive::tests_body(&p, Kind::Plain, &ok_entries);
    for _ in 0..4 {
        let e = r.next().unwrap().unwrap();
        r.skip(&e).unwrap();
    }
    assert!(r.next().unwrap().is_none());
    for bad in [
        // The files before a preview, a file after a later one, the same name twice, a top-level entry after the files.
        [("dump.json", 0u8, &b"{}"[..], 2u64), ("files/ab/abc.bin", 0, b"y", 1), ("previews/ab/abc.bin", 0, b"x", 1), ("dump.json", 0, b"{}", 2)],
        [("dump.json", 0, b"{}", 2), ("files/cd/cde.bin", 0, b"z", 1), ("files/ab/abc.bin", 0, b"y", 1), ("dump.json", 0, b"{}", 2)],
        [("dump.json", 0, b"{}", 2), ("files/ab/abc.bin", 0, b"y", 1), ("files/ab/abc.bin", 0, b"y", 1), ("dump.json", 0, b"{}", 2)],
        [("dump.json", 0, b"{}", 2), ("files/ab/abc.bin", 0, b"y", 1), ("dump.json", 0, b"{}", 2), ("dump.json", 0, b"{}", 2)],
    ] {
        let mut r = archive::tests_body(&p, Kind::Plain, &bad);
        let mut seen_error = false;
        for _ in 0..4 {
            match r.next() {
                Ok(Some(e)) => r.skip(&e).unwrap(),
                Ok(None) => break,
                Err(_) => {
                    seen_error = true;
                    break;
                }
            }
        }
        assert!(seen_error, "{bad:?}");
    }
}

// ---------------------------------------------------------------- stopped exports

#[test]
fn a_stopped_export_leaves_nothing() {
    let t = Tmp::new("stop");
    let a = standard(&t, "A");
    let s = a.c.session().unwrap();
    for format in ["eagle", "folder", "archive", "archive_plain"] {
        let out = t.dir(&format!("out-{format}"));
        let cancel = AtomicBool::new(false);
        let o = crate::export::export(&s, &out, &ExportOptions { format: format.into(), archive_password: APW.into(), archive_password2: APW.into(), ..Default::default() }, &cancel, &|p| {
            if p.phase == "items" && p.done >= 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap();
        assert!(o.cancelled, "{format}: {o:?}");
        assert_eq!(o.path, "", "{format}");
        assert!(listing(&out).is_empty(), "{format}: {:?}", listing(&out));
    }
    // A `.part` left by an export that was killed is replaced, and never read as an archive.
    let out = t.dir("out-killed");
    let p = PathBuf::from(export(&a.c, &out, "archive", json!({}))["path"].as_str().unwrap());
    let good = std::fs::read(&p).unwrap();
    std::fs::remove_file(&p).unwrap();
    let part = crate::export::part_of(&p);
    std::fs::write(&part, &good[..good.len() / 2]).unwrap();
    assert!(a.c.handle_value(json!({"cmd": "archive_probe", "path": part, "password": APW})).is_err());
    let p2 = PathBuf::from(export(&a.c, &out, "archive", json!({}))["path"].as_str().unwrap());
    assert_eq!(p2, p, "the same name again");
    assert!(!part.exists(), "the old part was removed");
    assert_eq!(listing(&out).len(), 1);
}

#[test]
fn exports_refuse_the_library_folder() {
    let t = Tmp::new("inside");
    let c = library(&t, "A");
    let e = c.handle_value(json!({"cmd": "export_library", "dir": t.0.join("A"), "format": "folder"})).unwrap_err();
    assert_eq!(e.code, "bad_request");
    let e = c.handle_value(json!({"cmd": "export_library", "dir": t.0.join("A"), "format": "zip"})).unwrap_err();
    assert_eq!(e.code, "bad_request");
}

// ---------------------------------------------------------------- hostile record fields

/// Give an item an extension no file import would: any device of the library can write the field.
fn set_ext(c: &Control, id: &str, ext: &str) {
    let s = c.session().unwrap();
    s.edit_items(&[id.to_string()], &|d, c, now| {
        let mut f = d.file.clone();
        f.ext = ext.into();
        d.set_file(f, c, now);
        Ok(())
    })
    .unwrap();
    // The view hands a plain extension on and empties any other.
    let shown = if gleanash_core::merge::safe_ext(ext) { ext } else { "" };
    assert_eq!(s.item_of(id).unwrap().ext, shown);
}

/// Neither an Eagle export nor a folder export writes anything outside itself, whatever the extension says;
/// an Eagle export keeps a plain extension only, and a shell extension gets `.txt`.
#[test]
fn hostile_extensions_stay_inside_the_export() {
    let t = Tmp::new("hostile-ext");
    let c = library(&t, "A");
    // (name, ext) and the file and `name`/`ext` of the Eagle export.
    let cases: [(&str, &str, &str, &str, &str); 6] = [
        // From `<info>\a.x..` five levels up is the folder that holds `out`.
        ("a", r"x..\..\..\..\..\evil.bat", "a", "a", ""),
        ("b", "png/../../evil", "b", "b", ""),
        ("c", "jpg:stream", "c", "c", ""),
        ("d", "abcdefghijk", "d", "d", ""),
        ("e", "lnk", "e.lnk.txt", "e.lnk", "txt"),
        ("f", "PNG", "f.PNG", "f", "PNG"),
    ];
    // The view already empties the first four; the export's own check stays as the second line.
    assert!(cases[..4].iter().all(|(_, ext, ..)| plain_ext(ext).is_empty()));
    let mut ids = vec![];
    for (i, (name, ext, ..)) in cases.iter().enumerate() {
        let id = add(&c, &t, &format!("{name}.png"), &picture(60 + i as u8, 12, 12), None);
        set_ext(&c, &id, ext);
        ids.push(id);
    }
    let before = listing(&t.0.join("src"));
    let out = t.dir("out");
    let o = export(&c, &out, "eagle", json!({}));
    assert_eq!((o["items"].as_u64(), o["failed"].as_u64()), (Some(6), Some(0)), "{o}");
    let lib = PathBuf::from(o["path"].as_str().unwrap());
    for ((name, _, file, meta_name, meta_ext), id) in cases.iter().zip(&ids) {
        let info = lib.join("images").join(format!("{}.info", eagle_id("item", id)));
        let mut got = listing(&info);
        got.retain(|f| f != "metadata.json" && !f.ends_with("_thumbnail.png"));
        assert_eq!(got, vec![file.to_string()], "{name}");
        let m: Value = serde_json::from_slice(&std::fs::read(info.join("metadata.json")).unwrap()).unwrap();
        assert_eq!((m["name"].as_str(), m["ext"].as_str()), (Some(*meta_name), Some(*meta_ext)), "{name}");
    }
    let o = export(&c, &out, "folder", json!({}));
    assert_eq!((o["items"].as_u64(), o["failed"].as_u64()), (Some(6), Some(0)), "{o}");
    let root = PathBuf::from(o["path"].as_str().unwrap());
    assert!(root.join("e.lnk.txt").is_file(), "{:?}", listing(&root));
    // The one-off "export" of chosen items.
    let one = t.dir("one");
    ok(&c, json!({"cmd": "export", "ids": ids, "dir": one}));
    assert_eq!(listing(&one).len(), 6, "{:?}", listing(&one));
    assert!(one.join("e.lnk.txt").is_file(), "{:?}", listing(&one));
    // Nothing anywhere else: not beside the exports, not in the folders above them.
    assert_eq!(listing(&t.0.join("src")), before);
    let stray: Vec<String> = listing(&t.0).into_iter().filter(|f| f.contains("evil") && !f.starts_with("out/") && !f.starts_with("one/")).collect();
    assert_eq!(stray, Vec::<String>::new());
    assert!(!t.0.parent().unwrap().join("evil.bat").exists() && !t.0.join("evil.bat").exists() && !out.join("evil.bat").exists());
}

/// A link file is written for a web address only: not for one that would add keys to the file or be run.
#[test]
fn only_web_addresses_become_link_files() {
    assert_eq!(shortcut("https://example.com/a?b=%EA%B0%80").unwrap(), b"[InternetShortcut]\r\nURL=https://example.com/a?b=%EA%B0%80\r\n");
    let bad = ["https://example.com/\r\nIconFile=\\\\host\\x.ico", "https://example.com/\nIDList=", "https://example.com/a\u{0}", "file:///C:/Windows/notepad.exe", r"\\host\share\x.exe", r"C:\x.exe", "javascript:alert(1)", "https://example.com/%PATH%", ""];
    for u in bad {
        assert!(shortcut(u).is_none(), "{u:?}");
    }
    let t = Tmp::new("hostile-url");
    let c = library(&t, "A");
    let urls = ["https://example.com/ok", "https://example.com/\r\nIconFile=\\\\host\\x.ico", "file:///C:/Windows/notepad.exe"];
    for (i, u) in urls.iter().enumerate() {
        let id = ok(&c, json!({"cmd": "address", "url": "https://example.com"})).as_str().unwrap().to_string();
        ok(&c, json!({"cmd": "edit", "ids": [id], "edit": {"name": format!("n{i}")}}));
        // Written as another device would: this app's own edit takes a web address only.
        c.session()
            .unwrap()
            .edit_items(std::slice::from_ref(&id), &|d, c, now| {
                d.set_url(u, c, now);
                Ok(())
            })
            .unwrap();
        assert_eq!(ok(&c, json!({"cmd": "item", "id": id}))["url"].as_str(), Some(*u));
    }
    for format in ["folder", "eagle"] {
        let o = export(&c, &t.dir("out"), format, json!({}));
        assert_eq!((o["items"].as_u64(), o["failed"].as_u64()), (Some(1), Some(2)), "{format}: {o}");
        let root = PathBuf::from(o["path"].as_str().unwrap());
        let links: Vec<String> = listing(&root).into_iter().filter(|f| f.ends_with(".url")).collect();
        assert_eq!(links.len(), 1, "{format}: {links:?}");
        assert_eq!(std::fs::read(root.join(&links[0])).unwrap(), b"[InternetShortcut]\r\nURL=https://example.com/ok\r\n", "{format}");
    }
}

/// The temporary names of the exports are new ones: a file or folder of the person's called like the old
/// `.part` names is neither written over nor removed.
#[test]
fn exports_leave_the_persons_part_files_alone() {
    let t = Tmp::new("own-part");
    let c = library(&t, "A");
    let id = add(&c, &t, "x.png", &picture(7, 12, 12), None);
    let out = t.dir("out");
    let mine = ["x.part", "x.png.part", "A.part", "A.library.part", "A.gleanash.part", "A.gl-notes.part"];
    for m in mine {
        std::fs::write(out.join(m), m.as_bytes()).unwrap();
    }
    ok(&c, json!({"cmd": "export", "ids": [id], "dir": out}));
    assert!(out.join("x.png").is_file());
    for format in ["folder", "eagle", "archive", "archive_plain"] {
        let o = export(&c, &out, format, json!({}));
        assert_eq!((o["items"].as_u64(), o["stopped"].as_str()), (Some(1), Some("")), "{format}: {o}");
    }
    for m in mine {
        assert_eq!(std::fs::read(out.join(m)).ok().as_deref(), Some(m.as_bytes()), "{m}");
    }
    let mut want = mine.to_vec();
    want.sort();
    assert_eq!(parts(&out), want);
}

/// Every decrypted file this desktop writes carries the Mark of the Web (macOS: the quarantine attribute).
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn written_originals_are_marked_as_from_the_internet() {
    #[cfg(windows)]
    fn marked(p: &Path) {
        let mut s = p.as_os_str().to_owned();
        s.push(":Zone.Identifier");
        assert_eq!(std::fs::read(s).ok().as_deref(), Some(&b"[ZoneTransfer]\r\nZoneId=3\r\n"[..]), "{}", p.display());
    }
    #[cfg(target_os = "macos")]
    fn marked(p: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
        let mut buf = [0u8; 256];
        let n = unsafe { libc::getxattr(c.as_ptr(), c"com.apple.quarantine".as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0) };
        assert!(n > 0, "no quarantine attribute: {}", p.display());
        let v = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
        assert!(v.starts_with("0081;") && v.ends_with(";Gleanash;"), "{v}");
        // For the task report: `GLEANASH_TEST_KEEP_MARKED=<dir>` copies the first one there.
        if let Some(d) = std::env::var_os("GLEANASH_TEST_KEEP_MARKED") {
            let _ = std::fs::copy(p, std::path::Path::new(&d).join(p.file_name().unwrap()));
        }
    }
    let t = Tmp::new("motw");
    let c = library(&t, "A");
    let (one, two) = (folder(&c, "One", None), folder(&c, "Two", None));
    let id = add(&c, &t, "x.png", &picture(8, 12, 12), Some(&one));
    ok(&c, json!({"cmd": "patch", "item": id, "patch": {"folders": [one, two]}}));
    let link = ok(&c, json!({"cmd": "address", "url": "https://example.com/page"})).as_str().unwrap().to_string();
    ok(&c, json!({"cmd": "edit", "ids": [link], "edit": {"name": "page"}}));
    // The one-off "export".
    let out = t.dir("out");
    ok(&c, json!({"cmd": "export", "ids": [id], "dir": out}));
    marked(&out.join("x.png"));
    // A media folder: the copy for the second folder too, and the link file.
    let o = export(&c, &out, "folder", json!({}));
    let root = PathBuf::from(o["path"].as_str().unwrap());
    for f in ["One/x.png", "Two/x.png", "page.url"] {
        marked(&root.join(f));
    }
    // An Eagle library.
    let o = export(&c, &out, "eagle", json!({}));
    let lib = PathBuf::from(o["path"].as_str().unwrap());
    marked(&lib.join("images").join(format!("{}.info", eagle_id("item", &id))).join("x.png"));
    // The temporary copies of "open original", copy and drag out.
    let s = c.session().unwrap();
    let it = s.library().item(&id).cloned().unwrap();
    let copies = crate::plaincopies::PlainCopies::new(&t.dir("copies-app"), &t.dir("copies-temp"));
    use crate::plaincopies::Purpose;
    for purpose in Purpose::ALL {
        marked(&copies.create(&s, &it, purpose, &|_| {}).unwrap());
    }
    assert_eq!(copies.clear_all().deleted, 3, "a marked copy is still ours");
}

// ---------------------------------------------------------------- mood boards

fn named(c: &Control, name: &str) -> String {
    items(c, "all").into_iter().chain(items(c, "trash")).find(|i| i["name"] == name).unwrap_or_else(|| panic!("no item {name}"))["id"].as_str().unwrap().to_string()
}

fn board(c: &Control, name: &str, folder: Option<&str>, on: &[&str]) -> String {
    ok(c, json!({"cmd": "board_new", "name": name, "folder": folder, "items": on}))["id"].as_str().unwrap().to_string()
}

/// The names of the items a board shows (sorted), and how many of its pictures show none.
fn shows(c: &Control, id: &str) -> (Vec<String>, usize) {
    let b = ok(c, json!({"cmd": "board_get", "id": id}));
    let all: Vec<Value> = items(c, "all").into_iter().chain(items(c, "trash")).collect();
    let refs = b["refs"].as_object().unwrap();
    let mut names: Vec<String> = refs.values().map(|r| all.iter().find(|i| i["id"] == *r).unwrap()["name"].as_str().unwrap().to_string()).collect();
    names.sort();
    let pictures = b["elements"].as_object().unwrap().values().filter(|e| e["t"] == "img").count();
    (names, pictures - refs.len())
}

/// The elements of a board without what names an item (`src`), by element id.
fn placed(c: &Control, id: &str) -> Value {
    let mut els = ok(c, json!({"cmd": "board_get", "id": id}))["elements"].clone();
    for e in els.as_object_mut().unwrap().values_mut() {
        e.as_object_mut().unwrap().remove("src");
    }
    els
}

/// The Eagle library and the media folder leave boards out and count them; the
/// archive carries them as records, opened as a new library or imported into one.
#[test]
fn boards_are_skipped_by_eagle_and_folder_and_come_back_from_the_archive() {
    let t = Tmp::new("boardexp");
    let a = standard(&t, "A");
    let (alpha, charlie, echo, foxtrot) = (named(&a.c, "alpha"), named(&a.c, "charlie"), named(&a.c, "echo"), named(&a.c, "foxtrot"));
    let mood = board(&a.c, "mood", None, &[&alpha, &charlie, &echo]); // echo is in the trash
    ok(&a.c, json!({"cmd": "board_edit", "id": mood, "put": {"note1": {"t": "txt", "text": "손 모양", "w": 3000, "size": 320, "bg": true, "z": "b0"}}}));
    ok(&a.c, json!({"cmd": "patch", "item": mood, "patch": {"tags": ["pose"], "star": 3}}));
    let secret = board(&a.c, "secret", Some(&a.locked), &[&foxtrot]);
    assert_eq!(shows(&a.c, &mood), (vec!["alpha".into(), "charlie".into(), "echo".into()], 0));

    let p = ok(&a.c, json!({"cmd": "export_probe", "format": "folder"}));
    assert_eq!((p["items"].as_u64(), p["boards"].as_u64()), (Some(5), Some(2)), "{p}");
    let p = ok(&a.c, json!({"cmd": "export_probe", "format": "eagle", "include_deleted": true}));
    assert_eq!((p["items"].as_u64(), p["boards"].as_u64()), (Some(6), Some(2)), "{p}");
    let o = export(&a.c, &t.dir("out-folder"), "folder", json!({}));
    assert_eq!((o["items"].as_u64(), o["skipped_boards"].as_u64(), o["failed"].as_u64(), o["skipped_missing"].as_u64()), (Some(5), Some(2), Some(0), Some(0)), "{o}");
    assert_eq!(listing(&PathBuf::from(o["path"].as_str().unwrap())).len(), 6, "the pictures only, as without boards");
    let o = export(&a.c, &t.dir("out-eagle"), "eagle", json!({"include_deleted": true}));
    assert_eq!((o["items"].as_u64(), o["skipped_boards"].as_u64(), o["failed"].as_u64(), o["skipped_missing"].as_u64()), (Some(6), Some(2), Some(0), Some(0)), "{o}");

    let p = ok(&a.c, json!({"cmd": "export_probe", "format": "archive"}));
    assert_eq!((p["items"].as_u64(), p["boards"].as_u64(), p["missing"].as_u64()), (Some(8), Some(0), Some(0)), "{p}");
    let o = export(&a.c, &t.dir("out-arch"), "archive", json!({}));
    assert_eq!((o["items"].as_u64(), o["skipped_boards"].as_u64(), o["skipped_missing"].as_u64()), (Some(8), Some(0), Some(0)), "a board has no original to miss: {o}");
    let file = o["path"].as_str().unwrap().to_string();

    // Opened as a new library: the same records.
    let pc = Control::owned(CtlOptions { app: t.dir("pc2-app"), sync: false, dpapi: false, relay: None, roles: false });
    let to = t.0.join("restored");
    ok(&pc, json!({"cmd": "archive_open", "path": file, "password": APW, "dir": to, "new_password": PW}));
    ok(&pc, json!({"cmd": "unlock", "folder": a.locked, "pw": LOCK_PW}));
    for id in [&mood, &secret] {
        let get = |c: &Control| ok(c, json!({"cmd": "board_get", "id": id}));
        assert_eq!(get(&pc), get(&a.c), "the board as it was");
    }

    // Into another library: new items, and new boards that point at them.
    let b = library(&t, "B");
    add(&b, &t, "charlie-copy.png", &picture(30, 30, 30), None); // the same picture as charlie
    let pr = ok(&b, json!({"cmd": "archive_probe", "path": file, "password": APW}));
    let lock_id = pr["locked"][0]["id"].as_str().unwrap().to_string();
    let import = json!({"cmd": "archive_import", "path": file, "password": APW, "passwords": {lock_id.clone(): LOCK_PW}});
    let r = ok(&b, import.clone());
    assert_eq!((r["added"].as_u64(), r["merged"].as_u64(), r["failed"].as_u64(), r["skipped_deleted"].as_u64()), (Some(6), Some(1), Some(0), Some(1)), "{r}");
    let (mb, sb) = (named(&b, "mood"), named(&b, "secret"));
    assert_ne!(mb, mood);
    assert_eq!(shows(&b, &mb), (vec!["alpha".into(), "charlie-copy".into()], 1), "echo stayed in the archive's trash: a deleted item's cell");
    assert_eq!(shows(&b, &sb), (vec!["foxtrot".into()], 0));
    assert_eq!(placed(&b, &mb), placed(&a.c, &mood), "the same places, layers and text");
    let card = items(&b, "all").into_iter().find(|i| i["id"] == mb.as_str()).unwrap();
    assert_eq!((card["tags"].clone(), card["star"].clone(), card["board"]["n"].clone()), (json!(["pose"]), json!(3), json!(4)), "{card}");
    // Again: nothing, not even a commit.
    let v = vector(&b);
    let r = ok(&b, import.clone());
    assert_eq!((r["added"].as_u64(), r["failed"].as_u64()), (Some(0), Some(0)), "{r}");
    assert_eq!(vector(&b), v);
    // With the trash: echo comes, and the board already here stays as it is, its cell found by content.
    let r = ok(&b, json!({"cmd": "archive_import", "path": file, "password": APW, "include_deleted": true}));
    assert_eq!((r["added"].as_u64(), r["failed"].as_u64()), (Some(1), Some(0)), "{r}");
    assert_eq!(shows(&b, &mb), (vec!["alpha".into(), "charlie-copy".into(), "echo".into()], 0));

    // Into its own library: the boards are there already.
    let n = items(&a.c, "all").len();
    let r = ok(&a.c, import.clone());
    assert_eq!((r["added"].as_u64(), r["failed"].as_u64()), (Some(0), Some(0)), "{r}");
    assert_eq!(items(&a.c, "all").len(), n);

    // A library where alpha's folder is locked: the board outside that lock does not take alpha.
    let d = library(&t, "D");
    let travel = folder(&d, "Travel", None);
    ok(&d, json!({"cmd": "lock", "folder": travel, "pw": LOCK_PW}));
    let r = ok(&d, json!({"cmd": "archive_import", "path": file, "password": APW}));
    assert_eq!((r["failed"].as_u64(), r["skipped_protected"].as_u64()), (Some(0), Some(2)), "the locked folder's item and board: {r}");
    let md = named(&d, "mood");
    assert_eq!(shows(&d, &md), (vec!["charlie".into()], 1), "echo is a deleted cell; alpha is not on it");
    assert!(items(&d, "all").iter().all(|i| i["name"] != "secret"));
}

/// What the delete confirmation counts, and a board is no file to hand out.
#[test]
fn boards_that_lose_a_picture_are_counted_and_a_board_gives_no_file() {
    let t = Tmp::new("boarduse");
    let c = library(&t, "A");
    let p = add(&c, &t, "p.png", &picture(1, 20, 20), None);
    let q = add(&c, &t, "q.png", &picture(2, 20, 20), None);
    let r = add(&c, &t, "r.png", &picture(3, 20, 20), None);
    let one = board(&c, "one", None, &[&p, &q]);
    let two = board(&c, "two", None, &[&p]);
    board(&c, "empty", None, &[]);
    let using = |ids: &[&String], trash: bool| ok(&c, json!({"cmd": "boards_using", "ids": ids, "trash": trash}))["count"].as_u64().unwrap();
    assert_eq!((using(&[&p], false), using(&[&q], false), using(&[&r], false), using(&[&p, &q], false)), (2, 1, 0, 2));
    assert_eq!(using(&[&p, &one], false), 1, "a board that goes with them is not counted");
    assert_eq!(using(&[], true), 0, "nothing in the trash");
    ok(&c, json!({"cmd": "batch", "req": {"ids": [p, two], "action": "trash"}}));
    assert_eq!(using(&[], true), 1, "the whole trash: `two` goes with it, `one` loses p");
    assert_eq!(using(&[&p], false), 2, "a board in the trash that stays is counted");

    // No file of a board: nothing goes to the clipboard, a folder or another app; beside pictures it is left out.
    for req in [json!({"cmd": "copy", "ids": [one]}), json!({"cmd": "export", "ids": [one], "dir": t.dir("out")}), json!({"cmd": "open_external", "id": one})] {
        let e = c.handle_value(req.clone()).unwrap_err();
        assert_eq!(e.code, "bad_request", "{req}");
    }
    assert!(listing(&t.dir("out")).is_empty());
    ok(&c, json!({"cmd": "export", "ids": [one, q], "dir": t.dir("out")}));
    assert_eq!(listing(&t.dir("out")), vec!["q.png"]);
    assert_eq!(c.drag_files(&[one.clone(), q.clone()]).unwrap().len(), 1);
    assert_eq!(c.drag_files(std::slice::from_ref(&one)).unwrap().len(), 0);
}
