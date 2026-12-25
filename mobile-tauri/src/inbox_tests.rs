use super::*;
use crate::tests::{bmp, create, list, ok, phone, Tmp};
use crate::Shell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A share as the extension writes it: its files, then its manifest, then the rename. `at` also names it.
fn share(inbox: &Path, at: u64, folder: Option<&str>, tags: &[&str], files: &[(&str, Vec<u8>)]) -> PathBuf {
    let tmp = inbox.join(format!(".tmp-{at}"));
    std::fs::create_dir_all(&tmp).unwrap();
    let mut items = vec![];
    for (i, (name, bytes)) in files.iter().enumerate() {
        std::fs::create_dir_all(tmp.join(i.to_string())).unwrap();
        std::fs::write(tmp.join(i.to_string()).join(name), bytes).unwrap();
        items.push(Entry { file: format!("{i}/{name}"), url: String::new() });
    }
    let s = Share { v: 1, at, folder: folder.map(String::from), tags: tags.iter().map(|t| t.to_string()).collect(), items, ..Default::default() };
    std::fs::write(tmp.join(MANIFEST), serde_json::to_vec(&s).unwrap()).unwrap();
    let to = inbox.join(format!("share-{at}"));
    std::fs::rename(&tmp, &to).unwrap();
    to
}

/// An address as the extension writes it.
fn address(inbox: &Path, at: u64, url: &str, tags: &[&str], note: &str) {
    let dir = share(inbox, at, None, tags, &[]);
    let m = Share { note: note.into(), items: vec![Entry { file: String::new(), url: url.into() }], ..read(&dir).unwrap() };
    std::fs::write(dir.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
}

/// No web page answers.
fn offline(s: &Shell) {
    *s.control.session().unwrap().fetcher.lock().unwrap() = std::sync::Arc::new(|_: &str, _| Err("no network".into()));
}

fn run(s: &Shell, inbox: &Path) -> Report {
    import(&s.control, inbox, &|| true)
}

fn names_in(s: &Shell) -> Vec<String> {
    let mut n: Vec<String> = list(s).iter().map(|i| i["name"].as_str().unwrap().to_string()).collect();
    n.sort();
    n
}

#[test]
fn a_share_goes_into_its_folder_with_its_tags_and_leaves_the_inbox_empty() {
    let t = Tmp::new("inbox");
    let s = phone(&t);
    let inbox = t.0.join(DIR);
    // Shared before there is a scrapbook, or while it waits for its password: it stays.
    std::fs::create_dir_all(&inbox).unwrap();
    share(&inbox, 1, None, &[], &[("early.bmp", bmp(1))]);
    assert_eq!(run(&s, &inbox), Report::default());
    assert_eq!(waiting(&inbox).len(), 1);
    create(&s);
    let f = ok(&s, json!({"cmd": "folder", "name": "여행"}));
    let f = f.as_str().unwrap();
    share(&inbox, 3, Some(f), &["sea", "여름"], &[("바다.bmp", bmp(2)), ("해.bmp", bmp(3))]);
    // A folder that is gone meanwhile: the picture goes in without one.
    share(&inbox, 2, Some("gone"), &[], &[("lone.bmp", bmp(4))]);
    let r = run(&s, &inbox);
    assert_eq!((r.ids.len(), &r.errors), (4, &vec![]), "{r:?}");
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
    assert_eq!(names_in(&s), ["early", "lone", "바다", "해"]);
    for i in list(&s) {
        let there = ["바다", "해"].contains(&i["name"].as_str().unwrap());
        let texts = |k: &str| {
            let mut v: Vec<String> = i[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
            v.sort();
            v
        };
        assert_eq!((texts("folders"), texts("tags")), if there { (vec![f.to_string()], vec!["sea".into(), "여름".into()]) } else { (vec![], vec![]) }, "{i}");
    }
    s.shutdown();
}

/// Whatever moment the app ends at, the next run finishes the share: nothing is lost and nothing is there twice.
#[test]
fn an_import_cut_short_anywhere_is_finished_by_the_next_run() {
    let t = Tmp::new("inbox-crash");
    let files: Vec<(&str, Vec<u8>)> = vec![("a.bmp", bmp(1)), ("b.bmp", bmp(2)), ("c.bmp", bmp(3))];
    for stop in 0..4 {
        let t2 = Tmp(t.0.join(format!("run-{stop}")));
        let s = phone(&t2);
        create(&s);
        let inbox = t2.0.join(DIR);
        share(&inbox, 5, None, &["x"], &files);
        // Between two items.
        let asked = AtomicUsize::new(0);
        import(&s.control, &inbox, &|| asked.fetch_add(1, Ordering::SeqCst) < stop);
        assert_eq!(list(&s).len(), stop.min(3));
        // Between an item's commit and the deletion of its file: the file is there again (`b` is `a` with another name
        // would be merged as well: equal content is one entry).
        if let Some(dir) = waiting(&inbox).first() {
            for (i, (name, bytes)) in files.iter().enumerate().take(stop) {
                std::fs::write(dir.join(i.to_string()).join(name), bytes).unwrap();
            }
        }
        s.shutdown();
        let s = phone(&t2);
        ok(&s, json!({"cmd": "open", "password": crate::tests::PASSWORD}));
        let r = run(&s, &inbox);
        assert!(r.errors.is_empty(), "{r:?}");
        assert_eq!(names_in(&s), ["a", "b", "c"], "stopped after {stop}");
        assert!(list(&s).iter().all(|i| i["tags"] == json!(["x"])));
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
        s.shutdown();
    }
}

/// What came with a picture: the address it is from and what was written. In an entry that was there before, its own stay.
#[test]
fn a_shared_picture_brings_its_address_and_a_note() {
    let t = Tmp::new("inbox-note");
    let s = phone(&t);
    create(&s);
    let inbox = t.0.join(DIR);
    let with = |at: u64, note: &str, url: &str, file: (&str, Vec<u8>)| {
        let dir = share(&inbox, at, None, &["x"], &[file]);
        let mut m = read(&dir).unwrap();
        m.note = note.into();
        m.items[0].url = url.into();
        std::fs::write(dir.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
    };
    with(1, " 바다에서 ", "https://example.com/post/1", ("a.bmp", bmp(1)));
    with(2, "", "", ("b.bmp", bmp(2)));
    assert_eq!(count(&inbox), 2);
    assert_eq!(run(&s, &inbox).ids.len(), 2);
    let said = |s: &Shell, name: &str| {
        let i = list(s).into_iter().find(|i| i["name"] == name).unwrap();
        let it = ok(s, json!({"cmd": "item", "id": i["id"]}));
        (it["annotation"].as_str().unwrap_or_default().to_string(), it["url"].as_str().unwrap_or_default().to_string())
    };
    assert_eq!(said(&s, "a"), ("바다에서".into(), "https://example.com/post/1".into()));
    assert_eq!(said(&s, "b"), (String::new(), String::new()));
    // The same two again.
    with(3, "again", "https://example.com/post/2", ("c.bmp", bmp(1)));
    with(4, "later", "https://example.com/post/3", ("d.bmp", bmp(2)));
    assert_eq!(run(&s, &inbox).errors, Vec::<String>::new());
    assert_eq!(list(&s).len(), 2);
    assert_eq!(said(&s, "a"), ("바다에서".into(), "https://example.com/post/1".into()));
    assert_eq!(said(&s, "b"), ("later".into(), "https://example.com/post/3".into()));
    assert_eq!(count(&inbox), 0);
    s.shutdown();
}

/// An address is added whatever is behind it: the extension said so when it closed.
#[test]
fn a_shared_address_is_always_in_the_scrapbook() {
    use gleanash::fetch::{not_found, Page};
    let t = Tmp::new("inbox-url");
    let s = phone(&t);
    create(&s);
    *s.control.session().unwrap().fetcher.lock().unwrap() = std::sync::Arc::new(|u: &str, _| match u {
        "https://example.com/picture" => Ok(Page::Media(bmp(1), "found.bmp".into())),
        "https://example.com/text" => Ok(Page::NoImage("Text".into())),
        "https://example.com/gone" => Err(not_found()),
        _ => Err("no network".into()),
    });
    let inbox = t.0.join(DIR);
    for (i, page) in ["picture", "text", "gone", "later"].iter().enumerate() {
        address(&inbox, i as u64, &format!("https://example.com/{page}"), &["web"], "read this");
    }
    let r = run(&s, &inbox);
    assert_eq!((r.ids.len(), r.errors.len()), (4, 0), "{r:?}");
    let mut got: Vec<(String, bool)> = vec![];
    for i in list(&s) {
        let it = ok(&s, json!({"cmd": "item", "id": i["id"]}));
        assert_eq!((&it["annotation"], &it["tags"]), (&json!("read this"), &json!(["web"])), "{it}");
        got.push((it["url"].as_str().unwrap().rsplit('/').next().unwrap().to_string(), it["size"].as_u64().unwrap_or(0) > 0));
    }
    got.sort();
    assert_eq!(got, [("gone".to_string(), false), ("later".into(), false), ("picture".into(), true), ("text".into(), false)]);
    assert_eq!(count(&inbox), 0);
    // The same address again is the same entry, also out of the trash, as with a file.
    let gone = list(&s).into_iter().find(|i| i["url"] == "https://example.com/gone").unwrap()["id"].clone();
    ok(&s, json!({"cmd": "edit", "ids": [gone], "edit": {"trash": true}}));
    address(&inbox, 9, "https://example.com/gone", &["again"], "");
    assert_eq!(run(&s, &inbox).ids, [gone.as_str().unwrap()]);
    let it = ok(&s, json!({"cmd": "item", "id": gone}));
    assert_eq!((list(&s).len(), &it["annotation"], it["tags"].as_array().unwrap().len()), (4, &json!("read this"), 2), "{it}");
    s.shutdown();
}

/// On a full phone a change is only in memory until there is room again, and the app may be ended meanwhile. What was shared
/// leaves the inbox when the scrapbook has it on the disk, not before; and it is there once.
#[test]
fn a_full_phone_loses_nothing_that_was_shared() {
    use gleanash_store::space::limit;
    let t = Tmp::new("inbox-full");
    let (inbox, library) = (t.0.join(DIR), t.0.join("app").join("scrapbook"));
    let mut s = phone(&t);
    create(&s);
    offline(&s);
    let there = |s: &Shell| {
        let mut l: Vec<String> = list(s).iter().map(|i| if i["ext"] == "bmp" { i["name"].as_str().unwrap().into() } else { i["url"].as_str().unwrap().into() }).collect();
        l.sort();
        l
    };
    let (mut all, mut stayed) = (vec![], [0, 0, 0]);
    // Room for nothing, for a part of what has to be written, for all of it.
    for (n, room) in [0, 700, 1_500, 3_000, 5_000, 8_000, 12_000, 16_000, 100_000].into_iter().enumerate() {
        let tags: &[&str] = if n % 4 < 2 { &[] } else { &["x"] };
        address(&inbox, n as u64 * 2 + 1, &format!("https://example.com/{n}"), tags, "");
        share(&inbox, n as u64 * 2 + 2, None, tags, &[(&format!("pic-{n}.bmp"), bmp(n as u8 + 1))]);
        all.extend([format!("pic-{n}"), format!("https://example.com/{n}")]);
        limit(&library, room);
        let r = s.import_inbox().unwrap();
        assert_eq!((r.left, r.errors.is_empty()), (count(&inbox), count(&inbox) == 0), "{r:?}");
        stayed[count(&inbox)] += 1;
        let ended = n % 2 == 0;
        if ended {
            s.shutdown(); // (with no room it can write nothing more, as when it is killed)
        }
        limit(&library, u64::MAX);
        if ended {
            s = phone(&t);
            ok(&s, json!({"cmd": "open", "password": crate::tests::PASSWORD}));
            offline(&s);
            assert!(there(&s).len() + count(&inbox) >= all.len(), "lost with {room} bytes: {:?} and {} in the inbox", there(&s), count(&inbox));
        }
        s.import_inbox();
        all.sort();
        assert_eq!((there(&s), count(&inbox)), (all.clone(), 0), "with {room} bytes");
    }
    assert!(stayed.iter().all(|n| *n > 0), "{stayed:?}");
    s.shutdown();
}

/// What is asked for during a run is done by it, also when something in the inbox cannot be added; and that leaves nothing in
/// the store.
#[test]
fn a_share_that_comes_during_a_run_is_taken_in_by_it() {
    use std::sync::Arc;
    let t = Tmp::new("inbox-again");
    let s = phone(&t);
    let inbox = t.0.join(DIR);
    create(&s);
    let secret = ok(&s, json!({"cmd": "folder", "name": "Secret"})).as_str().unwrap().to_string();
    ok(&s, json!({"cmd": "lock", "folder": secret, "pw": "folder password"}));
    ok(&s, json!({"cmd": "relock", "folder": secret}));
    // Shared before another device locked the folder: it waits until that is open.
    share(&inbox, 1, Some(&secret), &[], &[("a.bmp", bmp(1))]);
    address(&inbox, 2, "https://example.com/", &[], "");
    let (s2, i2) = (Arc::downgrade(&s), inbox.clone());
    *s.control.session().unwrap().fetcher.lock().unwrap() = Arc::new(move |_: &str, _| {
        share(&i2, 3, None, &[], &[("late.bmp", bmp(3))]);
        assert_eq!(s2.upgrade().unwrap().import_inbox(), None, "one run at a time");
        Err("no network".into())
    });
    let files = || s.control.session().unwrap().store().status().originals;
    let r = s.import_inbox().unwrap();
    assert_eq!((r.ids.len(), r.left, r.errors.len()), (2, 1, 1), "{r:?}");
    assert_eq!((list(&s).len(), files(), count(&inbox)), (2, 1, 1));
    ok(&s, json!({"cmd": "unlock", "folder": secret, "pw": "folder password"}));
    assert_eq!(s.import_inbox().unwrap().ids.len(), 1);
    assert_eq!((files(), count(&inbox), s.import_inbox()), (2, 0, None));
    s.shutdown();
}

#[test]
fn half_a_share_waits_and_a_bad_manifest_loses_no_picture() {
    let t = Tmp::new("inbox-bad");
    let s = phone(&t);
    create(&s);
    let inbox = t.0.join(DIR);
    // Being written now: not touched.
    let half = inbox.join(".tmp-now");
    std::fs::create_dir_all(half.join("0")).unwrap();
    std::fs::write(half.join("0").join("half.bmp"), &bmp(1)[..60]).unwrap();
    // The manifest does not read.
    let dir = share(&inbox, 1, None, &[], &[("one.bmp", bmp(2)), ("two.bmp", bmp(3))]);
    std::fs::write(dir.join(MANIFEST), b"{\"items\":[{\"fi").unwrap();
    // A manifest that names a file outside its share, one that is not there and an empty one.
    let outside = t.0.join("outside.bmp");
    std::fs::write(&outside, bmp(9)).unwrap();
    let dir = share(&inbox, 2, None, &[], &[("empty.bmp", vec![]), ("good.bmp", bmp(4))]);
    let mut m = read(&dir).unwrap();
    m.items.extend(["../../outside.bmp".to_string(), outside.display().to_string(), "7/none.bmp".into()].map(|file| Entry { file, url: String::new() }));
    std::fs::write(dir.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
    let r = run(&s, &inbox);
    assert_eq!((r.ids.len(), r.errors.len()), (3, 0), "{r:?}");
    assert_eq!(names_in(&s), ["good", "one", "two"]);
    assert!(half.exists() && outside.exists());
    assert!(waiting(&inbox).is_empty());
    // Not being written any more: the extension was ended.
    sweep(&inbox, HALF_WRITTEN);
    assert!(half.exists());
    std::thread::sleep(Duration::from_millis(50));
    sweep(&inbox, Duration::from_millis(1));
    assert!(!half.exists());
    s.shutdown();
}

#[test]
fn the_extension_hears_nothing_of_a_locked_folder() {
    let t = Tmp::new("names");
    let s = phone(&t);
    let inbox = t.0.join(DIR);
    share(&inbox, 1, None, &[], &[("old.bmp", bmp(1))]);
    s.publish();
    assert!(!t.0.join(NAMES).exists() && !inbox.exists(), "no scrapbook: nothing lies about for nobody");
    create(&s);
    let new = |name: &str, parent: Option<&str>| ok(&s, json!({"cmd": "folder", "name": name, "parent": parent})).as_str().unwrap().to_string();
    let open = new("Open", None);
    let sub = new("Sub", Some(&open));
    let secret = new("Secret", None);
    let below = new("Below", Some(&secret));
    new("Deeper", Some(&below));
    for (n, folder, tags) in [(5, &open, ["often", "both"]), (6, &sub, ["often", "seldom"]), (7, &below, ["hidden", "both"])] {
        share(&inbox, n, Some(folder), &tags, &[("a.bmp", bmp(n as u8))]);
    }
    assert_eq!(s.import_inbox().unwrap().ids.len(), 3);
    ok(&s, json!({"cmd": "lock", "folder": secret, "pw": "folder password"}));
    s.publish();
    let v: Value = serde_json::from_slice(&std::fs::read(t.0.join(NAMES)).unwrap()).unwrap();
    assert_eq!((&v["name"], &v["tags"]), (&json!("Phone"), &json!(["often", "both", "seldom"])));
    let mut got: Vec<(&str, &str, &Value)> = v["folders"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap(), f["id"].as_str().unwrap(), &f["parent"])).collect();
    got.sort_by_key(|f| f.0);
    assert_eq!(got, [("Open", open.as_str(), &Value::Null), ("Sub", sub.as_str(), &json!(open))]);
    // Unlocked for now, it is still left out: the file is not sealed.
    let _ = crate::tests::ask(&s, json!({"cmd": "unlock", "folder": secret, "pw": "folder password"}));
    assert_eq!(list(&s).len(), 3, "it is open");
    let now = names(&s.control).unwrap();
    assert_eq!((now["folders"].as_array().unwrap().len(), &now["tags"]), (2, &v["tags"]));
    // Closed, but there: the next start opens it, or asks for its password. Shares go on meanwhile.
    share(&inbox, 2, None, &[], &[("new.bmp", bmp(2))]);
    ok(&s, json!({"cmd": "close"}));
    s.publish();
    assert!(t.0.join(NAMES).exists() && count(&inbox) == 1);
    // Taken off the phone: from that moment on nothing can be shared to it.
    ok(&s, json!({"cmd": "forget"}));
    assert!(!t.0.join(NAMES).exists() && !inbox.exists());
}
