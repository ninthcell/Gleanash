//! Fixed vectors for the date-taken explorer (`core/src/taken.rs`) and the
//! `taken` / `taken_off` file-group fields.

use gleanash_core::merge::{self, FileInfo, ItemDoc};
use gleanash_core::taken::{Explorer, Step, Taken};
use gleanash_core::{Clock, Dot};

fn b64d(s: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for &c in s.as_bytes() {
        if matches!(c, b'=' | b'\n' | b'\r') {
            continue;
        }
        let v = val(c).unwrap_or_else(|| panic!("bad base64 byte {c}"));
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1u32 << bits) - 1;
        }
    }
    out
}

#[test]
fn taken_vectors() {
    let text = include_str!("fixtures/taken_vectors.json");
    let root: serde_json::Value = serde_json::from_str(text).unwrap();
    let now = root["now_ms"].as_i64().unwrap();
    let vectors = root["vectors"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for v in vectors {
        let name = v["name"].as_str().unwrap();
        let data = b64d(v["b64"].as_str().unwrap());
        let expect = if v["expect"].is_null() {
            None
        } else {
            Some(Taken {
                taken: v["expect"]["taken"].as_i64().unwrap(),
                taken_off: v["expect"]["taken_off"].as_i64().map(|x| x as i16),
            })
        };
        let offset_min = v.get("offset_min").and_then(|x| x.as_i64()).unwrap_or(0) as i16;
        let need_offset_ms = v.get("need_offset_ms").and_then(|x| x.as_i64());
        let prefix_len = data.len().min(64 << 10);
        let mut ex = Explorer::new(&data[..prefix_len], data.len() as u64, now);
        let mut reads = 1u32;
        let mut total = prefix_len as u64;
        let mut asked_offset = None;
        let mut steps = 0;
        let got = loop {
            steps += 1;
            assert!(steps <= 64, "{name}: too many steps");
            match ex.step() {
                Step::Need { offset, len } => {
                    reads += 1;
                    assert!(reads <= 16, "{name}: over 16 reads");
                    total += len as u64;
                    assert!(total <= 1 << 20, "{name}: over 1 MiB");
                    let off = offset as usize;
                    let end = off + len as usize;
                    assert!(end <= data.len(), "{name}: asked past the file ({off}+{len} > {})", data.len());
                    ex.feed(&data[off..end]);
                }
                Step::NeedOffset { utc_ms } => {
                    asked_offset = Some(utc_ms);
                    ex.feed_offset(offset_min);
                }
                Step::Done(t) => break t,
            }
        };
        assert_eq!(got, expect, "{name}");
        match need_offset_ms {
            Some(ms) => assert_eq!(asked_offset, Some(ms), "{name}: NeedOffset instant"),
            None => assert_eq!(asked_offset, None, "{name}: unexpected NeedOffset"),
        }
    }
}

#[test]
fn fields_serialize_only_when_set() {
    let base = FileInfo { ext: "jpg".into(), fk: "k".into(), added: 1, ..Default::default() };
    let plain = serde_json::to_string(&base).unwrap();
    assert!(!plain.contains("taken"), "{plain}");
    let mut c = Clock::new("devA");
    let doc = ItemDoc::new(
        "cat",
        FileInfo { taken: 1_714_596_600_123, taken_off: Some(540), ..base.clone() },
        &mut c,
        100,
    );
    let json = serde_json::to_string(&doc).unwrap();
    assert!(json.contains("\"taken\":1714596600123"), "{json}");
    assert!(json.contains("\"taken_off\":540"), "{json}");
    let view = doc.view("id1");
    assert_eq!((view.file.taken, view.file.taken_off), (1_714_596_600_123, Some(540)));
}

#[test]
fn merge_keeps_the_winning_file_groups_taken() {
    let mut ca = Clock::new("devA");
    let mut cb = Clock::new("devB");
    let base = FileInfo { ext: "jpg".into(), fk: "k".into(), added: 1, ..Default::default() };
    let a = ItemDoc::new("a", FileInfo { taken: 1000, taken_off: Some(540), ..base.clone() }, &mut ca, 100);
    let b = ItemDoc::new("b", FileInfo { taken: 2000, taken_off: None, ..base.clone() }, &mut cb, 200);
    let ab = merge::merge_item(&[(Dot::new("devA", 1), a.clone()), (Dot::new("devB", 1), b.clone())]).unwrap();
    assert_eq!((ab.file.taken, ab.file.taken_off), (2000, None));
    let ba = merge::merge_item(&[(Dot::new("devB", 1), b.clone()), (Dot::new("devA", 1), a.clone())]).unwrap();
    assert_eq!(ba, ab, "order-free");
    // set_ch rewrites the file group but keeps its other fields.
    let mut c = a.clone();
    c.set_ch("HASH", &mut ca, 300);
    assert_eq!((c.file.taken, c.file.taken_off), (1000, Some(540)));
    // A sibling without a date taken loses to the file-group winner (the later write).
    let mut d = ItemDoc::new("d", FileInfo { ..base.clone() }, &mut ca, 400);
    d.set_ch("H2", &mut ca, 500);
    let ad = merge::merge_item(&[(Dot::new("devA", 1), a), (Dot::new("devA", 2), d)]).unwrap();
    assert_eq!((ad.file.taken, ad.file.taken_off), (0, None));
}

#[test]
fn old_app_keeps_taken_in_rest() {
    let mut ca = Clock::new("devA");
    let added = 1_714_596_600_123i64;
    let new = ItemDoc::new(
        "photo",
        FileInfo {
            ext: "jpg".into(),
            fk: "k".into(),
            added: 1,
            ch: "OLD".into(),
            taken: added,
            taken_off: Some(540),
            ..Default::default()
        },
        &mut ca,
        100,
    );
    let new_json = serde_json::to_value(&new).unwrap();
    assert_eq!(new_json["taken"], added);

    // What an older app that does not know `taken` holds: its file group has
    // only its own fields and `taken` / `taken_off` live in the unknown-field map.
    let mut old = new.clone();
    old.file.taken = 0;
    old.file.taken_off = None;
    old.rest.insert("taken".into(), new_json["taken"].clone());
    old.rest.insert("taken_off".into(), new_json["taken_off"].clone());
    let mut old_clock = Clock::new("devOld");
    // The older app rewrites its file group (the hash back-fill), rest untouched.
    old.set_ch("NEWHASH", &mut old_clock, 200);
    let old_json = serde_json::to_string(&old).unwrap();
    assert!(old_json.contains("\"taken\":1714596600123"), "{old_json}");
    assert!(old_json.contains("\"taken_off\":540"), "{old_json}");

    // The newer app reads it back: the fields are known again, not in rest.
    let back: ItemDoc = serde_json::from_str(&old_json).unwrap();
    assert_eq!((back.file.taken, back.file.taken_off), (added, Some(540)));
    assert!(back.rest.is_empty(), "rest: {:?}", back.rest);
    assert_eq!(back.file.ch, "NEWHASH");

    // Merged with the original sibling (the older app's file stamp is later),
    // the value survives.
    let merged = merge::merge_item(&[(Dot::new("devA", 1), new.clone()), (Dot::new("devOld", 1), back.clone())]).unwrap();
    assert_eq!((merged.file.taken, merged.file.taken_off), (added, Some(540)));
    assert_eq!(merged.file.ch, "NEWHASH");
    // And the merged document writes the field in the file group, not as an unknown.
    let merged_json = serde_json::to_string(&merged).unwrap();
    assert!(merged_json.contains("\"taken\":1714596600123"), "{merged_json}");
    let reparsed: ItemDoc = serde_json::from_str(&merged_json).unwrap();
    assert_eq!((reparsed.file.taken, reparsed.file.taken_off), (added, Some(540)));
    assert_eq!(reparsed.rest, Default::default());
}

fn boxed(ty: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    v.extend_from_slice(ty);
    v.extend_from_slice(payload);
    v
}

#[test]
fn explorer_stops_at_budget_and_keeps_walking_after_the_prefix() {
    // 20 top-level `free` boxes of 64 KiB + 8 bytes: each box header is just
    // past the previous 64 KiB read, so every header asks for another read.
    // With the prefix as read 1 there are at most 15 more reads (1 MiB total).
    let box_len = 64 * 1024 + 8;
    let mut data = Vec::with_capacity(box_len * 20);
    for _ in 0..20 {
        data.extend_from_slice(&(box_len as u32).to_be_bytes());
        data.extend_from_slice(b"free");
        data.resize(data.len() + box_len - 8, 0);
    }
    let prefix_len = data.len().min(64 << 10);
    let mut ex = Explorer::new(&data[..prefix_len], data.len() as u64, 1_767_225_600_000);
    let mut reads = 1u32;
    let mut total = prefix_len as u64;
    let mut steps = 0;
    let got = loop {
        steps += 1;
        assert!(steps < 40, "explorer did not stop");
        match ex.step() {
            Step::Need { offset, len } => {
                reads += 1;
                total += len as u64;
                assert!(len as usize <= 64 << 10);
                let off = offset as usize;
                ex.feed(&data[off..off + len as usize]);
            }
            Step::NeedOffset { .. } => panic!("not a video"),
            Step::Done(t) => break t,
        }
    };
    assert_eq!(got, None);
    assert!(reads <= 16, "reads: {reads}");
    assert!(total <= 1 << 20, "bytes: {total}");
    assert_eq!((reads, total), (16, 1 << 20), "the budget is 16 reads / 1 MiB");

    // A valid `moov`/`mvhd` past the prefix: the box is skipped by offsets and
    // the second read gets only the tail with it.
    let utc_ms = 1_704_067_200_000i64; // 2024-01-01T00:00:00Z
    let secs = (utc_ms / 1000 + 2_082_844_800) as u32;
    let mut mvhd = Vec::new();
    mvhd.extend_from_slice(&[0, 0, 0, 0]);
    mvhd.extend_from_slice(&secs.to_be_bytes());
    let mvhd = boxed(b"mvhd", &mvhd);
    let moov = boxed(b"moov", &mvhd);
    let ftyp = boxed(b"ftyp", b"isom\0\0\0\0isom");
    let free = boxed(b"free", &vec![0u8; 70_000 - 8]);
    let mut file = Vec::new();
    file.extend_from_slice(&ftyp);
    file.extend_from_slice(&free);
    file.extend_from_slice(&moov);
    let prefix_len = file.len().min(64 << 10);
    let mut ex = Explorer::new(&file[..prefix_len], file.len() as u64, 1_767_225_600_000);
    let mut needs = 0;
    let got = loop {
        match ex.step() {
            Step::Need { offset, len } => {
                needs += 1;
                assert!(needs <= 16);
                let off = offset as usize;
                let end = off + len as usize;
                assert!(end <= file.len());
                ex.feed(&file[off..end]);
            }
            Step::NeedOffset { utc_ms: asked } => {
                assert_eq!(asked, utc_ms);
                ex.feed_offset(540);
            }
            Step::Done(t) => break t,
        }
    };
    assert_eq!(needs, 1, "one read past the 64 KiB prefix");
    let want = Taken { taken: utc_ms + 540 * 60_000, taken_off: Some(540) };
    assert_eq!(got, Some(want));
}
