//! Eagle import on a synthetic Eagle library made here (made-up names,
//! generated pictures): every field's mapping, the folder tree, items in
//! several folders, bookmarks, deleted items and protected folders both
//! ways, a second import that changes nothing, resuming after a cancel,
//! damaged and missing entries, path tricks, and that the Eagle folder is
//! never written.

use super::*;
use crate::control::{Control, Options as CtlOptions};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join("gleanash-eagle-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(d.join("app")).unwrap();
        Tmp(d)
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

fn picture(seed: u8, w: u32, h: u32, fmt: image::ImageFormat) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([seed, (x * 7 + seed as u32) as u8, (y * 5) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), fmt).unwrap();
    out
}

const PNG: image::ImageFormat = image::ImageFormat::Png;
const JPG: image::ImageFormat = image::ImageFormat::Jpeg;
const SECRET_PW: &str = "hunter2-made-up";
const SECRET_TIP: &str = "made-up-tip-text";
const T0: f64 = 1_600_000_000_000.0;

/// A made-up Eagle library on disk.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(dir: &Path) -> Fixture {
        let root = dir.join("Made Up.library");
        std::fs::create_dir_all(root.join("images")).unwrap();
        let folder = |id: &str, name: &str, children: Value| json!({"id": id, "name": name, "description": "", "children": children, "modificationTime": T0, "tags": [], "password": "", "passwordTips": ""});
        let mut secret = folder("FSECRET", "Secret", json!([folder("FINNER", "Inner", json!([]))]));
        secret["password"] = json!(SECRET_PW);
        secret["passwordTips"] = json!(SECRET_TIP);
        let mut travel = folder("FTRAVEL", "Travel", json!([folder("FMOUNT", "Mountains", json!([])), folder("FSEA", "Sea", json!([]))]));
        travel["description"] = json!("a description");
        travel["tags"] = json!(["auto"]);
        let meta = json!({
            "folders": [travel, secret, folder("FEMPTY", "Empty", json!([]))],
            "smartFolders": [{"id": "S1", "name": "smart", "conditions": []}],
            "quickAccess": [{"type": "folder", "id": "FTRAVEL"}],
            "tagsGroups": [{"id": "G1", "name": "group", "tags": ["sky"]}, {"id": "G2", "name": "g2", "tags": []}],
            "modificationTime": T0, "applicationVersion": "4.0.0"
        });
        std::fs::write(root.join("metadata.json"), serde_json::to_vec_pretty(&meta).unwrap()).unwrap();
        std::fs::write(root.join("saved-filters.json"), b"[{\"id\":\"x\"}]").unwrap();
        std::fs::write(root.join("tags.json"), b"{\"historyTags\":[],\"starredTags\":[]}").unwrap();
        std::fs::write(root.join("mtime.json"), b"{}").unwrap();
        std::fs::create_dir_all(root.join("backup")).unwrap();
        Fixture { root }
    }

    fn info(&self, id: &str) -> PathBuf {
        let d = self.root.join("images").join(format!("{id}.info"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An item: metadata (`extra` overrides), its original, and a thumbnail.
    fn item(&self, id: &str, name: &str, ext: &str, bytes: &[u8], extra: Value) {
        let d = self.item_without_original(id, name, ext, bytes, extra);
        std::fs::write(d.join(format!("{name}.{ext}")), bytes).unwrap();
    }

    /// The same with the original (`bytes`) missing; returns the item's folder.
    /// Never written rather than written and removed: a scanner holding the new
    /// file moves the folder's modified time again when it lets go, and the
    /// "only read" check below then sees a change.
    fn item_without_original(&self, id: &str, name: &str, ext: &str, bytes: &[u8], extra: Value) -> PathBuf {
        let d = self.info(id);
        let mut m = json!({
            "id": id, "name": name, "size": bytes.len(), "btime": T0, "mtime": T0 + 5.0, "ext": ext, "tags": [], "folders": [],
            "isDeleted": false, "url": "", "annotation": "", "modificationTime": T0 + 9.0, "height": 30, "width": 40,
            "lastModified": T0 + 9.0, "palettes": [{"color": [1, 2, 3], "ratio": 50}],
        });
        for (k, v) in extra.as_object().unwrap() {
            m[k] = v.clone();
        }
        std::fs::write(d.join("metadata.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        std::fs::write(d.join(format!("{name}_thumbnail.png")), picture(250, 20, 12, PNG)).unwrap();
        d
    }

    /// Every file under the root: path, length, modified time.
    fn listing(&self) -> Vec<(String, u64, SystemTime)> {
        fn walk(d: &Path, out: &mut Vec<(String, u64, SystemTime)>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let m = std::fs::symlink_metadata(e.path()).unwrap();
                if m.is_dir() {
                    walk(&e.path(), out);
                }
                out.push((e.path().display().to_string(), m.len(), m.modified().unwrap()));
            }
        }
        let mut v = vec![];
        walk(&self.root, &mut v);
        v.sort();
        v
    }
}

/// The standard fixture: what each item is for is in its name.
fn standard(dir: &Path) -> Fixture {
    let f = Fixture::new(dir);
    let a = picture(10, 64, 48, PNG);
    f.item("AAAAAAAAAAAA1", "Alpha", "png", &a, json!({"tags": ["sky", "#blue", " "], "star": 4, "annotation": "note for alpha", "url": "https://example.com/alpha", "folders": ["FMOUNT"], "btime": T0}));
    f.item("BBBBBBBBBBBB2", "Bravo", "jpg", &picture(20, 50, 80, JPG), json!({"folders": ["FMOUNT", "FSEA"], "btime": T0 + 1000.0}));
    f.item("CCCCCCCCCCCC3", "Clip", "mp4", b"\0\0\0\x18ftypmp42 not really a video, made up bytes", json!({"duration": 3.5, "folders": ["FTRAVEL"]}));
    // A bookmark: the `.url` file and its picture.
    let d = f.info("DDDDDDDDDDDD4");
    std::fs::write(d.join("metadata.json"), serde_json::to_vec(&json!({"id": "DDDDDDDDDDDD4", "name": "Delta page", "ext": "url", "url": "https://example.org/delta", "tags": ["web"], "folders": [], "isDeleted": false, "btime": T0 + 2000.0, "modificationTime": T0 + 2000.0, "noThumbnail": false})).unwrap()).unwrap();
    std::fs::write(d.join("Delta page.url"), b"[InternetShortcut]\r\nURL=https://example.org/delta\r\n").unwrap();
    std::fs::write(d.join("Delta page_thumbnail.png"), picture(90, 120, 60, PNG)).unwrap();
    f.item("EEEEEEEEEEEE5", "Echo deleted", "png", &picture(30, 40, 40, PNG), json!({"isDeleted": true, "deletedTime": T0 + 50.0, "tags": ["gone"]}));
    f.item("FFFFFFFFFFFF6", "Foxtrot secret", "png", &picture(40, 40, 40, PNG), json!({"folders": ["FSECRET"]}));
    f.item("GGGGGGGGGGGG7", "Golf inner", "png", &picture(50, 40, 40, PNG), json!({"folders": ["FINNER"], "star": 2}));
    // Damaged metadata.
    let d = f.info("HHHHHHHHHHHH8");
    std::fs::write(d.join("metadata.json"), b"{not json").unwrap();
    std::fs::write(d.join("Hotel.png"), picture(60, 10, 10, PNG)).unwrap();
    // The original is missing (only metadata and the thumbnail).
    f.item_without_original("IIIIIIIIIIII9", "India", "png", &picture(70, 10, 10, PNG), json!({}));
    // Path tricks in the name: the file it names lies outside the .info folder.
    std::fs::write(f.root.join("images/evil.png"), picture(80, 10, 10, PNG)).unwrap();
    std::fs::write(f.root.join("evil.png"), picture(81, 10, 10, PNG)).unwrap();
    let d = f.info("JJJJJJJJJJJJ0");
    std::fs::write(d.join("metadata.json"), serde_json::to_vec(&json!({"id": "JJJJJJJJJJJJ0", "name": "../../evil", "ext": "png", "folders": [], "tags": []})).unwrap()).unwrap();
    let d = f.info("JJJJJJJJJJJJ1");
    std::fs::write(d.join("metadata.json"), serde_json::to_vec(&json!({"id": "JJJJJJJJJJJJ1", "name": "..\\evil", "ext": "png", "folders": [], "tags": []})).unwrap()).unwrap();
    // The same picture as Alpha, elsewhere and with another tag: merged into Alpha.
    f.item("KKKKKKKKKKKK1", "Kilo copy", "png", &a, json!({"tags": ["dup"], "folders": ["FSEA"], "star": 1}));
    // Not an item folder, and a stray file: ignored.
    std::fs::write(f.root.join("images/desktop.ini"), b"[x]").unwrap();
    f
}

fn ctl(t: &Tmp) -> Arc<Control> {
    let c = Control::owned(CtlOptions { app: t.0.join("app"), sync: false, dpapi: false, relay: None, roles: false });
    c.handle_value(json!({"cmd": "create", "dir": t.0.join("lib"), "name": "T", "password": "password1"})).unwrap();
    c
}

fn ok(c: &Control, v: Value) -> Value {
    let what = v.to_string();
    c.handle_value(v).unwrap_or_else(|e| panic!("{what}: {e:?}"))
}

fn items(c: &Control, view: &str) -> Vec<Value> {
    ok(c, json!({"cmd": "list", "query": {"view": view}, "limit": 1000}))["items"].as_array().unwrap().clone()
}

fn by_name<'a>(v: &'a [Value], name: &str) -> &'a Value {
    v.iter().find(|i| i["name"] == name).unwrap_or_else(|| panic!("no item {name}"))
}

fn folder_id(c: &Control, name: &str) -> String {
    let fs = ok(c, json!({"cmd": "folders"}));
    fs.as_array().unwrap().iter().find(|f| f["name"] == name).unwrap_or_else(|| panic!("no folder {name}"))["id"].as_str().unwrap().to_string()
}

fn strs(v: &Value) -> Vec<String> {
    let mut x: Vec<String> = serde_json::from_value(v.clone()).unwrap_or_default();
    x.sort();
    x
}

/// Junctions need no privilege on Windows (`mklink /J`).
fn junction(link: &Path, target: &Path) -> bool {
    std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target).output().is_ok_and(|o| o.status.success())
}

#[test]
fn probe_then_import_maps_every_field() {
    let t = Tmp::new("map");
    let f = standard(&t.0);
    // A junction to a folder outside the library, named like an item folder.
    let outside = t.0.join("outside");
    std::fs::create_dir_all(outside.join("x")).unwrap();
    std::fs::write(outside.join("metadata.json"), serde_json::to_vec(&json!({"name": "x", "ext": "png"})).unwrap()).unwrap();
    std::fs::write(outside.join("x.png"), picture(1, 9, 9, PNG)).unwrap();
    let linked = junction(&f.root.join("images/LLLLLLLLLLLL1.info"), &outside);
    let before = f.listing();
    let c = ctl(&t);

    let p = ok(&c, json!({"cmd": "eagle_probe", "path": f.root}));
    let n_entries = 12 + linked as u64;
    assert_eq!(p["items"], n_entries, "{p}");
    assert_eq!(p["name"], "Made Up");
    assert_eq!(p["deleted"], 1);
    assert_eq!(p["bookmarks"], 1);
    assert_eq!(p["videos"], 1);
    assert_eq!(p["folders"], 6);
    assert_eq!(p["protected"], json!(["Secret"]));
    assert_eq!(p["protected_items"], 2);
    assert_eq!(p["multi_folder"], 1);
    assert_eq!(p["starred"], 3);
    assert_eq!(p["unreadable"], 1 + linked as u64, "{p}");
    assert_eq!(p["missing"], 3, "India, and the two path tricks: {p}");
    let ni = &p["not_imported"];
    assert_eq!((ni["smart_folders"].as_u64(), ni["quick_access"].as_u64(), ni["tag_groups"].as_u64(), ni["saved_filters"].as_u64()), (Some(1), Some(1), Some(2), Some(1)));
    assert_eq!((ni["folder_descriptions"].as_u64(), ni["folder_tags"].as_u64()), (Some(1), Some(1)));
    assert!(!p.to_string().contains(SECRET_PW) && !p.to_string().contains(SECRET_TIP));

    let o = ok(&c, json!({"cmd": "eagle_import", "path": f.root}));
    let text = o.to_string();
    assert!(!text.contains(SECRET_PW) && !text.contains(SECRET_TIP), "{text}");
    assert_eq!(o["total"], n_entries);
    // Alpha, Bravo, Clip, Delta, Foxtrot, Golf.
    assert_eq!(o["added"], 6, "{o}");
    assert_eq!(o["bookmarks"], 1);
    assert_eq!(o["merged"], 1, "Kilo into Alpha");
    assert_eq!(o["skipped_deleted"], 1);
    assert_eq!(o["skipped_protected"], 0);
    assert_eq!(o["failed"], 4 + linked as u64, "{o}");
    let fails: BTreeMap<String, String> = o["failures"].as_array().unwrap().iter().map(|x| (x["id"].as_str().unwrap().to_string(), x["why"].as_str().unwrap().to_string())).collect();
    assert_eq!(fails["HHHHHHHHHHHH8"], "metadata");
    assert_eq!(fails["IIIIIIIIIIII9"], "original");
    assert_eq!(fails["JJJJJJJJJJJJ0"], "original");
    assert_eq!(fails["JJJJJJJJJJJJ1"], "original");
    if linked {
        assert_eq!(fails["LLLLLLLLLLLL1"], "entry");
    }
    assert_eq!(o["folders_created"], 6);
    assert_eq!(o["protected"].as_array().unwrap().len(), 1);
    assert_eq!(o["protected"][0]["name"], "Secret");
    assert_eq!(o["not_imported"], p["not_imported"], "the result says what the summary said");
    assert_eq!((p["not_imported"]["palettes"].as_u64(), p["not_imported"]["thumbnails"].as_u64()), (Some(8), Some(8)));
    assert!(!o["cancelled"].as_bool().unwrap() && o["stopped"] == "");

    // The tree.
    let (travel, mount, sea, secret, inner) = (folder_id(&c, "Travel"), folder_id(&c, "Mountains"), folder_id(&c, "Sea"), folder_id(&c, "Secret"), folder_id(&c, "Inner"));
    let fs = ok(&c, json!({"cmd": "folders"}));
    let parent = |id: &str| fs.as_array().unwrap().iter().find(|x| x["id"] == id).unwrap()["parent"].clone();
    assert_eq!(parent(&mount), json!(travel));
    assert_eq!(parent(&sea), json!(travel));
    assert_eq!(parent(&inner), json!(secret));
    assert_eq!(parent(&travel), Value::Null);
    assert!(fs.as_array().unwrap().iter().all(|x| x["locked"] == false), "Eagle's password is not a Gleanash lock");
    assert_eq!(o["protected"][0]["id"], json!(secret));

    // Every field.
    let all = items(&c, "all");
    assert_eq!(all.len(), 6, "{all:?}");
    let a = by_name(&all, "Alpha");
    assert_eq!(strs(&a["tags"]), ["blue", "dup", "sky"]);
    assert_eq!(a["star"], 4, "Kilo's rating does not replace Alpha's");
    assert_eq!(a["annotation"], "note for alpha");
    assert_eq!(a["url"], "https://example.com/alpha");
    assert_eq!(strs(&a["folders"]), { let mut v = vec![mount.clone(), sea.clone()]; v.sort(); v });
    assert_eq!(a["added"], T0 as i64, "Eagle's added time");
    assert_eq!((a["width"].as_u64(), a["height"].as_u64(), a["ext"].as_str()), (Some(64), Some(48), Some("png")), "Gleanash's own probing");
    assert!(a["has_thumb"].as_bool().unwrap());
    let b = by_name(&all, "Bravo");
    assert_eq!(strs(&b["folders"]), { let mut v = vec![mount.clone(), sea.clone()]; v.sort(); v }, "an item in two folders is in both");
    assert_eq!((b["width"].as_u64(), b["ext"].as_str()), (Some(50), Some("jpg")));
    let clip = by_name(&all, "Clip");
    assert_eq!((clip["ext"].as_str(), clip["mime"].as_str()), (Some("mp4"), Some("video/mp4")));
    let d = by_name(&all, "Delta page");
    assert_eq!((d["ext"].as_str(), d["url"].as_str(), d["has_thumb"].as_bool()), (Some("url"), Some("https://example.org/delta"), Some(true)), "{d}");
    assert_eq!(strs(&d["tags"]), ["web"]);
    assert_eq!((d["width"].as_u64(), d["height"].as_u64()), (Some(120), Some(60)), "the bookmark's picture as its preview");
    let links = ok(&c, json!({"cmd": "list", "query": {"filters": {"kind": "link"}}, "limit": 100}));
    assert_eq!(links["total"], 1);
    assert_eq!(strs(&by_name(&all, "Golf inner")["folders"]), [inner.clone()]);
    assert!(items(&c, "trash").is_empty(), "deleted items skipped by default");

    // The local map holds ids only; nothing anywhere holds the password.
    let app = t.0.join("app");
    let mut found = vec![];
    fn grep(d: &Path, needle: &[&str], found: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                grep(&e.path(), needle, found);
            } else if let Ok(b) = std::fs::read(e.path()) {
                let s = String::from_utf8_lossy(&b);
                if needle.iter().any(|n| s.contains(n)) {
                    found.push(e.path());
                }
            }
        }
    }
    grep(&app, &[SECRET_PW, SECRET_TIP], &mut found);
    grep(&t.0.join("lib"), &[SECRET_PW, SECRET_TIP], &mut found);
    assert!(found.is_empty(), "{found:?}");

    // Again: nothing new, not even a commit.
    let v0 = ok(&c, json!({"cmd": "state"}))["v"].clone();
    let o2 = ok(&c, json!({"cmd": "eagle_import", "path": f.root}));
    assert_eq!((o2["added"].as_u64(), o2["merged"].as_u64(), o2["folders_created"].as_u64()), (Some(0), Some(0), Some(0)), "{o2}");
    assert_eq!(o2["unchanged"], 7, "{o2}");
    assert_eq!(ok(&c, json!({"cmd": "state"}))["v"], v0, "a second import commits nothing");
    assert_eq!(items(&c, "all").len(), 6);
    assert_eq!(ok(&c, json!({"cmd": "eagle_probe", "path": f.root}))["already"], 7);

    // "휴지통 항목도 가져오기": the deleted one goes to the trash, nothing else changes.
    let o3 = ok(&c, json!({"cmd": "eagle_import", "path": f.root, "include_deleted": true}));
    assert_eq!((o3["added"].as_u64(), o3["trashed"].as_u64()), (Some(1), Some(1)), "{o3}");
    let tr = items(&c, "trash");
    assert_eq!(tr.len(), 1);
    assert_eq!((tr[0]["name"].as_str(), tr[0]["deleted"].as_bool()), (Some("Echo deleted"), Some(true)));
    assert_eq!(strs(&tr[0]["tags"]), ["gone"]);
    assert_eq!(items(&c, "all").len(), 6);

    // The Eagle folder was only read.
    assert_eq!(f.listing(), before, "the Eagle library changed");
    if linked {
        let _ = std::fs::remove_dir(f.root.join("images/LLLLLLLLLLLL1.info"));
    }
}

#[test]
fn protected_folders_left_out_on_request() {
    let t = Tmp::new("prot");
    let f = standard(&t.0);
    let c = ctl(&t);
    let o = ok(&c, json!({"cmd": "eagle_import", "path": f.root, "skip_protected": true}));
    assert_eq!(o["skipped_protected"], 2, "Foxtrot (in Secret) and Golf (in Inner, below it): {o}");
    assert_eq!(o["protected_skipped"], 1);
    assert_eq!(o["protected"], json!([]));
    assert_eq!(o["folders_created"], 4);
    let names: Vec<String> = ok(&c, json!({"cmd": "folders"})).as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect();
    assert!(!names.iter().any(|n| n == "Secret" || n == "Inner"), "{names:?}");
    let all = items(&c, "all");
    assert!(all.iter().all(|i| i["name"] != "Foxtrot secret" && i["name"] != "Golf inner"));
    // Asked for later without the option: they come then, into new folders.
    let o = ok(&c, json!({"cmd": "eagle_import", "path": f.root}));
    assert_eq!((o["added"].as_u64(), o["folders_created"].as_u64()), (Some(2), Some(2)), "{o}");
}

#[test]
fn resume_after_cancel_and_folders_by_name() {
    let t = Tmp::new("resume");
    let f = standard(&t.0);
    let c = ctl(&t);
    let s = c.session().unwrap();
    // A folder of the same name that existed before: used, not doubled.
    ok(&c, json!({"cmd": "folder", "name": "Travel"}));
    let pre = folder_id(&c, "Travel");
    let cancel = AtomicBool::new(false);
    let o = import(&s, &f.root, &Options::default(), &cancel, &|p| {
        if p.phase == "items" && p.done >= 3 {
            cancel.store(true, Ordering::Relaxed);
        }
    })
    .unwrap();
    assert!(o.cancelled);
    assert_eq!(o.added + o.merged + o.unchanged + o.failed + o.skipped_deleted, 4, "entries 0 to 3: {o:?}");
    assert_eq!(o.folders_reused, 1);
    assert_eq!(folder_id(&c, "Travel"), pre);
    let first = items(&c, "all").len();
    assert_eq!(first, o.added, "what was sealed before the cancel is committed");
    // Again, to the end: the rest, nothing twice.
    let o2 = import(&s, &f.root, &Options::default(), &AtomicBool::new(false), &|_| {}).unwrap();
    assert!(!o2.cancelled);
    assert_eq!(o2.unchanged, o.added + o.merged);
    assert_eq!(items(&c, "all").len(), 6);
    let travel: Vec<String> = ok(&c, json!({"cmd": "folders"})).as_array().unwrap().iter().filter(|f| f["name"] == "Travel").map(|f| f["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(travel, [pre]);
    // The map lost (another computer, a new profile): matched by content and by folder names.
    std::fs::remove_dir_all(t.0.join("app").join("eagle-import")).unwrap();
    let v0 = ok(&c, json!({"cmd": "state"}))["v"].clone();
    let o3 = import(&s, &f.root, &Options::default(), &AtomicBool::new(false), &|_| {}).unwrap();
    assert_eq!((o3.added, o3.merged, o3.folders_created), (0, 0, 0), "{o3:?}");
    assert_eq!(o3.unchanged, 7);
    assert_eq!(ok(&c, json!({"cmd": "state"}))["v"], v0);
}

#[test]
fn cancel_command_and_progress_events() {
    let t = Tmp::new("cancel");
    let f = standard(&t.0);
    let c = ctl(&t);
    let ev = c.subscribe();
    assert_eq!(ok(&c, json!({"cmd": "eagle_cancel"})), json!(false), "nothing running");
    let o = ok(&c, json!({"cmd": "eagle_import", "path": f.root}));
    let mut phases = vec![];
    while let Ok(e) = ev.try_recv() {
        if let crate::control::Event::Import { phase, done, total, .. } = e {
            assert!(done <= total || phase == "folders");
            phases.push(phase);
        }
    }
    assert_eq!(phases.first().map(String::as_str), Some("folders"));
    assert_eq!(phases.last().map(String::as_str), Some("done"));
    assert!(phases.iter().any(|p| p == "items"));
    assert_eq!(o["added"], 6);
    // Not an Eagle library; no library open.
    assert_eq!(c.handle_value(json!({"cmd": "eagle_probe", "path": t.0.join("lib")})).unwrap_err().code, "bad_request");
    assert_eq!(c.handle_value(json!({"cmd": "eagle_import", "path": t.0.join("nowhere")})).unwrap_err().code, "bad_request");
    ok(&c, json!({"cmd": "close"}));
    assert_eq!(c.handle_value(json!({"cmd": "eagle_probe", "path": f.root})).unwrap_err().code, "no_library");
}

#[test]
fn picking_files_from_the_listing_only() {
    let t = Tmp::new("pick");
    let d = t.0.join("X.info");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(t.0.join("evil.png"), b"outside").unwrap();
    let it = |name: &str, ext: &str| RawItem { name: name.into(), ext: ext.into(), ..Default::default() };
    assert!(pick_files(&d, &it("../evil", "png")).original.is_none());
    assert!(pick_files(&d, &it("..\\evil", "png")).original.is_none());
    assert!(pick_files(&d, &it("C:\\Windows\\win", "ini")).original.is_none());
    // A png original next to its thumbnail; an original named like a thumbnail.
    std::fs::write(d.join("pic.png"), b"orig").unwrap();
    std::fs::write(d.join("pic_thumbnail.png"), b"thumb").unwrap();
    std::fs::write(d.join("metadata.json"), b"{}").unwrap();
    let p = pick_files(&d, &it("pic", "png"));
    assert_eq!(p.original.unwrap().file_name().unwrap(), "pic.png");
    assert_eq!(p.thumb.unwrap().file_name().unwrap(), "pic_thumbnail.png");
    // Renamed on disk (case, or a different stem): the one file of that type.
    let p = pick_files(&d, &it("PIC", "PNG"));
    assert_eq!(p.original.unwrap().file_name().unwrap(), "pic.png");
    let p = pick_files(&d, &it("other", "png"));
    assert_eq!(p.original.unwrap().file_name().unwrap(), "pic.png");
    std::fs::write(d.join("second.png"), b"2").unwrap();
    assert!(pick_files(&d, &it("other", "png")).original.is_none(), "two candidates: none is guessed");
    let d2 = t.0.join("Y.info");
    std::fs::create_dir_all(&d2).unwrap();
    std::fs::write(d2.join("shot_thumbnail.png"), b"orig named like a thumbnail").unwrap();
    std::fs::write(d2.join("shot_thumbnail_thumbnail.png"), b"thumb").unwrap();
    let p = pick_files(&d2, &it("shot_thumbnail", "png"));
    assert_eq!(p.original.unwrap().file_name().unwrap(), "shot_thumbnail.png");
    // A junction inside an item folder is never followed.
    let d3 = t.0.join("Z.info");
    std::fs::create_dir_all(&d3).unwrap();
    if junction(&d3.join("j.png"), &t.0) {
        assert!(pick_files(&d3, &it("j", "png")).original.is_none());
    }
    // Item ids from folder names only.
    assert_eq!(item_id("ABC123.info").as_deref(), Some("ABC123"));
    assert_eq!(item_id("..info"), None);
    assert_eq!(item_id("a b.info"), None);
    assert_eq!(item_id("x.png"), None);
}

#[test]
fn damaged_library_metadata_and_odd_shapes() {
    let t = Tmp::new("odd");
    let root = t.0.join("Odd.library");
    std::fs::create_dir_all(root.join("images")).unwrap();
    assert!(Library::open(&root).is_err(), "no metadata.json");
    std::fs::write(root.join("metadata.json"), b"[1,2").unwrap();
    assert!(Library::open(&root).is_err());
    // Odd but readable: folders not a list, numbers as strings, nulls, the same id twice.
    std::fs::write(root.join("metadata.json"), br#"{"folders": [{"id": "A", "name": null, "children": "x", "password": 5}, {"id": "A", "name": "again"}, 7, {"name": "no id"}], "smartFolders": {"a": 1}, "tagsGroups": null}"#).unwrap();
    let l = Library::open(&root).unwrap();
    assert_eq!(l.folders.len(), 1);
    assert_eq!(l.folders[0].name, "A", "a folder without a name is shown by its id");
    assert!(l.folders[0].protected);
    assert_eq!(l.not_imported.smart_folders, 1);
    let it: RawItem = serde_json::from_slice(br#"{"name": 12, "ext": "png", "star": "3", "tags": ["a", 1, null], "folders": null, "isDeleted": 1, "btime": "x"}"#).unwrap();
    assert_eq!((it.name.as_str(), it.star, it.tags.len(), it.folders.len(), it.deleted(), it.btime), ("12", 3.0, 1, 0, true, 0.0));
    assert_eq!(time_ms(0.0), None);
    assert_eq!(time_ms(1e20), None);
    assert_eq!(time_ms(T0), Some(T0 as i64));
}
