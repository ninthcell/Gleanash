use super::*;
use crate::merge::{FolderDoc, VaultDoc};
use crate::store::{Op, Record, Replica, Version};
use std::collections::BTreeSet;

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
fn video(fk: &str, ch: &str) -> FileInfo {
    FileInfo { ext: "mp4".into(), mime: "video/mp4".into(), size: 5_000_000, width: 1920, height: 1080, palette: vec![[1, 2, 3]], added: 7, fk: fk.into(), has_thumb: true, ch: ch.into(), ..Default::default() }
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
        let ids: Vec<String> = ops.iter().map(|o| match o {
            Op::Put { id, .. } | Op::Delete { id } => id.clone(),
        }).collect();
        let keys = self.keys.clone();
        self.mg.update(&self.rep, Some(&mut ids.iter().map(String::as_str)), &keys, opener(&keys));
    }
    fn put_item(&mut self, id: &str, d: &ItemDoc) {
        let key = d.folder_list().iter().find_map(|f| self.mg.view().tree.key_of(&[f.clone()]));
        self.commit(&[put(id, "i", key.as_deref(), d)]);
    }
    fn plan(&mut self, src: &str, a: u64, b: u64, now: u64) -> Result<Planned, ClipError> {
        plan(&self.mg, &NewClip { src, a, b, fk: "clipkey", preview: Some(Preview { width: 160, height: 90, palette: vec![[9, 9, 9]], palette_w: vec![100] }), now })
    }
    /// Make the clip and write it as `id`.
    fn make(&mut self, id: &str, src: &str, a: u64, b: u64) -> ItemDoc {
        match self.plan(src, a, b, 1000).unwrap() {
            Planned::New(n) => {
                let d = n.doc(&mut self.c);
                self.put_item(id, &d);
                d
            }
            Planned::Existing(e) => panic!("{e} exists"),
        }
    }
}

#[test]
fn clip_hash_is_pinned() {
    // base64 of SHA-256("gleanash:clip:" ‖ sch ‖ ":" ‖ a ‖ ":" ‖ b), computed outside this code.
    assert_eq!(clip_hash("AbC=", 12000, 18400), "YzBKKS2pyo7ZUjh6VKpYrGGDHclV7SE+xFzG9E5bUok=");
    assert_eq!(clip_hash("", 0, 500), "6VZM8h1DhHBAjXj4XQ4VCguPFugnT7qAjroHgULa2HQ=");
    assert_ne!(clip_hash("x", 1, 2), clip_hash("x", 1, 3));
    assert_ne!(clip_hash("x", 1, 2), clip_hash("y", 1, 2));
}

#[test]
fn clip_field_is_left_out_when_none_and_round_trips() {
    let plain = serde_json::to_string(&video("k", "H")).unwrap();
    assert!(!plain.contains("clip"), "{plain}");
    let f = FileInfo { clip: Some(ClipRef { src: "s".into(), sch: "H".into(), a: 12000, b: 18400 }), fk: "k".into(), ..Default::default() };
    let j = serde_json::to_string(&f).unwrap();
    assert!(j.contains(r#""clip":{"src":"s","sch":"H","a":12000,"b":18400}"#), "{j}");
    assert_eq!(serde_json::from_str::<FileInfo>(&j).unwrap(), f);
    // An unknown original hash is left out of the record.
    let g = FileInfo { clip: Some(ClipRef { src: "s".into(), sch: String::new(), a: 1, b: 2 }), ..Default::default() };
    assert!(serde_json::to_string(&g).unwrap().contains(r#""clip":{"src":"s","a":1,"b":2}"#));
    // has_original: a clip never has one, an address-only item has none yet.
    assert!(video("k", "H").has_original());
    assert!(!f.has_original());
    assert!(!FileInfo::default().has_original());
    assert!(!f.has_preview() && FileInfo { has_thumb: true, ..f.clone() }.has_preview());
}

#[test]
fn new_clip_copies_the_video_and_the_context_once() {
    let mut w = World::new();
    let mut o = ItemDoc::new("dance_ref", video("kv", "HV"), &mut Clock::new("X"), 10);
    o.add_tag("pose", &mut w.c, 10);
    o.add_folder("F", &mut w.c, 10);
    let f = FolderDoc::new("F", None, &mut w.c, 5);
    w.commit(&[put("F", "f", None, &f)]);
    w.put_item("v1", &o);
    let d = w.make("c1", "v1", 12_000, 18_400);
    assert_eq!(d.name, "dance_ref 0:12–0:18");
    let k = &d.file;
    assert_eq!((k.ext.as_str(), k.mime.as_str(), k.size, k.width, k.height), ("mp4", "video/mp4", 0, 1920, 1080));
    assert_eq!((k.fk.as_str(), k.has_thumb, k.added), ("clipkey", true, 1000));
    assert_eq!((k.palette.clone(), k.palette_w.clone()), (vec![[9, 9, 9]], vec![100]), "the palette of the clip's own picture");
    assert_eq!(k.clip, Some(ClipRef { src: "v1".into(), sch: "HV".into(), a: 12_000, b: 18_400 }));
    assert_eq!(k.ch, clip_hash("HV", 12_000, 18_400));
    assert_eq!(d.tag_list(), ["pose"]);
    assert_eq!(d.folder_list(), ["F"]);
    // The view shows it as an ordinary entry that has a clip and no original.
    let e = w.mg.view().entry("c1").unwrap();
    assert!(e.file.clip.is_some() && !e.file.has_original() && e.file.has_preview());
    // Tags and folders are copied once: a later change of the original does not follow.
    let mut od = merge_one(&w, "v1");
    od.add_tag("later", &mut w.c, 2000);
    w.put_item("v1", &od);
    assert_eq!(w.mg.view().entry("c1").unwrap().tags, ["pose"]);
}

fn merge_one(w: &World, id: &str) -> ItemDoc {
    let r = w.rep.record(id).unwrap();
    let keys = w.keys.clone();
    let sibs = crate::merge::decode::<ItemDoc>(r, &mut opener(&keys)).unwrap();
    crate::merge::merge_item(&sibs).unwrap()
}

#[test]
fn the_span_is_checked() {
    let mut w = World::new();
    let o = ItemDoc::new("v", video("kv", "HV"), &mut Clock::new("X"), 10);
    w.put_item("v1", &o);
    let e = |w: &mut World, a, b| w.plan("v1", a, b, 1).err();
    assert_eq!(e(&mut w, 5, 5), Some(ClipError::Range));
    assert_eq!(e(&mut w, 9, 3), Some(ClipError::Range));
    assert_eq!(e(&mut w, 0, MAX_CLIP_MS + 1), Some(ClipError::Range));
    assert_eq!(e(&mut w, 1000, 1499), Some(ClipError::TooShort));
    assert_eq!(e(&mut w, 1000, 1500), None, "0.5 s is the shortest");
    assert_eq!(e(&mut w, 0, 500), None, "from the start");
    // No source, no key, not a video, no file yet.
    assert_eq!(w.plan("zz", 0, 1000, 1).err(), Some(ClipError::NoSource));
    let r = plan(&w.mg, &NewClip { src: "v1", a: 0, b: 1000, fk: "", preview: None, now: 1 });
    assert_eq!(r.err(), Some(ClipError::NoKey));
    let img = ItemDoc::new("p", FileInfo { ext: "png".into(), mime: "image/png".into(), fk: "ki".into(), ..Default::default() }, &mut w.c, 10);
    w.put_item("img", &img);
    assert_eq!(w.plan("img", 0, 1000, 1).err(), Some(ClipError::NotMedia));
    let link = ItemDoc::new("l", FileInfo { mime: "video/mp4".into(), ..Default::default() }, &mut w.c, 10);
    w.put_item("link", &link);
    assert_eq!(w.plan("link", 0, 1000, 1).err(), Some(ClipError::NoFile));
}

/// An audio file (no picture size, no palette) gives a clip the same way; no preview needed.
#[test]
fn an_audio_file_gives_a_clip_without_a_picture() {
    let mut w = World::new();
    let song = FileInfo { ext: "mp3".into(), mime: "audio/mpeg".into(), size: 3_000_000, added: 7, fk: "ka".into(), ch: "HA".into(), ..Default::default() };
    w.put_item("a1", &ItemDoc::new("theme", song, &mut Clock::new("X"), 10));
    let p = plan(&w.mg, &NewClip { src: "a1", a: 12_000, b: 18_400, fk: "clipkey", preview: None, now: 1000 }).unwrap();
    let Planned::New(n) = p else { panic!("new") };
    let d = n.doc(&mut w.c);
    w.put_item("c1", &d);
    let k = &d.file;
    assert_eq!(d.name, "theme 0:12–0:18");
    assert_eq!((k.ext.as_str(), k.mime.as_str(), k.size, k.width, k.height, k.has_thumb), ("mp3", "audio/mpeg", 0, 0, 0, false));
    assert_eq!(k.clip, Some(ClipRef { src: "a1".into(), sch: "HA".into(), a: 12_000, b: 18_400 }));
    assert_eq!(k.ch, clip_hash("HA", 12_000, 18_400));
    let e = w.mg.view().entry("c1").unwrap();
    assert!(e.file.clip.is_some() && !e.file.has_original() && !e.file.has_preview());
    // The same span again is that clip; a clip of the clip names the audio file.
    assert_eq!(w.plan("a1", 12_000, 18_400, 5).unwrap(), Planned::Existing("c1".into()));
    let c2 = w.make("c2", "c1", 13_000, 15_000);
    assert_eq!(c2.file.clip.as_ref().unwrap().src, "a1");
    // Other types are still no media.
    let pdf = FileInfo { ext: "pdf".into(), mime: "application/pdf".into(), fk: "kp".into(), ..Default::default() };
    w.put_item("pdf", &ItemDoc::new("doc", pdf, &mut Clock::new("X"), 10));
    assert_eq!(w.plan("pdf", 0, 1000, 1).err(), Some(ClipError::NotMedia));
}

#[test]
fn the_same_span_twice_is_the_same_clip() {
    let mut w = World::new();
    let o = ItemDoc::new("v", video("kv", "HV"), &mut Clock::new("X"), 10);
    w.put_item("v1", &o);
    w.make("c1", "v1", 1000, 3000);
    // The same original and span again: the clip that is there.
    assert_eq!(w.plan("v1", 1000, 3000, 2000).unwrap(), Planned::Existing("c1".into()));
    // Another span, or one millisecond more, is another clip.
    assert!(matches!(w.plan("v1", 1000, 3001, 2000).unwrap(), Planned::New(_)));
    // Two devices that made it without knowing of each other: one entry (DEDUPE).
    let twin = {
        let mut other = World::new();
        other.put_item("v1", &o);
        other.make("c0", "v1", 1000, 3000)
    };
    w.put_item("c0", &twin);
    let e = w.mg.view().entry("c0").unwrap();
    assert_eq!(e.members, ["c0", "c1"]);
    assert_eq!(w.mg.view().entries().filter(|e| e.file.clip.is_some()).count(), 1);
    assert_eq!(w.plan("v1", 1000, 3000, 2000).unwrap(), Planned::Existing("c0".into()), "the entry's representative");
}

#[test]
fn a_clip_of_a_clip_points_to_the_real_original() {
    let mut w = World::new();
    let o = ItemDoc::new("dance_ref", video("kv", "HV"), &mut Clock::new("X"), 10);
    w.put_item("v1", &o);
    let c1 = w.make("c1", "v1", 10_000, 20_000);
    // The span is on the original's timeline and must lie inside the clip.
    assert_eq!(w.plan("c1", 9_000, 15_000, 1).err(), Some(ClipError::OutsideClip));
    assert_eq!(w.plan("c1", 12_000, 21_000, 1).err(), Some(ClipError::OutsideClip));
    let c2 = w.make("c2", "c1", 12_000, 15_000);
    assert_eq!(c2.file.clip, Some(ClipRef { src: "v1".into(), sch: "HV".into(), a: 12_000, b: 15_000 }), "not a chain: c1 is not named");
    assert_eq!(c2.file.ch, clip_hash("HV", 12_000, 15_000));
    assert_eq!(c2.name, "dance_ref 0:12–0:15", "the original's name, not the first clip's");
    // The same span made from the original gives that clip again.
    assert_eq!(w.plan("v1", 12_000, 15_000, 1).unwrap(), Planned::Existing("c2".into()));
    // Deleting the middle clip leaves c2 whole.
    w.commit(&[Op::Delete { id: "c1".into() }]);
    let c3 = w.mg.view().entry("c2").unwrap();
    assert_eq!(c3.file.clip.as_ref().unwrap().src, "v1");
    drop(c1);
}

#[test]
fn finding_the_original() {
    let mut w = World::new();
    let o = ItemDoc::new("v", video("kv", "HV"), &mut Clock::new("X"), 10);
    w.put_item("v1", &o);
    let c = w.make("c1", "v1", 1000, 3000);
    let r = c.file.clip.clone().unwrap();
    // (1) the record the clip names.
    assert_eq!(find_original(&w.mg, &r, None).map(|e| e.id.as_str()), Some("v1"));
    // (1) its entry, when it was merged into another record of the same content.
    let twin = ItemDoc::new("v again", video("kw", "HV"), &mut Clock::new("X"), 11);
    w.put_item("v0", &twin);
    assert_eq!(find_original(&w.mg, &r, None).map(|e| e.id.as_str()), Some("v0"), "v0 < v1 is the representative now");
    // (2) the record was tidied away: found by the content hash.
    w.commit(&[Op::Delete { id: "v1".into() }]);
    assert_eq!(find_original(&w.mg, &r, None).map(|e| e.id.as_str()), Some("v0"));
    // (3) the original is gone altogether: none (the clip stays).
    w.commit(&[Op::Delete { id: "v0".into() }]);
    assert!(find_original(&w.mg, &r, None).is_none());
    assert!(w.mg.view().entry("c1").is_some());
    // And back when the same content is added again.
    let again = ItemDoc::new("v new", video("kn", "HV"), &mut Clock::new("X"), 12);
    w.put_item("v9", &again);
    assert_eq!(find_original(&w.mg, &r, None).map(|e| e.id.as_str()), Some("v9"));
    // A clip is never taken for an original.
    assert!(find_original(&w.mg, &ClipRef { src: "c1".into(), ..Default::default() }, None).is_none());
}

#[test]
fn an_original_without_a_hash_gives_a_clip_without_one() {
    let mut w = World::new();
    let o = ItemDoc::new("old", video("kv", ""), &mut Clock::new("X"), 10);
    w.put_item("v1", &o);
    let d = w.make("c1", "v1", 1000, 3000);
    assert_eq!(d.file.ch, "");
    assert_eq!(d.file.clip, Some(ClipRef { src: "v1".into(), sch: String::new(), a: 1000, b: 3000 }));
    // Still not made twice: found by the original's record and the span.
    assert_eq!(w.plan("v1", 1000, 3000, 5).unwrap(), Planned::Existing("c1".into()));
    assert!(matches!(w.plan("v1", 1000, 3500, 5).unwrap(), Planned::New(_)));
    // Only the original is found by its record.
    assert_eq!(find_original(&w.mg, d.file.clip.as_ref().unwrap(), None).map(|e| e.id.as_str()), Some("v1"));
}

#[test]
fn a_locked_folder_keeps_its_clips_apart() {
    let mut w = World::new();
    let mut f = FolderDoc::new("L", None, &mut w.c, 1);
    f.set_lock(Some("e1"), &mut w.c, 2);
    let vault = VaultDoc { folder: "L".into(), ..Default::default() };
    w.keys.insert("e1".into());
    w.commit(&[put("e1", crate::store::VAULT, None, &vault), put("L", "f", None, &f)]);
    let mut inside = ItemDoc::new("in", video("kv", "HV"), &mut Clock::new("X"), 3);
    inside.add_folder("L", &mut w.c, 3);
    let outside = ItemDoc::new("out", video("kw", "HV"), &mut Clock::new("X"), 4);
    w.put_item("vin", &inside);
    w.put_item("vout", &outside);
    // The clip made from the item in the locked folder is in it too, and is a clip of its own.
    let ci = w.make("cin", "vin", 1000, 3000);
    assert_eq!(ci.folder_list(), ["L"]);
    let co = w.make("cout", "vout", 1000, 3000);
    assert!(co.folder_list().is_empty());
    assert_eq!(w.mg.view().entries().filter(|e| e.file.clip.is_some()).count(), 2, "never merged across the lock");
    assert_eq!(w.plan("vin", 1000, 3000, 9).unwrap(), Planned::Existing("cin".into()));
    assert_eq!(w.plan("vout", 1000, 3000, 9).unwrap(), Planned::Existing("cout".into()));
}

#[test]
fn time_labels() {
    assert_eq!(time_label(0), "0:00");
    assert_eq!(time_label(18_400), "0:18");
    assert_eq!(time_label(61_999), "1:01");
    assert_eq!(time_label(3_599_000), "59:59");
    assert_eq!(time_label(3_600_000), "1:00:00");
    assert_eq!(time_label(3_725_000), "1:02:05");
}

/// The shares go with the colours; they are left out of a record when empty, an older record reads
/// without them, and shares that do not fit the colours are not recorded.
#[test]
fn palette_shares() {
    let old = r#"{"ext":"png","palette":[[1,2,3]],"added":7}"#;
    let f: FileInfo = serde_json::from_str(old).unwrap();
    assert!(f.palette_w.is_empty());
    assert_eq!(serde_json::to_string(&f).unwrap(), old, "an older record is written back as it was");
    // A whole item record of before the field.
    let d: ItemDoc = serde_json::from_str(r#"{"name":"n","palette":[[1,2,3]],"added":7,"fk":"k","_h":{}}"#).unwrap();
    assert!(d.file.palette_w.is_empty() && d.file.palette == vec![[1, 2, 3]]);
    let mut g = f.clone();
    g.set_palette(vec![[1, 2, 3], [4, 5, 6]], vec![70, 30]);
    assert_eq!(serde_json::to_string(&g).unwrap(), r#"{"ext":"png","palette":[[1,2,3],[4,5,6]],"palette_w":[70,30],"added":7}"#);
    for bad in [vec![], vec![100], vec![50, 30, 20], vec![101, 0]] {
        g.set_palette(vec![[1, 2, 3], [4, 5, 6]], bad);
        assert!(g.palette_w.is_empty() && g.palette.len() == 2);
    }
    g.set_palette(vec![[1, 1, 1]; 9], vec![11; 9]);
    assert_eq!((g.palette.len(), g.palette_w.len()), (8, 8));
}

/// A clip with no picture of its own takes the source's colours and shares.
#[test]
fn a_clip_without_a_picture_keeps_the_sources_shares() {
    let mut w = World::new();
    let file = FileInfo { palette: vec![[1, 2, 3], [4, 5, 6]], palette_w: vec![80, 20], ..video("kv", "HV") };
    let o = ItemDoc::new("v", file, &mut Clock::new("X"), 10);
    w.put_item("v1", &o);
    match plan(&w.mg, &NewClip { src: "v1", a: 0, b: 1000, fk: "k", preview: None, now: 1 }).unwrap() {
        Planned::New(n) => assert_eq!((n.file.palette, n.file.palette_w), (vec![[1, 2, 3], [4, 5, 6]], vec![80, 20])),
        Planned::Existing(e) => panic!("{e} exists"),
    }
}
