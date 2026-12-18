use super::*;
use crate::member::carry::{self, Ctx};
use crate::merge::{merge_item, FolderDoc, Merger, VaultDoc};
use crate::store::{Op, Record, Replica, Version};
use crate::vclock::{Dot, VClock};

fn seal(key: Option<&str>, plain: &impl Serialize) -> String {
    format!("{}|{}", key.unwrap_or("DK"), serde_json::to_string(plain).unwrap())
}
fn opener(keys: &BTreeSet<String>) -> impl FnMut(&Record, &Version) -> Option<String> + '_ {
    move |_, x| {
        let (k, p) = x.v.split_once('|')?;
        let ok = match &x.k {
            None => k == "DK",
            Some(kk) => k == kk && keys.contains(kk),
        };
        ok.then(|| p.to_string())
    }
}
fn put(id: &str, kind: &str, key: Option<&str>, d: &impl Serialize) -> Op {
    Op::Put { id: id.into(), kind: kind.into(), v: seal(key, d), k: key.map(Into::into) }
}
fn picture(ch: &str, w: u32, h: u32) -> FileInfo {
    FileInfo { ext: "jpg".into(), mime: "image/jpeg".into(), size: 10, width: w, height: h, added: 7, fk: format!("k-{ch}"), ch: ch.into(), ..Default::default() }
}

/// A library with the replica kept and a merger over it.
struct World {
    rep: Replica,
    mg: Merger,
    c: Clock,
    keys: BTreeSet<String>,
}
impl World {
    fn new() -> World {
        World { rep: Replica::new("L", "A"), mg: Merger::new(), c: Clock::new("A"), keys: BTreeSet::new() }
    }
    fn commit(&mut self, ops: &[Op]) {
        self.rep.commit(ops).unwrap();
        self.refresh();
    }
    fn refresh(&mut self) {
        let keys = self.keys.clone();
        self.mg.update(&self.rep, None, &keys, opener(&keys));
    }
    fn item(&mut self, id: &str, ch: &str, folder: Option<&str>) {
        let mut d = ItemDoc::new(id, picture(ch, 400, 300), &mut self.c, 10);
        if let Some(f) = folder {
            d.add_folder(f, &mut self.c, 10);
        }
        let key = folder.and_then(|f| self.mg.view().tree.key_of(&[f.to_string()]));
        self.commit(&[put(id, "i", key.as_deref(), &d)]);
    }
    /// A folder `id` locked with the key `k<id>`, which is open.
    fn locked_folder(&mut self, id: &str, parent: Option<&str>) {
        let kid = format!("k{id}");
        let mut f = FolderDoc::new(id, parent, &mut self.c, 1);
        f.set_lock(Some(&kid), &mut self.c, 2);
        self.keys.insert(kid.clone());
        self.commit(&[put(&kid, crate::store::VAULT, None, &VaultDoc { folder: id.into(), ..Default::default() }), put(id, "f", None, &f)]);
    }
    fn board(&mut self, folder: Option<&str>, items: &[&str]) -> Result<ItemDoc, BoardError> {
        let items: Vec<String> = items.iter().map(|s| s.to_string()).collect();
        new_board(self.mg.view(), &NewBoard { name: " Poses ", folder, items: &items, fk: "boardkey", now: 1000 }, &mut self.c)
    }
    fn edit(&mut self, doc: &mut ItemDoc, change: Edit) -> Result<bool, BoardError> {
        edit(self.mg.view(), doc, &change, &mut self.c, 2000)
    }
}

fn img(src: &str, x: i32) -> Element {
    Element { t: "img".into(), src: src.into(), x, w: 1000, z: "a0".into(), ..Default::default() }
}
fn txt(text: &str) -> Element {
    Element { t: "txt".into(), text: text.into(), w: 3000, size: 320, bg: true, z: "a4".into(), ..Default::default() }
}
fn puts(list: &[(&str, Element)]) -> Edit {
    Edit { put: list.iter().map(|(i, e)| (i.to_string(), e.clone())).collect(), del: vec![] }
}
fn dels(list: &[&str]) -> Edit {
    Edit { put: Default::default(), del: list.iter().map(|s| s.to_string()).collect() }
}

#[test]
fn a_new_board_is_an_item_without_a_file_that_names_its_items() {
    let mut w = World::new();
    w.item("p1", "H1", None);
    w.item("p2", "H2", None);
    w.item("p3", "H3", None);
    assert_eq!(w.board(None, &["gone"]), Err(BoardError::NoSource));
    assert_eq!(new_board(w.mg.view(), &NewBoard { name: "  ", folder: None, items: &[], fk: "k", now: 1 }, &mut w.c), Err(BoardError::Name));
    let d = w.board(None, &["p1", "p2", "p3"]).unwrap();
    assert_eq!(d.name, "Poses");
    assert_eq!((d.file.ext.as_str(), d.file.mime.as_str(), d.file.size, d.file.ch.as_str(), d.file.has_thumb), (EXT, MIME, 0, "", false));
    assert_eq!((d.file.board.clone(), d.file.fk.as_str(), d.file.added), (Some(BoardInfo { v: 1 }), "boardkey", 1000));
    assert!(!d.file.has_original() && !d.file.has_preview());
    // Two columns: p1, p2 on the first row, p3 below the taller of them.
    let mut els: Vec<&Element> = d.elements.values().collect();
    els.sort_by(|a, b| a.z.cmp(&b.z));
    assert_eq!(els.iter().map(|e| (e.src.as_str(), e.sch.as_str(), e.x, e.y, e.w, e.ar)).collect::<Vec<_>>(), [("p1", "H1", 0, 0, 3000, 7500), ("p2", "H2", 3100, 0, 3000, 7500), ("p3", "H3", 0, 2350, 3000, 7500)]);
    assert!(els.iter().all(|e| !e.h.is_empty() && e.t == "img"));
    // The record's wire form, and the list's summary instead of the elements.
    let json = serde_json::to_string(&d).unwrap();
    assert!(json.contains(r#""board":{"v":1}"#) && json.contains(r#""_board":{"#), "{json}");
    assert_eq!(serde_json::from_str::<ItemDoc>(&json).unwrap(), d);
    w.commit(&[put("b", "i", None, &d)]);
    let e = w.mg.view().entry("b").unwrap();
    let s = e.board.clone().unwrap();
    assert_eq!((s.n, s.bbox, s.rev.len()), (3, [0, 0, 6100, 4600], 16));
    assert!(w.mg.view().entry("p1").unwrap().board.is_none());
    // What board_get gives: elements without stamps, and what each shows here.
    let c = content(w.mg.view(), "b", &d).unwrap();
    assert!(c.elements.values().all(|e| e.h.is_empty()));
    assert_eq!(c.refs.values().cloned().collect::<BTreeSet<_>>(), ["p1", "p2", "p3"].map(String::from).into());
    assert_eq!((c.used, c.v, &c.board), (3, 1, &s));
    let p1 = ItemDoc::new("p", picture("x", 1, 1), &mut w.c, 1);
    assert_eq!(content(w.mg.view(), "p1", &p1), Err(BoardError::NotBoard));
    // A board never goes on a board.
    assert_eq!(w.board(None, &["b"]), Err(BoardError::BoardInBoard));
    let mut other = w.board(None, &[]).unwrap();
    assert_eq!(w.edit(&mut other, puts(&[("e", img("b", 0))])), Err(BoardError::BoardInBoard));
}

#[test]
fn edits_put_whole_elements_and_remove_with_a_tombstone() {
    let mut w = World::new();
    w.item("p1", "H1", None);
    let mut d = w.board(None, &[]).unwrap();
    assert_eq!(content(w.mg.view(), "b", &d).unwrap().board, Summary { n: 0, bbox: [0; 4], rev: summary(&Elements::new()).rev });
    assert!(w.edit(&mut d, puts(&[("e1", img("p1", -1200)), ("t1", txt("손 모양")), ("g1", Element { t: "grp".into(), z: "a5".into(), ..Default::default() })])).unwrap());
    let e1 = d.elements["e1"].clone();
    assert_eq!((e1.sch.as_str(), e1.ar), ("H1", 7500), "filled from the item");
    // The same again, or removing what is not there: nothing to write.
    let before = d.clone();
    assert!(!w.edit(&mut d, puts(&[("e1", img("p1", -1200))])).unwrap());
    assert!(!w.edit(&mut d, dels(&["nothing"])).unwrap());
    assert_eq!(d, before);
    // A move gets a later stamp; the content hash and the ratio stay.
    assert!(w.edit(&mut d, puts(&[("e1", img("p1", 500))])).unwrap());
    assert!(d.elements["e1"].h > e1.h && d.elements["e1"].sch == "H1" && d.elements["e1"].ar == 7500);
    assert_eq!(summary(&d.elements).n, 2, "a group is not counted");
    assert_ne!(summary(&d.elements).rev, summary(&before.elements).rev);
    assert!(w.edit(&mut d, dels(&["e1"])).unwrap());
    let t = d.elements["e1"].clone();
    assert_eq!(t, Element { h: t.h.clone(), del: true, ..Default::default() });
    assert_eq!(serde_json::to_string(&t).unwrap(), format!(r#"{{"h":"{}","del":true}}"#, t.h));
    assert!(!w.edit(&mut d, dels(&["e1"])).unwrap());
    let c = content(w.mg.view(), "b", &d).unwrap();
    assert!(!c.elements.contains_key("e1") && c.used == 3 && c.board.n == 1);
    // An undo puts it back (a new stamp).
    assert!(w.edit(&mut d, puts(&[("e1", img("p1", 500))])).unwrap());
    assert!(!d.elements["e1"].del && d.elements["e1"].h > t.h);
    // The board's modification time follows its elements.
    assert_eq!(d.view("b").modified, crate::hlc::ms_of(&d.elements["e1"].h));
    assert!(d.max_stamp() == d.elements["e1"].h);
}

#[test]
fn elements_are_checked() {
    let mut w = World::new();
    w.item("p1", "H1", None);
    let mut d = w.board(None, &[]).unwrap();
    let bad: Vec<(&str, Element)> = vec![
        ("e", Element { t: "video".into(), ..img("p1", 0) }),
        ("e", Element { x: MAX_COORD + 1, ..img("p1", 0) }),
        ("e", Element { y: -MAX_COORD - 1, ..img("p1", 0) }),
        ("e", Element { w: 0, ..img("p1", 0) }),
        ("e", Element { w: MAX_WIDTH + 1, ..img("p1", 0) }),
        ("e", Element { ar: MAX_AR + 1, ..img("p1", 0) }),
        ("e", Element { r: -1, ..img("p1", 0) }),
        ("e", Element { r: FULL_TURN, ..img("p1", 0) }),
        ("e", Element { f: 4, ..img("p1", 0) }),
        ("e", Element { crop: Some([0, 0, 0, 100]), ..img("p1", 0) }),
        ("e", Element { crop: Some([0, 0, 100, 0]), ..img("p1", 0) }),
        ("e", Element { crop: Some([9001, 0, 1000, 100]), ..img("p1", 0) }),
        ("e", Element { crop: Some([0, 9001, 100, 1000]), ..img("p1", 0) }),
        ("e", Element { crop: Some([0, 0, CROP_SCALE + 1, 1]), ..img("p1", 0) }),
        ("e", Element { crop: Some([u32::MAX, 0, 2, 1]), ..img("p1", 0) }),
        ("e", Element { z: String::new(), ..img("p1", 0) }),
        ("e", Element { z: "a!".into(), ..img("p1", 0) }),
        ("e", Element { g: "e".into(), ..img("p1", 0) }),
        ("e", Element { g: "no spaces".into(), ..img("p1", 0) }),
        ("e", img("", 0)),
        ("e", Element { size: 0, ..txt("a") }),
        ("e", Element { color: MAX_COLOR + 1, ..txt("a") }),
        ("e e", img("p1", 0)),
        ("", img("p1", 0)),
        ("0123456789012345678901234567890123", img("p1", 0)),
    ];
    let before = d.clone();
    for (id, e) in bad {
        assert_eq!(w.edit(&mut d, puts(&[(id, e.clone())])), Err(BoardError::Element), "{id} {e:?}");
    }
    assert_eq!(w.edit(&mut d, puts(&[("e", txt(&"가".repeat(MAX_TEXT + 1)))])), Err(BoardError::Text));
    assert_eq!(w.edit(&mut d, Edit { put: [("e".to_string(), img("p1", 0))].into(), del: vec!["e".into()] }), Err(BoardError::Element));
    // One bad element refuses the whole change.
    assert_eq!(w.edit(&mut d, puts(&[("a", img("p1", 0)), ("b", img("zz", 0))])), Err(BoardError::NoSource));
    assert_eq!(d, before);
    // Fields of another kind are not stored, nor a stamp from outside.
    let mixed = Element { h: "zzzz".into(), text: "x".into(), size: 50, bg: true, ..img("p1", 0) };
    assert!(w.edit(&mut d, puts(&[("e", mixed), ("t", Element { src: "p1".into(), f: 1, gray: true, ..txt(&"가".repeat(MAX_TEXT)) })])).unwrap());
    let (e, t) = (&d.elements["e"], &d.elements["t"]);
    assert!(e.text.is_empty() && e.size == 0 && !e.bg && e.h != "zzzz");
    assert!(t.src.is_empty() && t.f == 0 && !t.gray);
    let mut item = ItemDoc::new("p", picture("x", 1, 1), &mut w.c, 1);
    assert_eq!(w.edit(&mut item, dels(&["e"])), Err(BoardError::NotBoard));
}

#[test]
fn pictures_may_be_cropped_and_only_pictures() {
    let mut w = World::new();
    w.item("p1", "H1", None);
    let mut d = w.board(None, &[]).unwrap();
    // A crop is kept on a picture; the whole picture is stored as none.
    let crop = [2500, 1000, 5000, 6667];
    let cropped = Element { crop: Some(crop), ..img("p1", 0) };
    assert!(w.edit(&mut d, puts(&[("e", cropped), ("full", Element { crop: Some([0, 0, CROP_SCALE, CROP_SCALE]), ..img("p1", 0) }), ("edge", Element { crop: Some([CROP_SCALE - 1, CROP_SCALE - 1, 1, 1]), ..img("p1", 0) })])).unwrap());
    assert_eq!(d.elements["e"].crop, Some(crop));
    assert_eq!((d.elements["full"].crop, d.elements["edge"].crop), (None, Some([CROP_SCALE - 1, CROP_SCALE - 1, 1, 1])));
    let json = serde_json::to_string(&d.elements["e"]).unwrap();
    assert!(json.ends_with(r#","crop":[2500,1000,5000,6667]}"#), "{json}");
    assert!(!serde_json::to_string(&d.elements["full"]).unwrap().contains("crop"));
    // Text and groups drop it like `gray`, even out of range.
    assert!(w.edit(&mut d, puts(&[("t", Element { crop: Some([9000, 9000, 5000, 5000]), ..txt("a") }), ("g", Element { t: "grp".into(), z: "a5".into(), crop: Some([0, 0, 0, 0]), ..Default::default() })])).unwrap());
    assert_eq!((d.elements["t"].crop, d.elements["g"].crop), (None, None));
    // The summary's rev changes with the crop.
    let mut plain = d.elements.clone();
    plain.get_mut("e").unwrap().crop = None;
    assert_ne!(summary(&plain).rev, summary(&d.elements).rev);
    // `link` fills `ar` from the item and the crop: 7500 × 1001 ÷ 3000 = 2502.5, rounded.
    let mut d = w.board(None, &[]).unwrap();
    assert!(w.edit(&mut d, puts(&[("c", Element { crop: Some([0, 0, 3000, 1001]), ..img("p1", 0) })])).unwrap());
    assert_eq!(d.elements["c"].ar, 2503);
    let mut d = w.board(None, &[]).unwrap();
    assert!(w.edit(&mut d, puts(&[("c", img("p1", 0))])).unwrap());
    assert_eq!(d.elements["c"].ar, 7500);
}

#[test]
fn the_box_follows_rotation_and_text_lines() {
    let one = |e: Element| summary(&[("e".to_string(), e)].into()).bbox;
    let e = Element { t: "img".into(), x: 100, y: 200, w: 1000, ar: 5000, ..Default::default() };
    assert_eq!(one(e.clone()), [100, 200, 1000, 500]);
    assert_eq!(one(Element { r: 18000, ..e.clone() }), [100, 200, 1000, 500]);
    assert_eq!(one(Element { r: 9000, ..e.clone() }), [350, -50, 500, 1000]);
    assert_eq!(one(Element { r: 4500, ..e.clone() }), [69, -81, 1062, 1062]);
    let t = Element { t: "txt".into(), w: 3000, size: 320, text: "a\nb".into(), ..Default::default() };
    assert_eq!(one(t.clone()), [0, 0, 3000, 896]);
    assert_eq!(one(Element { ar: 1000, ..t }), [0, 0, 3000, 300]);
    assert_eq!(z_key(0), "a0");
    assert_eq!((z_key(61).as_str(), z_key(62).as_str(), z_key(499).as_str()), ("az", "b00", "b73"));
    assert!((1..MAX_ELEMENTS).all(|i| z_key(i - 1) < z_key(i)));
}

#[test]
fn the_limits_count_tombstones_and_never_stop_a_cleanup() {
    let mut w = World::new();
    w.item("p1", "H1", None);
    let ids: Vec<&str> = vec!["p1"; MAX_ELEMENTS + 1];
    assert_eq!(w.board(None, &ids), Err(BoardError::Full));
    // 500 pictures at once stay well inside the byte limit.
    let mut d = w.board(None, &ids[..MAX_ELEMENTS]).unwrap();
    let n = size_of(&d.elements);
    assert!(n < MAX_BYTES && n > 40_000, "{n}");
    assert_eq!(d.elements.len(), MAX_ELEMENTS);
    assert_eq!(w.edit(&mut d, puts(&[("more", img("p1", 0))])), Err(BoardError::Full));
    // Tombstones count: removing one makes no room, but moving and undoing work.
    let first = d.elements.keys().next().unwrap().clone();
    assert!(w.edit(&mut d, dels(&[&first])).unwrap());
    assert_eq!(w.edit(&mut d, puts(&[("more", img("p1", 0))])), Err(BoardError::Full));
    assert!(w.edit(&mut d, puts(&[(&first, img("p1", 7))])).unwrap());
    // Two devices added at once (a merge never refuses): over the limit, still editable.
    let mut other = d.clone();
    other.elements.insert("fromB".into(), Element { h: other.next_stamp(&mut w.c, 3000), ..img("p1", 0) });
    let mut over = merge_item(&[(Dot::new("A", 1), d.clone()), (Dot::new("B", 1), other)]).unwrap();
    assert_eq!(over.elements.len(), MAX_ELEMENTS + 1);
    assert!(w.edit(&mut over, puts(&[("fromB", img("p1", 5))])).unwrap());
    assert!(w.edit(&mut over, dels(&["fromB"])).unwrap());
    // Bytes: long texts fill the board long before 500.
    let mut d = w.board(None, &[]).unwrap();
    let long = "가".repeat(MAX_TEXT);
    let mut n = 0;
    let err = loop {
        match w.edit(&mut d, puts(&[(&format!("t{n}"), txt(&long))])) {
            Ok(true) => n += 1,
            other => break other,
        }
    };
    assert_eq!(err, Err(BoardError::TooBig));
    assert!((20..22).contains(&n) && size_of(&d.elements) <= MAX_BYTES, "{n} {}", size_of(&d.elements));
    assert!(w.edit(&mut d, dels(&["t0"])).unwrap());
}

#[test]
fn an_item_in_a_locked_folder_only_goes_on_a_board_behind_that_lock() {
    assert!(may_hold(None, None) && may_hold(Some("A"), None) && may_hold(Some("A,B"), Some("A")));
    assert!(!may_hold(None, Some("A")) && !may_hold(Some("A"), Some("A,B")) && !may_hold(Some("B"), Some("A")));
    let mut w = World::new();
    w.locked_folder("L", None);
    w.locked_folder("M", None);
    w.item("secret", "HS", Some("L"));
    w.item("open", "HO", None);
    assert_eq!(w.board(None, &["secret"]), Err(BoardError::Locked));
    assert_eq!(w.board(Some("M"), &["secret"]), Err(BoardError::Locked));
    // Inside the lock: the locked item and an unlocked one.
    let inside = w.board(Some("L"), &["secret", "open"]).unwrap();
    assert_eq!(inside.folder_list(), ["L"]);
    let mut out = w.board(None, &["open"]).unwrap();
    assert_eq!(w.edit(&mut out, puts(&[("e", img("secret", 0))])), Err(BoardError::Locked));
    // An element may not be re-pointed at it either.
    let eid = out.elements.keys().next().unwrap().clone();
    assert_eq!(w.edit(&mut out, puts(&[(&eid, img("secret", 0))])), Err(BoardError::Locked));
    // With the folder closed here the item is not there to put, whatever the caller knows of it.
    w.keys.remove("kL");
    w.refresh();
    assert!(w.mg.view().hidden.contains("secret"));
    assert_eq!(w.edit(&mut out, puts(&[("e", Element { sch: "HS".into(), ar: 7500, ..img("secret", 0) })])), Err(BoardError::NoSource));
}

#[test]
fn a_reference_follows_the_content_and_survives_the_item() {
    let mut w = World::new();
    w.item("p1", "H1", None);
    let mut d = w.board(None, &["p1"]).unwrap();
    let eid = d.elements.keys().next().unwrap().clone();
    let refs = |w: &World, d: &ItemDoc| content(w.mg.view(), "b", d).unwrap().refs.get(&eid).cloned();
    // A copy of the same content: the entry shows the smaller record id.
    w.item("p0", "H1", None);
    assert_eq!(refs(&w, &d), Some("p0".into()));
    w.commit(&[Op::Delete { id: "p0".into() }, Op::Delete { id: "p1".into() }]);
    assert_eq!(refs(&w, &d), None, "a deleted item: the cell stays, with its ratio");
    // The element can still be moved, removed and brought back.
    let mut moved = d.elements[&eid].clone();
    moved.x = 40;
    assert!(w.edit(&mut d, puts(&[(&eid, moved.clone())])).unwrap());
    assert!(w.edit(&mut d, dels(&[&eid])).unwrap());
    assert!(w.edit(&mut d, puts(&[(&eid, moved.clone())])).unwrap());
    assert_eq!((d.elements[&eid].src.as_str(), d.elements[&eid].sch.as_str(), d.elements[&eid].ar), ("p1", "H1", 7500));
    // Not as a new element made from an id alone.
    assert_eq!(w.edit(&mut d, puts(&[("x", img("p1", 0))])), Err(BoardError::NoSource));
    // The same file added again: found by the content hash.
    w.item("again", "H1", None);
    assert_eq!(refs(&w, &d), Some("again".into()));
}

#[test]
fn a_cell_without_a_ref_tells_a_closed_lock_from_a_deleted_item() {
    let mut w = World::new();
    w.locked_folder("L", None);
    w.item("secret", "HS", Some("L"));
    w.item("gone", "HG", None);
    w.item("seen", "HV", None);
    let d = w.board(Some("L"), &["secret", "gone", "seen"]).unwrap();
    let of = |src: &str| d.elements.iter().find(|(_, e)| e.src == src).unwrap().0.clone();
    w.commit(&[Op::Delete { id: "gone".into() }]);
    let c = content(w.mg.view(), "b", &d).unwrap();
    assert!(c.hidden.is_empty() && c.refs.contains_key(&of("secret")));
    // The folder closes (the board record itself could not be read then; its
    // elements as a board outside the lock would hold them).
    w.keys.remove("kL");
    w.refresh();
    let c = content(w.mg.view(), "b", &d).unwrap();
    assert_eq!(c.hidden, BTreeSet::from([of("secret")]));
    assert!(!c.refs.contains_key(&of("secret")) && !c.refs.contains_key(&of("gone")) && c.refs.contains_key(&of("seen")));
}

/// The two devices of §3.3's table: `a` and `b` edit the same board
/// concurrently; both merge orders give the same bytes.
struct Two {
    w: World,
    base: ItemDoc,
}
impl Two {
    fn new() -> Two {
        let mut w = World::new();
        w.item("p1", "H1", None);
        w.item("p2", "H2", None);
        let mut base = w.board(None, &[]).unwrap();
        assert!(w
            .edit(&mut base, puts(&[("one", img("p1", 0)), ("two", img("p2", 0)), ("txt", txt("base")), ("grp", Element { t: "grp".into(), z: "a1".into(), ..Default::default() })]))
            .unwrap());
        Two { w, base }
    }
    /// `a` at `ta`, `b` at `tb` (ms), merged both ways.
    fn run(&mut self, ta: u64, a: Edit, tb: u64, b: Edit) -> ItemDoc {
        let (mut x, mut y) = (self.base.clone(), self.base.clone());
        // Fresh clocks: each case's times are its own.
        assert!(edit(self.w.mg.view(), &mut x, &a, &mut Clock::new("A"), ta).unwrap());
        assert!(edit(self.w.mg.view(), &mut y, &b, &mut Clock::new("B"), tb).unwrap());
        let (dx, dy) = (Dot::new("A", 5), Dot::new("B", 3));
        let m = merge_item(&[(dx.clone(), x.clone()), (dy.clone(), y.clone())]).unwrap();
        // The other order, the other dot order, and one step at a time.
        for other in [
            merge_item(&[(dy.clone(), y.clone()), (dx.clone(), x.clone())]),
            merge_item(&[(Dot::new("Z", 1), x.clone()), (Dot::new("0", 1), y.clone())]),
            merge_item(&[(dx, merge_item(&[(dy.clone(), y)]).unwrap()), (dy, x)]),
        ] {
            assert_eq!(serde_json::to_string(&other.unwrap()).unwrap(), serde_json::to_string(&m).unwrap());
        }
        m
    }
}

#[test]
fn concurrent_edits_merge_per_element() {
    let mut t = Two::new();
    // A moves one element, B another: both stay.
    let m = t.run(5000, puts(&[("one", img("p1", 10))]), 5001, puts(&[("two", img("p2", 20))]));
    assert_eq!((m.elements["one"].x, m.elements["two"].x), (10, 20));
    // Both move the same one: the later stamp.
    let m = t.run(6000, puts(&[("one", img("p1", 10))]), 5000, puts(&[("one", img("p1", 20))]));
    assert_eq!(m.elements["one"].x, 10);
    let m = t.run(5000, puts(&[("one", img("p1", 10))]), 6000, puts(&[("one", img("p1", 20))]));
    assert_eq!(m.elements["one"].x, 20);
    // Removed by A, moved by B: the later one; a later removal removes.
    let m = t.run(6000, dels(&["one"]), 5000, puts(&[("one", img("p1", 20))]));
    assert!(m.elements["one"].del);
    let m = t.run(5000, dels(&["one"]), 6000, puts(&[("one", img("p1", 20))]));
    assert_eq!((m.elements["one"].del, m.elements["one"].x), (false, 20));
    // Both add a picture: both stay.
    let m = t.run(5000, puts(&[("newA", img("p1", 1))]), 5000, puts(&[("newB", img("p2", 2))]));
    assert!(m.elements.contains_key("newA") && m.elements.contains_key("newB"));
    assert_eq!(summary(&m.elements).n, 5);
    // A ungroups (the group is removed), B puts an element into it: it names a group that is not there.
    let m = t.run(5000, dels(&["grp"]), 5000, puts(&[("one", Element { g: "grp".into(), ..img("p1", 0) })]));
    assert!(m.elements["grp"].del);
    assert_eq!(m.elements["one"].g, "grp");
    // Both change the same text: the later one's whole text.
    let m = t.run(5000, puts(&[("txt", txt("from A"))]), 6000, puts(&[("txt", txt("from B"))]));
    assert_eq!(m.elements["txt"].text, "from B");
    // Several at once (an align): each element is decided on its own.
    let m = t.run(5000, puts(&[("one", img("p1", 1)), ("two", img("p2", 1))]), 6000, puts(&[("two", img("p2", 2))]));
    assert_eq!((m.elements["one"].x, m.elements["two"].x), (1, 2));
    // The item's own fields merge beside the elements.
    let (mut x, mut y) = (t.base.clone(), t.base.clone());
    x.set_name("renamed", &mut t.w.c, 7000);
    assert!(edit(t.w.mg.view(), &mut y, &puts(&[("one", img("p1", 9))]), &mut Clock::new("B"), 7000).unwrap());
    let m = merge_item(&[(Dot::new("A", 5), x), (Dot::new("B", 3), y)]).unwrap();
    assert_eq!((m.name.as_str(), m.elements["one"].x), ("renamed", 9));
}

#[test]
fn editing_the_item_keeps_the_elements() {
    // `dedupe::plan_edit` writes every item edit (a rename, a tag) through `merge_entry`.
    let t = Two::new();
    let mut c = Clock::new("A");
    let (w, _) = crate::dedupe::plan_edit(&[("b".to_string(), t.base.clone())], &mut c, 9000, |d, c, now| d.set_name("n", c, now));
    assert_eq!(w[0].1.elements, t.base.elements);
}

/// §13.4: a follow replays the board edits of this device, element by element,
/// and nobody else's.
#[test]
fn the_own_edit_log_carries_board_elements() {
    let mut t = Two::new();
    let before = serde_json::to_string(&t.base).unwrap();
    let mut mine = t.base.clone();
    assert!(edit(t.w.mg.view(), &mut mine, &Edit { put: puts(&[("one", img("p1", 77)), ("new", img("p2", 1))]).put, del: vec!["two".into()] }, &mut t.w.c, 5000).unwrap());
    let after = serde_json::to_string(&mine).unwrap();
    let dot = Dot::new("A", 2);
    let mut log = carry::edits_of("b", "i", &dot, Some(&before), &after);
    let fields: Vec<String> = log.iter().map(|e| match &e.op {
        carry::EditOp::Set { field, .. } => field.clone(),
        o => panic!("{o:?}"),
    }).collect();
    assert_eq!(fields, ["_board/new", "_board/one", "_board/two"], "only what this commit changed, not the whole board");
    // A second move of the same element: compacted to one entry.
    let mid = after.clone();
    assert!(edit(t.w.mg.view(), &mut mine, &puts(&[("one", img("p1", 88))]), &mut t.w.c, 6000).unwrap());
    log.extend(carry::edits_of("b", "i", &Dot::new("A", 3), Some(&mid), &serde_json::to_string(&mine).unwrap()));
    carry::compact(&mut log);
    assert_eq!(log.len(), 3);
    // Replayed onto the base of a new epoch (which has the board as it was).
    let mut rep = Replica::new("L", "N");
    rep.commit(&[put("b", "i", None, &t.base)]).unwrap();
    let keys = BTreeSet::new();
    let out = carry::replay(&log, &VClock::new(), &rep, &Ctx { open_keys: &keys, path: &[] }, opener(&keys)).unwrap();
    let [carry::Write::Put { doc, .. }] = &out.writes[..] else { panic!("{out:?}") };
    let got: ItemDoc = serde_json::from_str(doc).unwrap();
    assert_eq!(got.elements, mine.elements);
}

/// What a newer app adds to an element (a field this version does not know).
fn unknown() -> BTreeMap<String, serde_json::Value> {
    [("stroke".to_string(), serde_json::json!({"x": 10, "y": -5, "w": 500})), ("zz".to_string(), serde_json::json!(1))].into()
}

#[test]
fn unknown_element_fields_survive_a_rewrite() {
    let mut t = Two::new();
    // The board as a newer app wrote it.
    let mut v = serde_json::to_value(&t.base).unwrap();
    for (k, x) in unknown() {
        v["_board"]["one"][k] = x;
    }
    let mut d: ItemDoc = serde_json::from_value(v).unwrap();
    assert_eq!(d.elements["one"].rest, unknown());
    // Written after the known fields.
    let one = serde_json::to_string(&d.elements["one"]).unwrap();
    assert!(one.ends_with(r#""z":"a0","stroke":{"w":500,"x":10,"y":-5},"zz":1}"#), "{one}");
    // Another element moved here: the whole board is written again, with them.
    assert!(t.w.edit(&mut d, puts(&[("two", img("p2", 30))])).unwrap());
    let back: ItemDoc = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
    assert_eq!(back.elements["one"].rest, unknown());
    // The element itself moved here: kept; unknown fields of the input are not taken.
    let input = Element { rest: [("evil".to_string(), serde_json::json!(true))].into(), ..img("p1", 40) };
    assert!(t.w.edit(&mut d, puts(&[("one", input)])).unwrap());
    assert_eq!((d.elements["one"].x, &d.elements["one"].rest), (40, &unknown()));
    // Nor are they on a new element.
    assert!(t.w.edit(&mut d, puts(&[("new", Element { rest: unknown(), ..txt("n") })])).unwrap());
    assert!(d.elements["new"].rest.is_empty());
    assert!(Element { rest: unknown(), ..img("p1", 0) }.clean().unwrap().rest.is_empty());
    // board_get gives them, and the summary's rev changes with them.
    let c = content(t.w.mg.view(), "b", &d).unwrap();
    assert_eq!(c.elements["one"].rest, unknown());
    let mut plain = d.elements.clone();
    plain.get_mut("one").unwrap().rest.clear();
    assert_ne!(summary(&plain).rev, summary(&d.elements).rev);
    // Pointed at another item, or removed: they go.
    assert!(t.w.edit(&mut d, puts(&[("one", img("p2", 40))])).unwrap());
    assert!(d.elements["one"].rest.is_empty());
}

#[test]
fn a_version_rewritten_without_its_unknown_fields_loses_to_it() {
    // An app before `rest` read the board and wrote it again: same stamps, the fields gone.
    let t = Two::new();
    let mut newer = t.base.clone();
    newer.elements.get_mut("one").unwrap().rest = unknown();
    let old = t.base.clone();
    let want = serde_json::to_string(&newer).unwrap();
    for (a, b) in [(Dot::new("A", 1), Dot::new("B", 1)), (Dot::new("B", 1), Dot::new("A", 1))] {
        for m in [merge_item(&[(a.clone(), newer.clone()), (b.clone(), old.clone())]), merge_item(&[(a.clone(), old.clone()), (b.clone(), newer.clone())])] {
            assert_eq!(serde_json::to_string(&m.unwrap()).unwrap(), want);
        }
    }
    let (mut x, mut y) = (old.elements.clone(), newer.elements.clone());
    join(&mut x, &newer.elements);
    join(&mut y, &old.elements);
    assert_eq!((&x, &y), (&newer.elements, &newer.elements));
}

#[test]
fn a_version_without_its_crop_loses_to_the_cropped_one_at_the_same_stamp() {
    let t = Two::new();
    let mut cropped = t.base.clone();
    cropped.elements.get_mut("one").unwrap().crop = Some([2500, 1000, 5000, 6667]);
    let plain = t.base.clone();
    let want = serde_json::to_string(&cropped).unwrap();
    for (a, b) in [(Dot::new("A", 1), Dot::new("B", 1)), (Dot::new("B", 1), Dot::new("A", 1))] {
        for m in [merge_item(&[(a.clone(), cropped.clone()), (b.clone(), plain.clone())]), merge_item(&[(a.clone(), plain.clone()), (b.clone(), cropped.clone())])] {
            assert_eq!(serde_json::to_string(&m.unwrap()).unwrap(), want);
        }
    }
    let (mut x, mut y) = (plain.elements.clone(), cropped.elements.clone());
    join(&mut x, &cropped.elements);
    join(&mut y, &plain.elements);
    assert_eq!((&x, &y), (&cropped.elements, &cropped.elements));
}

/// An app before `crop` kept `crop` in `rest` and wrote it with the rest,
/// keys sorted. With no key sorting before `crop` the bytes are the same as
/// this version writes; with one they differ in order (same fields, same
/// merge order).
#[test]
fn a_rewritten_cropped_element_matches_the_older_app_bytes() {
    let t = Two::new();
    let one = t.base.elements["one"].clone();
    let mut old = Element { crop: None, ..one.clone() };
    old.rest.insert("crop".into(), serde_json::json!([2500, 1000, 5000, 6667]));
    old.rest.insert("zz".into(), serde_json::json!(1));
    let old_bytes = serde_json::to_string(&old).unwrap();
    assert!(old_bytes.ends_with(r#""crop":[2500,1000,5000,6667],"zz":1}"#), "{old_bytes}");
    let new: Element = serde_json::from_str(&old_bytes).unwrap();
    assert_eq!((new.crop, new.rest.keys().cloned().collect::<Vec<_>>()), (Some([2500, 1000, 5000, 6667]), vec!["zz".to_string()]));
    assert_eq!(serde_json::to_string(&new).unwrap(), old_bytes);
    // A rest key sorting before `crop` is written before it by the older app and after it here.
    old.rest.insert("a".into(), serde_json::json!(0));
    let old_bytes = serde_json::to_string(&old).unwrap();
    assert!(old_bytes.ends_with(r#","a":0,"crop":[2500,1000,5000,6667],"zz":1}"#), "{old_bytes}");
    let new: Element = serde_json::from_str(&old_bytes).unwrap();
    let new_bytes = serde_json::to_string(&new).unwrap();
    assert!(new_bytes.ends_with(r#""crop":[2500,1000,5000,6667],"a":0,"zz":1}"#), "{new_bytes}");
    assert_ne!(new_bytes, old_bytes);
}

/// The merge order of this version is the older app's, which kept `crop` in
/// `rest`: known fields first, then the rest (with `crop` inside) as one
/// sorted JSON object, empty smallest.
#[test]
fn the_merge_order_agrees_with_the_older_order_that_kept_crop_in_rest() {
    fn old_rest(e: &Element) -> BTreeMap<String, serde_json::Value> {
        let mut r = e.rest.clone();
        if let Some(c) = e.crop {
            r.insert("crop".into(), serde_json::json!(c));
        }
        r
    }
    fn old_cmp(a: &Element, b: &Element) -> std::cmp::Ordering {
        let (ra, rb) = (old_rest(a), old_rest(b));
        a.known().cmp(&b.known()).then_with(|| match (ra.is_empty(), rb.is_empty()) {
            (true, true) => std::cmp::Ordering::Equal,
            (x, y) if x != y => y.cmp(&x),
            _ => serde_json::to_string(&ra).unwrap().cmp(&serde_json::to_string(&rb).unwrap()),
        })
    }
    let rests: Vec<BTreeMap<String, serde_json::Value>> = vec![
        BTreeMap::new(),
        [("a".to_string(), serde_json::json!(1))].into(),
        [("a".to_string(), serde_json::json!(2))].into(),
        [("zz".to_string(), serde_json::json!(1))].into(),
        [("a".to_string(), serde_json::json!(1)), ("zz".to_string(), serde_json::json!(null))].into(),
        [("a".to_string(), serde_json::json!({"y": [1, "x"], "x": {}}))].into(),
    ];
    let crops = [None, Some([0, 0, 1, 1]), Some([2500, 1000, 5000, 6667]), Some([CROP_SCALE, CROP_SCALE, 1, 1])];
    let mut seed: u64 = 0x9E3779B97F4A7C15;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let els: Vec<Element> = (0..60)
        .map(|_| Element { h: ["", "a", "b"][rnd(3)].into(), t: "img".into(), x: rnd(2) as i32, g: ["", "g"][rnd(2)].into(), crop: crops[rnd(crops.len())], rest: rests[rnd(rests.len())].clone(), ..Default::default() })
        .collect();
    let bytes: Vec<String> = els.iter().map(|e| serde_json::to_string(e).unwrap()).collect();
    for (i, a) in els.iter().enumerate() {
        for (j, b) in els.iter().enumerate() {
            assert_eq!(a.cmp(b), old_cmp(a, b), "{i} {j}: {a:?} {b:?}");
            assert_eq!(a.cmp(b), b.cmp(a).reverse());
            assert_eq!(a.cmp(b).is_eq(), bytes[i] == bytes[j], "{} {}", bytes[i], bytes[j]);
        }
    }
    let mut sorted = els.clone();
    sorted.sort();
    let mut by_old = els.clone();
    by_old.sort_by(old_cmp);
    let bytes = |v: &[Element]| v.iter().map(|e| serde_json::to_string(e).unwrap()).collect::<Vec<_>>();
    assert_eq!(bytes(&sorted), bytes(&by_old));
}

/// The merge order is a total order that agrees with the bytes: equal
/// exactly when written the same, antisymmetric and transitive, so a join
/// gives the same bytes in any order.
#[test]
fn the_merge_order_is_total_and_follows_the_bytes() {
    let rests: Vec<BTreeMap<String, serde_json::Value>> = vec![
        BTreeMap::new(),
        [("a".to_string(), serde_json::json!(1))].into(),
        [("a".to_string(), serde_json::json!(2))].into(),
        [("a".to_string(), serde_json::json!(1.0))].into(),
        [("a".to_string(), serde_json::json!(0.0))].into(),
        [("a".to_string(), serde_json::json!(-0.0))].into(),
        [("b".to_string(), serde_json::json!(null))].into(),
        [("a".to_string(), serde_json::json!(1)), ("b".to_string(), serde_json::json!("s"))].into(),
        [("a".to_string(), serde_json::json!({"y": [1, "x"], "x": {}}))].into(),
    ];
    let mut seed: u64 = 0x2545F4914F6CDD1D;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let crops: [Option<[u32; 4]>; 5] = [None, Some([0, 0, 1, 1]), Some([2500, 1000, 5000, 6667]), Some([CROP_SCALE, CROP_SCALE, 1, 1]), Some([0, 0, CROP_SCALE, CROP_SCALE])];
    let els: Vec<Element> = (0..60)
        .map(|_| Element { h: ["", "a", "b"][rnd(3)].into(), del: rnd(4) == 0, t: ["img", "txt"][rnd(2)].into(), x: rnd(2) as i32, g: ["", "g"][rnd(2)].into(), crop: crops[rnd(crops.len())], rest: rests[rnd(rests.len())].clone(), ..Default::default() })
        .collect();
    let bytes: Vec<String> = els.iter().map(|e| serde_json::to_string(e).unwrap()).collect();
    for (i, a) in els.iter().enumerate() {
        for (j, b) in els.iter().enumerate() {
            assert_eq!(a.cmp(b), b.cmp(a).reverse());
            assert_eq!(a == b, bytes[i] == bytes[j], "{} {}", bytes[i], bytes[j]);
            assert_eq!(a.cmp(b).is_eq(), a == b);
            for c in &els {
                if a <= b && b <= c {
                    assert!(a <= c);
                }
            }
        }
    }
    // Joins of the same versions of one element in every order: the same bytes.
    for _ in 0..200 {
        let vs: Vec<Elements> = (0..3).map(|_| [("e".to_string(), els[rnd(els.len())].clone())].into()).collect();
        let mut seen = BTreeSet::new();
        for p in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            let mut x = Elements::new();
            for i in p {
                join(&mut x, &vs[i]);
            }
            seen.insert(serde_json::to_string(&x).unwrap());
        }
        assert_eq!(seen.len(), 1, "{seen:?}");
    }
}
