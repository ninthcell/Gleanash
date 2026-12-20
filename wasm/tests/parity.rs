//! Cross-implementation parity: what the desktop's own crypto code
//! (src/crypto.rs, compiled in here unchanged) writes opens in the web code,
//! and what the web code writes opens here. Driven by web/tests/parity.mjs:
//!
//! 1. `desktop_writes` makes a library the way src/session.rs does (key
//!    bundle, library and device records, a folder with a password = vault
//!    record + lock check, an item sealed with the folder key, an item with a
//!    sealed preview and original, an address-only item) and fixed-nonce
//!    vectors, into `$PARITY_DIR/desktop.json`.
//! 2. The Node side opens all of it with web/js (Web Crypto + core.wasm) and
//!    writes its own library to `$PARITY_DIR/web.json` (and the browser flow
//!    test writes `browser.json` from the real app's IndexedDB).
//! 3. `web_reads` opens those files here with the desktop's code.
//!
//! Without `PARITY_DIR` the tests use a temporary directory and only check
//! that this side is self-consistent.

#[allow(dead_code)]
#[path = "../../src/crypto.rs"]
mod crypto;

use crypto::{Key, Keys};
use gleanash_core::board;
use gleanash_core::merge::{self, kind, DeviceDoc, FileInfo, FolderDoc, ItemDoc, MetaDoc, Merger, Tree, VaultDoc, LIBRARY};
use gleanash_core::wire::Role;
use gleanash_core::{Clock, Op, Replica, Snapshot};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn dir() -> PathBuf {
    let d = std::env::var("PARITY_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("gleanash-parity"));
    std::fs::create_dir_all(&d).unwrap();
    d
}

const LIB_PW: &str = "desktop library password";
const FOLDER_PW: &str = "desktop folder pw";

fn put(keys: &Keys, kid: Option<&str>, knd: &str, id: &str, doc: &impl serde::Serialize) -> Op {
    let key = keys.get(kid).expect("key open");
    Op::Put { id: id.into(), kind: knd.into(), v: crypto::seal_record(key, knd, id, &serde_json::to_vec(doc).unwrap()), k: kid.map(Into::into) }
}

#[test]
fn desktop_writes() {
    let dk: Key = crypto::random();
    // The password bundle carries the backup key: the web opens both.
    let bk: Key = crypto::random();
    let bundle = crypto::bundle_with_bk(crypto::new_bundle(LIB_PW, &dk), LIB_PW, &dk, &bk);
    let mut keys = Keys { dk, ..Default::default() };
    let dev = gleanash_store::new_id();
    // A library id of the current format (the apps open no other): bound to a fresh root key.
    let lib_id = gleanash_core::member::bound_lib_id(&gleanash_ident::Identity::generate().sign_public()).unwrap();
    let mut rep = Replica::new(lib_id, dev.clone());
    let mut c = Clock::new(dev.clone());
    let now = 1_764_400_000_000u64;

    // library record (name + bundle) and this device, as Session::create / ensure_device
    let mut lib = MetaDoc::default();
    lib.set("name", json!("데스크톱 라이브러리"), &mut c, now);
    lib.set("keys", serde_json::to_value(&bundle).unwrap(), &mut c, now);
    // The relay fields, written the way the desktop writes them (src/session_relay.rs):
    // the record's `relay` and `relay_old` with one stamp, and the device record's own `relay`.
    lib.set("relay", json!("wss://relay.example.com"), &mut c, now);
    let relay_stamp = lib.h.get("relay").cloned().unwrap();
    lib.fields.insert("relay_old".into(), json!([{ "url": "wss://old.example.com", "until": now + 90 * 24 * 3600 * 1000 }]));
    lib.h.insert("relay_old".into(), relay_stamp);
    let mut d = DeviceDoc { name: "PC".into(), kind: "desktop".into(), role: Role::Archive, created: now as i64, temp: 0 }.to_meta(&MetaDoc::default(), &mut c, now);
    d.set("relay", json!("wss://relay.example.com"), &mut c, now);
    // A temporary device: `temp`, when it connected.
    let pc = DeviceDoc { name: "Chrome · Windows".into(), kind: "web".into(), role: Role::Cache, created: now as i64, temp: now as i64 + 1 }.to_meta(&MetaDoc::default(), &mut c, now);
    rep.commit(&[put(&keys, None, kind::META, LIBRARY, &lib), put(&keys, None, kind::DEVICE, &dev, &d), put(&keys, None, kind::DEVICE, "pubpc", &pc)]).unwrap();

    // a folder with a password (Session::lock_folder): vault record + folder + items
    let kid = gleanash_store::new_id();
    let (lock, fkey) = crypto::new_lock(&kid, FOLDER_PW);
    keys.vaults.insert(kid.clone(), fkey);
    let vault = VaultDoc { folder: "folderF".into(), lock, created: now as i64 };
    let mut folder = FolderDoc::new("잠긴 폴더", None, &mut c, now);
    folder.set_lock(Some(&kid), &mut c, now);
    let open_folder = FolderDoc::new("Open", None, &mut c, now);
    // item x in the locked folder
    let mut x = ItemDoc::new("secret", FileInfo { ext: "jpg".into(), size: 3, added: now as i64, ..Default::default() }, &mut c, now);
    x.add_folder("folderF", &mut c, now);
    x.add_tag("숨김", &mut c, now);
    // item y with a sealed preview and original
    let fk: Key = crypto::random();
    let original = b"original bytes \x00\x01\x02 of y".to_vec();
    let thumb = b"preview of y".to_vec();
    let mut y = ItemDoc::new("visible", FileInfo { ext: "png".into(), mime: "image/png".into(), size: original.len() as u64, width: 4, height: 3, palette: vec![[200, 10, 10], [10, 10, 200]], palette_w: vec![70, 30], added: now as i64, fk: crypto::b64e(&fk), has_thumb: true, ..Default::default() }, &mut c, now);
    y.add_folder("folderO", &mut c, now);
    y.set_star(4, &mut c, now);
    y.add_tag("노을", &mut c, now);
    // address-only item (§7)
    let mut z = ItemDoc::new("link", FileInfo { added: now as i64, ..Default::default() }, &mut c, now);
    z.set_url("https://example.com/a.jpg", &mut c, now);
    // two records with equal content: the hash the
    // desktop computes (src/crypto.rs, sha2) on both, different tags
    let ch = crypto::content_hash(DUP);
    assert_eq!(ch, gleanash_core::dedupe::content_hash(DUP), "sha2 = the core's reference SHA-256");
    let mut d1 = ItemDoc::new("dup one", FileInfo { ext: "jpg".into(), size: DUP.len() as u64, added: now as i64, fk: crypto::b64e(&crypto::random::<32>()), ch: ch.clone(), ..Default::default() }, &mut c, now);
    d1.add_tag("from-one", &mut c, now);
    let mut d2 = ItemDoc::new("dup two", FileInfo { ext: "jpg".into(), size: DUP.len() as u64, added: now as i64, fk: crypto::b64e(&crypto::random::<32>()), ch: ch.clone(), ..Default::default() }, &mut c, now + 5);
    d2.add_tag("from-two", &mut c, now + 5);
    // a video and a clip of it, the clip as `Session::add_clip` writes it: a key for its own
    // preview only, `size` 0, its `ch` from the original's hash and the span, tags and folders copied once
    let vch = crypto::content_hash(b"a video, as bytes");
    let vid = ItemDoc::new("dance_ref", FileInfo { ext: "mp4".into(), mime: "video/mp4".into(), size: 17, width: 1920, height: 1080, added: now as i64, fk: crypto::b64e(&crypto::random::<32>()), has_thumb: true, ch: vch.clone(), ..Default::default() }, &mut c, now);
    let clip_key: Key = crypto::random();
    let mut clp = ItemDoc::new("dance_ref 0:12–0:18", FileInfo { ext: "mp4".into(), mime: "video/mp4".into(), width: 1920, height: 1080, added: now as i64, fk: crypto::b64e(&clip_key), has_thumb: true, ch: gleanash_core::clip::clip_hash(&vch, 12_000, 18_400), clip: Some(gleanash_core::clip::ClipRef { src: "vid".into(), sch: vch.clone(), a: 12_000, b: 18_400 }), ..Default::default() }, &mut c, now + 1);
    clp.add_tag("pose", &mut c, now + 1);
    clp.add_folder("folderO", &mut c, now + 1);
    // an audio file and a clip of it: no picture size, and the clip has no preview at all
    let ach = crypto::content_hash(b"an audio file, as bytes");
    let aud = ItemDoc::new("theme", FileInfo { ext: "mp3".into(), mime: "audio/mpeg".into(), size: 23, added: now as i64, fk: crypto::b64e(&crypto::random::<32>()), ch: ach.clone(), ..Default::default() }, &mut c, now);
    let aclp = ItemDoc::new("theme 0:05–0:09", FileInfo { ext: "mp3".into(), mime: "audio/mpeg".into(), added: now as i64, fk: crypto::b64e(&crypto::random::<32>()), ch: gleanash_core::clip::clip_hash(&ach, 5_000, 9_300), clip: Some(gleanash_core::clip::ClipRef { src: "aud".into(), sch: ach.clone(), a: 5_000, b: 9_300 }), ..Default::default() }, &mut c, now + 1);
    // a mood board of y, made and edited as `Session::board_new` / `board_edit` do
    let (pre, board_now) = (Merger::new_over(&rep, &keys, &[("y", &y)]), now + 2);
    let items = ["y".to_string()];
    let mut brd = board::new_board(pre.view(), &board::NewBoard { name: "포즈 보드", folder: None, items: &items, fk: &crypto::b64e(&crypto::random::<32>()), now: board_now }, &mut c).unwrap();
    let text = board::Element { t: "txt".into(), text: "손 모양".into(), x: -1200, y: 340, w: 3000, size: 320, color: 2, bg: true, z: "a5".into(), ..Default::default() };
    assert!(board::edit(pre.view(), &mut brd, &board::Edit { put: [("txt1".to_string(), text)].into(), del: vec![] }, &mut c, board_now).unwrap());
    // A cropped picture: the web reads the same `crop`, and writes one the desktop reads.
    let (pic_id, mut pic) = brd.elements.iter().find(|(_, e)| e.t == "img").map(|(i, e)| (i.clone(), e.clone())).unwrap();
    pic.crop = Some([2500, 1000, 5000, 6667]);
    assert!(board::edit(pre.view(), &mut brd, &board::Edit { put: [(pic_id, pic)].into(), del: vec![] }, &mut c, board_now).unwrap());
    // A field a newer app added to the text, which this version does not know: kept (`Element::rest`).
    brd.elements.get_mut("txt1").unwrap().rest.insert("future".into(), json!({ "b": [1, "둘"], "a": -0.5 }));
    let board_got = board::content(pre.view(), "brd", &brd).unwrap();
    // a link item, written as `Session::set_link` writes it: a key for the page's preview only
    // paper metadata: an item field with its own stamp; author literal, blank
    // fields and an abstract over the 3,000-character limit
    let mut ct = ItemDoc::new("paper title", FileInfo { added: now as i64, ..Default::default() }, &mut c, now);
    ct.set_cite(
        Some(gleanash_core::cite::Cite {
            r#type: "article-journal".into(),
            title: "Attention Is All You Need".into(),
            author: vec![
                gleanash_core::cite::Name { family: "Vaswani".into(), given: "Ashish".into(), literal: String::new() },
                gleanash_core::cite::Name { literal: "OpenAI".into(), ..Default::default() },
            ],
            more: 3,
            issued: "2017-06-12".into(),
            container: "Advances in Neural Information Processing Systems".into(),
            issue: String::new(),
            volume: String::new(),
            doi: "10.5555/3295222.3295349".into(),
            arxiv: "1706.03762v7".into(),
            pmcid: String::new(),
            r#abstract: "abstract text ".repeat(300),
            pdf: "https://arxiv.org/pdf/1706.03762v7".into(),
            src: "doi".into(),
            ..Default::default()
        }),
        &mut c,
        now,
    );
    let link_key: Key = crypto::random();
    let link_fk = crypto::b64e(&link_key);
    let page = gleanash_core::link::NewLink { url: "https://youtu.be/dQw4w9WgXcQ", name: "", title: "a video page", fk: &link_fk, preview: Some(gleanash_core::clip::Preview { width: 1280, height: 720, palette: vec![[4, 5, 6]], palette_w: vec![100] }), now };
    let lnk = gleanash_core::link::write(None, &page, &mut c).unwrap();
    rep.commit(&[
        put(&keys, None, kind::ITEM, "brd", &brd),
        put(&keys, None, kind::ITEM, "lnk", &lnk),
        put(&keys, None, kind::ITEM, "aud", &aud),
        put(&keys, None, kind::ITEM, "aclp", &aclp),
        put(&keys, None, kind::ITEM, "vid", &vid),
        put(&keys, None, kind::ITEM, "clp", &clp),
        put(&keys, None, kind::VAULT, &kid, &vault),
        put(&keys, None, kind::FOLDER, "folderF", &folder),
        put(&keys, None, kind::FOLDER, "folderO", &open_folder),
        put(&keys, Some(&kid), kind::ITEM, "x", &x),
        put(&keys, None, kind::ITEM, "y", &y),
        put(&keys, None, kind::ITEM, "z", &z),
        put(&keys, None, kind::ITEM, "ct", &ct),
        put(&keys, None, kind::ITEM, "d1", &d1),
        put(&keys, None, kind::ITEM, "d2", &d2),
    ])
    .unwrap();

    // fixed vectors: same inputs must give the same bytes in Web Crypto
    let vk: Key = std::array::from_fn(|i| i as u8);
    let nonce = *b"nonce-12byte";
    let vec_record = crypto::b64e(&crypto::seal_with(&vk, "gleanash:item:abcd", "{\"name\":\"한글\"}".as_bytes(), nonce));
    let vec_folder = crypto::b64e(&crypto::seal_with(&vk, "gleanash:folder:f1", b"{}", nonce));
    let vec_vault = crypto::b64e(&crypto::seal_with(&vk, "gleanash:vault:k1", b"{}", nonce));
    let vec_meta = crypto::b64e(&crypto::seal_with(&vk, "gleanash:meta:library", b"{}", nonce));
    let vec_device = crypto::b64e(&crypto::seal_with(&vk, "gleanash:device:d1", b"{}", nonce));
    let vec_lock = crypto::b64e(&crypto::seal_with(&vk, "gleanash:lock:k1", b"ok", nonce));
    let vec_thumb = crypto::b64e(&crypto::seal_with(&vk, "gleanash:thumb:i1", b"\x89PNG", nonce));
    let vec_original = crypto::b64e(&crypto::seal_with(&vk, "gleanash:original:i1", b"\xff\xd8\xff", nonce));
    let vec_kek = crypto::b64e(&crypto::kek("비밀번호 pass", &crypto::b64e(b"0123456789abcdef"), 1000).unwrap());
    let vec_lockkey = crypto::b64e(&crypto::pbkdf2("folder", b"0123456789abcdef", 1000));

    // §13.4: what the desktop writes to frozen/<epoch>.json, from this library
    // moved into a key epoch.
    let mut left = Replica::restore(&rep.snapshot(), gleanash_core::DEFAULT_TOMB_CAP).unwrap();
    let fps: std::collections::BTreeMap<u32, String> = [(1, "abcdefgh".to_string())].into();
    let cuts: std::collections::BTreeMap<u32, gleanash_core::VClock> = [(0, left.vector().clone())].into();
    left.set_epoch(1, fps.clone(), cuts.clone());
    left.rotate(gleanash_core::epoch_device_id("frozendev", 1, "abcdefgh")).unwrap();

    // The date taken from the shared fixture by the desktop's explorer, for the web's
    // `taken.probe` (and its addFile path) to match (invariant 8: same value both sides).
    let taken_fx: Value = serde_json::from_str(include_str!("../../core/tests/fixtures/taken_vectors.json")).unwrap();
    let tv = taken_fx["vectors"].as_array().unwrap().iter().find(|v| v["name"] == "jpeg-exif-original-offset-subsec").unwrap();
    let tdata = crypto::b64d(tv["b64"].as_str().unwrap()).unwrap();
    let tnow = taken_fx["now_ms"].as_i64().unwrap();
    let mut ex = gleanash_core::taken::Explorer::new(&tdata[..tdata.len().min(64 << 10)], tdata.len() as u64, tnow);
    let desktop_taken = loop {
        match ex.step() {
            gleanash_core::taken::Step::Need { offset, len } => ex.feed(&tdata[offset as usize..(offset + len as u64) as usize]),
            gleanash_core::taken::Step::NeedOffset { utc_ms } => {
                let _ = utc_ms;
                ex.feed_offset(tv["offset_min"].as_i64().unwrap_or(0) as i16);
            }
            gleanash_core::taken::Step::Done(t) => break t.unwrap(),
        }
    };

    let fixture = json!({
        "frozen": left.freeze().unwrap(), "frozen_from": { "snapshot": left.snapshot(), "cuts": cuts, "fps": fps },
        "password": LIB_PW, "folder_password": FOLDER_PW, "kid": kid, "device": dev,
        "bundle": bundle, "bk": crypto::b64e(&bk), "snapshot": rep.snapshot(),
        "blobs": {
            "y/thumb": crypto::b64e(&crypto::seal_file(&fk, "y", "thumb", &thumb)),
            "y/original": crypto::b64e(&crypto::seal_file(&fk, "y", "original", &original)),
            "lnk/thumb": crypto::b64e(&crypto::seal_file(&link_key, "lnk", "thumb", b"thumbnail of a page")),
        },
        "expect": { "y_plain": serde_json::to_string(&y).unwrap(), "pc_plain": serde_json::to_string(&pc).unwrap(), "pc_temp": now + 1, "relay": "wss://relay.example.com", "relay_old": [{ "url": "wss://old.example.com", "until": now + 90 * 24 * 3600 * 1000 }], "y_original": crypto::b64e(&original), "y_thumb": crypto::b64e(&thumb), "dup_bytes": crypto::b64e(DUP), "dup_hash": ch, "dup_name": "dup two", "dup_tags": ["from-one", "from-two"], "vid_ch": vch, "clip_ch": gleanash_core::clip::clip_hash(&vch, 12_000, 18_400), "aud_ch": ach, "aclip_ch": gleanash_core::clip::clip_hash(&ach, 5_000, 9_300), "board": board_got, "ct_cite": serde_json::to_value(ct.cite.as_ref().unwrap()).unwrap(),
            "taken": { "name": tv["name"], "b64": tv["b64"], "now": tnow, "offset_min": tv["offset_min"].as_i64().unwrap_or(0), "taken": desktop_taken.taken, "taken_off": desktop_taken.taken_off } },
        "vectors": {
            "key": crypto::b64e(&vk), "nonce": "nonce-12byte",
            "record": vec_record, "folder": vec_folder, "vault": vec_vault, "meta": vec_meta, "device": vec_device,
            "lock": vec_lock, "thumb": vec_thumb, "original": vec_original, "kek": vec_kek, "lock_key": vec_lockkey,
        },
    });
    std::fs::write(dir().join("desktop.json"), serde_json::to_string_pretty(&fixture).unwrap()).unwrap();

    // and this side reads it back with the merge rules (sanity)
    let v = read_library(&rep.snapshot(), &bundle_of(&fixture), LIB_PW, &[(kid.as_str(), FOLDER_PW)]);
    assert_eq!(v.items.len(), 12);
    assert_eq!(v.entries().count(), 11, "d1 and d2 shown as one entry");
    assert_eq!(v.entry("ct").and_then(|e| e.cite.as_ref()).map(|c| (c.title.as_str(), c.author.len(), c.more, c.r#abstract.chars().count())), Some(("Attention Is All You Need", 2, 3, 3_000)));
    assert!(v.entry("brd").is_some_and(|e| e.board.as_ref().is_some_and(|b| b.n == 2) && !e.file.has_original() && !e.file.has_preview()));
    assert!(v.entry("lnk").is_some_and(|e| e.file.link && !e.file.has_original() && e.file.has_preview() && e.file.ext == "url"));
    assert!(v.entry("clp").is_some_and(|e| e.file.clip.is_some() && !e.file.has_original() && e.file.has_preview()));
    assert!(v.entry("aclp").is_some_and(|e| e.file.clip.is_some() && !e.file.has_original() && !e.file.has_preview()), "an audio clip has no preview");
    assert_eq!(v.entry("d1").unwrap().tags, ["from-one", "from-two"]);
}

/// A view of what is committed plus `more` items, for the board planner.
trait NewOver {
    fn new_over(rep: &Replica, keys: &Keys, more: &[(&str, &ItemDoc)]) -> Merger;
}
impl NewOver for Merger {
    fn new_over(rep: &Replica, keys: &Keys, more: &[(&str, &ItemDoc)]) -> Merger {
        let mut r = Replica::restore(&rep.snapshot(), gleanash_core::DEFAULT_TOMB_CAP).unwrap();
        r.commit(&more.iter().map(|(id, d)| put(keys, None, kind::ITEM, id, d)).collect::<Vec<_>>()).unwrap();
        let mut m = Merger::new();
        m.update(&r, None, &BTreeSet::new(), |r, x| keys.get(x.k.as_deref()).and_then(|k| crypto::open_record(k, &r.kind, &r.id, &x.v)));
        m
    }
}

/// The original of two records with equal content.
const DUP: &[u8] = b"the same picture, added twice \x00\xff";

fn bundle_of(f: &Value) -> crypto::KeyBundle {
    serde_json::from_value(f["bundle"].clone()).unwrap()
}

/// Open a library the desktop way: password → DK, folder passwords → keys,
/// every version with `open_record`, merged by the core.
fn read_library(snap: &Snapshot, bundle: &crypto::KeyBundle, pw: &str, folder_pws: &[(&str, &str)]) -> merge::View {
    let dk = crypto::open_bundle(pw, bundle).expect("library password opens the bundle");
    let rep = Replica::restore(snap, gleanash_core::DEFAULT_TOMB_CAP).expect("snapshot restores");
    let mut keys = Keys { dk, ..Default::default() };
    // vault records (sealed with DK) give the lock parameters
    let first = merge::view(&rep, &BTreeSet::new(), |r, x| keys.get(x.k.as_deref()).and_then(|k| crypto::open_record(k, &r.kind, &r.id, &x.v)));
    for (kid, fpw) in folder_pws {
        let vault = first.vaults.get(*kid).unwrap_or_else(|| panic!("vault record {kid}"));
        let k = crypto::open_lock(kid, &vault.lock, fpw).expect("folder password opens the lock check");
        keys.vaults.insert(kid.to_string(), k);
    }
    let open: BTreeSet<String> = keys.vaults.keys().cloned().collect();
    let v = merge::view(&rep, &open, |r, x| keys.get(x.k.as_deref()).and_then(|k| crypto::open_record(k, &r.kind, &r.id, &x.v)));
    assert!(v.broken.is_empty(), "records that do not open: {:?}", v.broken);
    v
}

/// Check a library the web code wrote (`web.json`, `browser.json`).
fn check_web_file(name: &str) {
    let path = dir().join(name);
    let Ok(text) = std::fs::read_to_string(&path) else {
        assert!(std::env::var("PARITY_REQUIRE").map_or(true, |r| !r.split(',').any(|x| x == name)), "{} missing", path.display());
        eprintln!("{} not there, skipped", path.display());
        return;
    };
    let f: Value = serde_json::from_str(&text).unwrap();
    let snap: Snapshot = serde_json::from_value(f["snapshot"].clone()).unwrap();
    let bundle = bundle_of(&f);
    let folder_pws: Vec<(String, String)> = f["folder_passwords"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect()).unwrap_or_default();
    let fp: Vec<(&str, &str)> = folder_pws.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let v = read_library(&snap, &bundle, f["password"].as_str().unwrap(), &fp);
    let exp = &f["expect"];
    // library name and devices
    assert_eq!(v.meta[LIBRARY].get("name"), Some(&exp["name"]), "{name}: library name");
    // The device record's `relay` a web device writes: the same key and value shape.
    if let Some(r) = exp.get("device_relay") {
        assert_eq!(v.meta[exp["device"].as_str().unwrap()].get("relay"), Some(r), "{name}: the device record's relay");
    }
    let synced: crypto::KeyBundle = serde_json::from_value(v.meta[LIBRARY].get("keys").cloned().unwrap()).unwrap();
    assert_eq!(synced, bundle, "{name}: the synced bundle is the stored one");
    // The backup key in the bundle: the password opens it, and so does the library key; both give the key the writer named.
    if let Some(want) = f.get("bk").and_then(|v| v.as_str()) {
        let dk = crypto::open_bundle(f["password"].as_str().unwrap(), &bundle).unwrap();
        assert_eq!(crypto::open_bundle_bk(f["password"].as_str().unwrap(), &bundle).map(|k| crypto::b64e(&k)).as_deref(), Some(want), "{name}: wrapped_bk");
        assert_eq!(crypto::open_bk(&dk, &bundle.bk).map(|k| crypto::b64e(&k)).as_deref(), Some(want), "{name}: bk");
        assert!(crypto::open_bundle_bk("not the password", &bundle).is_none());
    }
    let rep = Replica::restore(&snap, gleanash_core::DEFAULT_TOMB_CAP).unwrap();
    let devices: BTreeMap<String, DeviceDoc> = rep.records().filter(|r| r.kind == kind::DEVICE && r.is_live()).map(|r| (r.id.clone(), DeviceDoc::from_meta(&v.meta[&r.id]))).collect();
    let me = &devices[exp["device"].as_str().unwrap()];
    assert_eq!((me.kind.as_str(), me.role), ("web", Role::Cache), "{name}: the web device record");
    // `temp` a web device writes, and the record's sealed plaintext: byte for byte what the desktop writes for it.
    if let Some(at) = exp.get("device_temp") {
        let id = exp["device"].as_str().unwrap();
        assert_eq!(me.temp, at.as_i64().unwrap(), "{name}: the device record's temp");
        let dk = crypto::open_bundle(f["password"].as_str().unwrap(), &bundle).unwrap();
        let x = &rep.record(id).unwrap().vers[0];
        let plain = crypto::open_record(&dk, kind::DEVICE, id, &x.v).expect("device record opens");
        let doc: MetaDoc = serde_json::from_str(&plain).unwrap();
        assert_eq!(serde_json::to_string(&doc).unwrap(), plain, "{name}: the device record serialized as the desktop serializes it");
        assert!(plain.contains(&format!("\"temp\":{at}")), "{name}: {plain}");
    }
    // items: names, tags, stars, folders, locked membership
    for (id, want) in exp["items"].as_object().unwrap() {
        let it = v.items.get(id).unwrap_or_else(|| panic!("{name}: item {id} not visible"));
        assert_eq!(it.name, want["name"].as_str().unwrap(), "{name}: {id} name");
        if let Some(t) = want.get("tags") {
            assert_eq!(serde_json::to_value(&it.tags).unwrap(), *t, "{name}: {id} tags");
        }
        if let Some(s) = want.get("star") {
            assert_eq!(it.star as u64, s.as_u64().unwrap(), "{name}: {id} star");
        }
        if let Some(vlt) = want.get("vault") {
            assert_eq!(serde_json::to_value(&it.vault).unwrap(), *vlt, "{name}: {id} vault");
        }
        if let Some(u) = want.get("url") {
            assert_eq!(it.url, u.as_str().unwrap(), "{name}: {id} url");
            if want.get("link").is_none() {
                assert!(it.file.fk.is_empty(), "{name}: {id} is address-only");
            }
        }
        if let Some(ch) = want.get("link") {
            // A link item the web wrote: the same record shape, and the hash the desktop computes from the address.
            let f_ = &it.file;
            assert_eq!(f_.ch, gleanash_core::link::link_hash(&it.url), "{name}: {id} link hash = the desktop's");
            assert_eq!(f_.ch, ch.as_str().unwrap(), "{name}: {id} link hash");
            assert_eq!(f_.title, want["title"].as_str().unwrap(), "{name}: {id} page title");
            assert!(f_.link && f_.ext == "url" && f_.size == 0 && f_.mime.is_empty() && !f_.has_original() && f_.has_preview(), "{name}: {id} is a link item with a preview and no original: {f_:?}");
            let st = crypto::b64d(f["blobs"][format!("{id}/thumb")].as_str().unwrap()).unwrap();
            assert!(crypto::open_file(&f_.fk, id, "thumb", &st).is_some(), "{name}: {id} preview opens with the link's own key");
        }
        if let Some(k) = want.get("clip") {
            // A clip the web wrote: the same record shape, and the hash the desktop computes from the original's.
            assert_eq!(serde_json::to_value(&it.file.clip).unwrap(), *k, "{name}: {id} clip");
            let c = it.file.clip.as_ref().unwrap();
            assert_eq!(it.file.ch, gleanash_core::clip::clip_hash(&c.sch, c.a, c.b), "{name}: {id} clip hash = the desktop's");
            assert_eq!(it.file.size, 0, "{name}: {id} has no file of its own");
            let preview = want.get("preview") != Some(&json!(false)); // an audio clip has none
            assert!(!it.file.has_original() && it.file.has_preview() == preview && !it.file.fk.is_empty(), "{name}: {id} has no original, a preview: {preview}");
            if preview {
                let st = crypto::b64d(f["blobs"][format!("{id}/thumb")].as_str().unwrap()).unwrap();
                assert!(crypto::open_file(&it.file.fk, id, "thumb", &st).is_some(), "{name}: {id} preview opens with the clip's own key");
            }
        }
        if let Some(cite) = want.get("cite") {
            let got = it.cite.as_ref().unwrap_or_else(|| panic!("{name}: {id} cite missing"));
            assert_eq!(serde_json::to_value(got).unwrap(), *cite, "{name}: {id} cite");
        }
        if let Some(w) = want.get("palette_w") {
            // The shares of a record the web wrote, and its sealed plaintext: byte for byte what the desktop writes for it.
            assert_eq!(serde_json::to_value(&it.file.palette_w).unwrap(), *w, "{name}: {id} palette_w");
            let dk = crypto::open_bundle(f["password"].as_str().unwrap(), &bundle).unwrap();
            let x = &rep.record(id).unwrap().vers[0];
            let plain = crypto::open_record(&dk, kind::ITEM, id, &x.v).expect("record opens");
            let doc: ItemDoc = serde_json::from_str(&plain).unwrap();
            assert_eq!(serde_json::to_string(&doc).unwrap(), plain, "{name}: {id} serialized as the desktop serializes it");
            assert!(plain.contains(&format!("\"palette_w\":{w},\"added\":")), "{name}: {id}: {plain}");
        }
        if let Some(t) = want.get("taken") {
            // The date taken an item added on the web carries: the same value the desktop's
            // explorer gives for that file (written by parity.mjs from `taken.probe`).
            let want_taken = t.as_i64().unwrap_or_else(|| panic!("{name}: {id}: taken expectation {t}"));
            assert_eq!(it.file.taken, want_taken, "{name}: {id} taken");
            let off = want.get("taken_off").and_then(|x| x.as_i64()).map(|x| x as i16);
            assert_eq!(it.file.taken_off, off, "{name}: {id} taken_off");
        }
        if let Some(b64) = want.get("original") {
            let sealed = crypto::b64d(f["blobs"][format!("{id}/original")].as_str().unwrap()).unwrap();
            let plain = crypto::open_file(&it.file.fk, id, "original", &sealed).expect("original opens with the desktop's open_file");
            assert_eq!(crypto::b64e(&plain), b64.as_str().unwrap(), "{name}: {id} original bytes");
            if it.file.has_thumb {
                let st = crypto::b64d(f["blobs"][format!("{id}/thumb")].as_str().unwrap()).unwrap();
                assert!(crypto::open_file(&it.file.fk, id, "thumb", &st).is_some(), "{name}: {id} preview opens");
            }
        }
    }
    // mood boards the web made: the same elements, summary and references here
    if let Some(boards) = exp.get("boards") {
        let keys = Keys { dk: crypto::open_bundle(f["password"].as_str().unwrap(), &bundle).unwrap(), ..Default::default() };
        for (id, want) in boards.as_object().unwrap() {
            let mut open = |r: &gleanash_core::Record, x: &gleanash_core::Version| keys.get(x.k.as_deref()).and_then(|k| crypto::open_record(k, &r.kind, &r.id, &x.v));
            let doc = merge::decode::<ItemDoc>(rep.record(id).unwrap(), &mut open).and_then(|s| merge::merge_item(&s)).unwrap();
            let got = board::content(&v, id, &doc).unwrap();
            assert_eq!(serde_json::to_value(&got).unwrap(), *want, "{name}: board {id}");
            let e = v.entry(id).unwrap();
            assert!(e.board.as_ref() == Some(&got.board) && !e.file.has_original() && !e.file.has_preview(), "{name}: board {id} in the list");
        }
    }
    // locked folder: the item is hidden without the folder password, and sealed with the vault key
    if let Some(hidden) = exp.get("hidden_without_folder_pw") {
        let v0 = read_library(&snap, &bundle, f["password"].as_str().unwrap(), &[]);
        for id in hidden.as_array().unwrap() {
            assert!(v0.hidden.contains(id.as_str().unwrap()), "{name}: {id} hidden without its folder password");
        }
        let tree: Tree = v.tree.clone();
        for id in hidden.as_array().unwrap() {
            let r = rep.record(id.as_str().unwrap()).unwrap();
            let key = tree.key_of(&v.items[id.as_str().unwrap()].folders);
            assert!(key.is_some() && r.vers.iter().all(|x| x.k == key), "{name}: {id} sealed with its folder's current key");
        }
    }
    // records with equal content: one entry here too, and the web's hash of
    // the bytes is the desktop's
    if let Some(dups) = exp.get("dups") {
        for d in dups.as_array().unwrap() {
            let members: Vec<String> = serde_json::from_value(d["members"].clone()).unwrap();
            let e = v.entry(&members[0]).unwrap_or_else(|| panic!("{name}: entry {} not shown", members[0]));
            assert_eq!(e.members, members, "{name}: merged entry");
            assert_eq!(serde_json::to_value(&e.tags).unwrap(), d["tags"], "{name}: merged tags");
            let bytes = crypto::b64d(d["bytes"].as_str().unwrap()).unwrap();
            assert_eq!(crypto::content_hash(&bytes), d["ch"].as_str().unwrap(), "{name}: crypto.subtle hash = sha2 hash");
            assert_eq!(e.file.ch, d["ch"].as_str().unwrap());
        }
    }
    // the web's vectors equal the desktop's
    if let Some(vecs) = f.get("vectors") {
        let vk: Key = crypto::key_from(&crypto::b64d(vecs["key"].as_str().unwrap()).unwrap()).unwrap();
        let n: [u8; 12] = *b"nonce-12byte";
        assert_eq!(vecs["record"].as_str().unwrap(), crypto::b64e(&crypto::seal_with(&vk, "gleanash:device:dev1", b"{\"name\":\"web\"}", n)), "{name}: record vector");
        assert_eq!(vecs["thumb"].as_str().unwrap(), crypto::b64e(&crypto::seal_with(&vk, "gleanash:thumb:w1", b"thumb", n)), "{name}: file vector");
    }
    eprintln!("{name}: {} items opened with the desktop's code", v.items.len());
}

#[test]
fn web_reads() {
    check_web_file("web.json");
    check_web_file("browser.json");
}

// ---------------------------------------------------------------- §13 identities and key epochs
//
// `member_desktop_writes`: a rekey made the desktop way (gleanash-ident:
// random ephemeral key and nonces, RFC 6979 signature) for the web to
// validate and unwrap (`member_desktop.json`). `member_web_reads`: what the
// web made with Web Crypto (`member_web.json`: an identity, a signed
// certificate, a rekey it issued and wrapped, a ring bundle and a forward
// link) checked here with the desktop's code. The fixed vectors of both
// sides are ident/tests/vectors.json.

mod member_parity {
    use super::dir;
    use gleanash_core::member::keychain::Bundle;
    use gleanash_core::member::{cert_input, Card, Cert, EpochId, Rekey, Tree};
    use gleanash_core::sha256::b64e;
    use gleanash_core::VClock;
    use gleanash_ident as id;
    use serde_json::{json, Value};
    use std::collections::{BTreeMap, BTreeSet};

    const LIB: &str = "legacylib0001";

    fn vectors() -> Value {
        serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../ident/tests/vectors.json")).unwrap()).unwrap()
    }
    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
    }
    /// Identity B of the vectors (the web holds the same one).
    fn b() -> id::Identity {
        let v = vectors();
        id::Identity::from_bytes(&unhex(v["b"]["sk"].as_str().unwrap())).unwrap()
    }

    #[test]
    fn member_desktop_writes() {
        let a = id::Identity::generate();
        let b = b();
        let g = EpochId::genesis();
        let card = |who: &id::Identity, at: u64| {
            let (s, e) = (who.sign_public(), who.rk_public());
            Card { cert: Cert { by: a.member_id(), epoch: g.clone(), at, sig: a.sign(&cert_input(LIB, &s, &e, &a.member_id(), &g, at)) }, sign: s, rk: e }
        };
        let (ra, cb) = (card(&a, 1), card(&b, 2));
        let members: BTreeMap<String, Vec<Card>> = [(a.member_id(), vec![ra.clone()]), (b.member_id(), vec![ra, cb])].into_iter().collect();
        let mut doc = Rekey::draft(LIB, &g, &a.member_id(), 10, &VClock::new(), &members, &BTreeSet::new());
        let dk: id::Key = id::random();
        id::finish_rekey(&mut doc, &dk, &a).unwrap();
        let ok = id::verify_all(&Tree::checks(&[doc.clone()], &[]));
        assert!(Tree::build(LIB, &[doc.clone()], &[], &ok).rejected.is_empty());
        let f = json!({ "lib": LIB, "doc": doc, "dk": b64e(&dk), "b": b.member_id() });
        std::fs::write(dir().join("member_desktop.json"), serde_json::to_string_pretty(&f).unwrap()).unwrap();
    }

    #[test]
    fn member_web_reads() {
        let path = dir().join("member_web.json");
        let Ok(text) = std::fs::read_to_string(&path) else {
            assert!(std::env::var("PARITY_REQUIRE").map_or(true, |r| !r.split(',').any(|x| x == "member_web.json")), "{} missing", path.display());
            eprintln!("{} not there, skipped", path.display());
            return;
        };
        let f: Value = serde_json::from_str(&text).unwrap();
        // An ML-DSA-87 signature made by the web (core.wasm) verifies here, a
        // tampered text does not.
        let (k, msg, sig) = (f["sign"].as_str().unwrap(), f["cert_input"].as_str().unwrap(), f["cert_sig"].as_str().unwrap());
        assert!(id::verify(k, msg, sig) && !id::verify(k, &format!("{msg} "), sig), "web certificate signature");
        // The web's rekey validates with the desktop's verifier, and B unwraps the web's key.
        let doc: Rekey = serde_json::from_value(f["doc"].clone()).unwrap();
        let ok = id::verify_all(&Tree::checks(&[doc.clone()], &[]));
        let t = Tree::build(LIB, &[doc.clone()], &[], &ok);
        assert!(t.rejected.is_empty(), "web rekey refused: {:?}", t.rejected);
        let dk = b().unwrap_rekey(&doc).expect("B unwraps the web's wrap");
        assert_eq!(b64e(&dk), f["dk"].as_str().unwrap());
        // Ring bundle and forward link made with Web Crypto.
        let bundle: Bundle = serde_json::from_value(f["bundle"].clone()).unwrap();
        let ring = id::open_ring(f["password"].as_str().unwrap(), LIB, &bundle).expect("web ring bundle opens");
        assert_eq!(b64e(&ring.concat()), f["ring"].as_str().unwrap());
        let to: EpochId = serde_json::from_value(f["link_to"].clone()).unwrap();
        let next = id::open_link(&ring[ring.len() - 1], LIB, &to, f["link"].as_str().unwrap()).expect("web forward link opens");
        assert_eq!(b64e(&next), f["dk"].as_str().unwrap());
        eprintln!("member_web.json: web signatures, wraps, ring and link verified with the desktop's code");
    }
}
