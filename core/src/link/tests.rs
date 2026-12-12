use super::*;
use crate::merge::Merger;
use crate::store::{Op, Replica};
use std::collections::BTreeSet;

const PAGE: &str = "https://youtu.be/dQw4w9WgXcQ";

fn new<'a>(url: &'a str, title: &'a str, preview: Option<Preview>) -> NewLink<'a> {
    NewLink { url, name: "", title, fk: "linkkey", preview, now: 1000 }
}

fn picture() -> Option<Preview> {
    Some(Preview { width: 1280, height: 720, palette: vec![[1, 2, 3]], palette_w: vec![] })
}

#[test]
fn link_hash_is_pinned() {
    // base64 of SHA-256("gleanash:link:" ‖ canonical), computed outside this code.
    assert_eq!(link_hash(PAGE), "Mdabt4g/ENIrH6SbglmJtJescGjEvpDo8ugUIOloHoI=", "youtube:dQw4w9WgXcQ");
    assert_eq!(link_hash("https://x.com/SpaceX/status/1649172873494556679"), "mxiVKcm04nmgzZ3X7MFW4md651Kr4MQk5wZctVxWVZk=", "x:1649172873494556679");
    // An address with no embed is its own name.
    assert_eq!(link_hash("https://example.com/page"), "ShqWGrEZ4GsSzpGpCzzAwL4+rlHD/oLJ+C3zpsoDAGY=");
    // Equal content, equal hash: the host's spelling and the start time are not part of it.
    assert_eq!(link_hash("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=90"), link_hash(PAGE));
    assert_eq!(link_hash("https://twitter.com/a/status/20"), link_hash("https://x.com/b/status/20"));
    assert_ne!(link_hash("https://youtu.be/AAAAAAAAAAA"), link_hash(PAGE));
}

#[test]
fn a_link_record_has_a_preview_and_no_original() {
    let mut c = Clock::new("A");
    let d = write(None, &new(PAGE, " A video ", picture()), &mut c).unwrap();
    assert_eq!((d.name.as_str(), d.url.as_str()), ("A video", PAGE));
    let f = &d.file;
    assert_eq!((f.ext.as_str(), f.mime.as_str(), f.size, f.width, f.height, f.added), ("url", "", 0, 1280, 720, 1000));
    assert_eq!((f.fk.as_str(), f.has_thumb, f.link, f.palette.clone()), ("linkkey", true, true, vec![[1, 2, 3]]));
    assert_eq!(f.ch, link_hash(PAGE));
    assert!(!f.has_original() && f.has_preview() && f.clip.is_none());
    // Without a picture: a key, nothing to fetch; the name falls back to the address.
    let d = write(None, &new(PAGE, "", None), &mut c).unwrap();
    assert_eq!(d.name, PAGE);
    assert!(d.file.link && !d.file.has_original() && !d.file.has_preview() && d.file.width == 0 && !d.file.fk.is_empty());
}

#[test]
fn the_link_field_is_left_out_when_false() {
    let plain = serde_json::to_string(&FileInfo { ext: "url".into(), fk: "k".into(), ..Default::default() }).unwrap();
    assert!(!plain.contains("link"), "{plain}");
    // A `.url` file somebody added is a file like any other.
    assert!(serde_json::from_str::<FileInfo>(&plain).unwrap().has_original());
    let f = FileInfo { link: true, fk: "k".into(), ..Default::default() };
    let j = serde_json::to_string(&f).unwrap();
    assert!(j.contains(r#""link":true"#), "{j}");
    assert_eq!(serde_json::from_str::<FileInfo>(&j).unwrap(), f);
}

#[test]
fn only_a_new_an_address_only_or_a_link_record_takes_it() {
    let mut c = Clock::new("A");
    // An address-only item: it keeps its time of adding and what the person set.
    let mut a = ItemDoc::new("watch", FileInfo { added: 7, ..Default::default() }, &mut c, 7);
    a.set_url(PAGE, &mut c, 7);
    a.add_tag("t", &mut c, 7);
    let d = write(Some(a.clone()), &NewLink { name: "A video", ..new(PAGE, "A video", picture()) }, &mut c).unwrap();
    assert_eq!((d.name.as_str(), d.file.title.as_str(), d.file.added, d.tag_list()), ("A video", "A video", 7, vec!["t".to_string()]));
    assert!(d.h["url"] == a.h["url"], "the same address is not written again");
    // Without a name to give, the record keeps its own; the title is the page's.
    let kept = write(Some(a.clone()), &new(PAGE, "A video", None), &mut c).unwrap();
    assert_eq!((kept.name.as_str(), kept.file.title.as_str()), ("watch", "A video"));
    // A link item again (its address changed): a new key, the new address and hash; "" keeps the name.
    let page = "https://example.com/post";
    let e = write(Some(d), &NewLink { fk: "second", ..new(page, "", None) }, &mut c).unwrap();
    assert_eq!((e.name.as_str(), e.url.as_str(), e.file.fk.as_str(), e.file.has_thumb, e.file.ch.clone()), ("A video", page, "second", false, link_hash(page)));
    // A record with a file of its own, a clip or an item with no address takes nothing.
    let file = ItemDoc::new("photo", FileInfo { ext: "jpg".into(), fk: "k".into(), ..Default::default() }, &mut c, 7);
    assert_eq!(write(Some(file), &new(PAGE, "x", None), &mut c), None);
    let clip = ItemDoc::new("clip", FileInfo { fk: "k".into(), clip: Some(Default::default()), ..Default::default() }, &mut c, 7);
    assert_eq!(write(Some(clip), &new(PAGE, "x", None), &mut c), None);
    let bare = ItemDoc::new("bare", FileInfo::default(), &mut c, 7);
    assert_eq!(write(Some(bare), &new(PAGE, "x", None), &mut c), None);
    // And neither an address nor a key may be missing.
    assert_eq!(write(None, &new("  ", "x", None), &mut c), None);
    assert_eq!(write(None, &NewLink { fk: "", ..new(PAGE, "x", None) }, &mut c), None);
}

#[test]
fn an_address_is_stored_with_a_lower_case_scheme() {
    assert_eq!(tidy_url("  HTTPS://X.com/a/status/1 "), "https://X.com/a/status/1");
    assert_eq!(tidy_url("Http://example.com"), "http://example.com");
    assert_eq!(tidy_url("file:///c:/x"), "file:///c:/x");
    assert_eq!(tidy_url("링크"), "링크");
}

#[test]
fn equal_links_are_shown_as_one_entry() {
    let mut c = Clock::new("A");
    let mut rep = Replica::new("L", "A");
    let mut put = |rep: &mut Replica, id: &str, url: &str| {
        let d = write(None, &new(url, id, picture()), &mut c).unwrap();
        rep.commit(&[Op::Put { id: id.into(), kind: "i".into(), v: serde_json::to_string(&d).unwrap(), k: None }]).unwrap();
    };
    put(&mut rep, "a", PAGE);
    put(&mut rep, "b", "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    put(&mut rep, "c", "https://youtu.be/AAAAAAAAAAA");
    let mut m = Merger::new();
    m.update(&rep, None, &BTreeSet::new(), |_, x| Some(x.v.clone()));
    let v = m.view();
    assert_eq!(v.entries().count(), 2);
    assert_eq!(v.entry("a").unwrap().members, ["a", "b"]);
    assert_eq!(m.find(None, &link_hash(PAGE)), Some("a"));
}
