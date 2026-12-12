use super::*;
use crate::merge::{FileInfo, FolderDoc, Merger, VaultDoc};
use crate::store::{Op, Replica};

fn file(fk: &str, ch: &str) -> FileInfo {
    FileInfo { ext: "jpg".into(), size: 10, fk: fk.into(), ch: ch.into(), ..Default::default() }
}
fn item(c: &mut Clock, name: &str, fk: &str, ch: &str, now: u64) -> ItemDoc {
    ItemDoc::new(name, file(fk, ch), c, now)
}
fn m<'a>(v: &'a [(String, ItemDoc)]) -> Vec<(&'a str, &'a ItemDoc)> {
    v.iter().map(|(i, d)| (i.as_str(), d)).collect()
}
fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn fields_merge_across_records_like_siblings() {
    let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
    let mut a = item(&mut ca, "a", "ka", "H", 100);
    a.add_tag("cat", &mut ca, 100);
    a.add_folder("F", &mut ca, 100);
    let mut b = item(&mut cb, "b", "kb", "H", 200);
    b.add_tag("dog", &mut cb, 200);
    b.add_folder("G", &mut cb, 200);
    b.set_star(4, &mut cb, 210);
    let ms = vec![("x2".to_string(), b.clone()), ("x1".to_string(), a.clone())];
    let e = merge_entry(&m(&ms)).unwrap();
    assert_eq!(e.name, "b", "later stamp wins across records");
    assert_eq!(e.star, 4);
    assert_eq!(e.tag_list(), ["cat", "dog"], "both sides' tags (G4)");
    assert_eq!(e.folder_list(), ["F", "G"], "both sides' folders (G4)");
    assert_eq!(e.file.fk, "ka", "file fields of the representative (smallest id)");
    // G1: order-free and idempotent.
    let rev = vec![ms[1].clone(), ms[0].clone()];
    assert_eq!(merge_entry(&m(&rev)).unwrap(), e);
    assert_eq!(merge_entry(&[("x1", &e), ("x2", &e)]).unwrap(), e);
    assert_eq!(merge_entry(&[("x1", &a)]).unwrap(), a, "one member: its own document");
    // Ties (no stamps) go to the smaller record id.
    let p = ItemDoc { name: "p".into(), ..Default::default() };
    let q = ItemDoc { name: "q".into(), ..Default::default() };
    assert_eq!(merge_entry(&[("z", &p), ("y", &q)]).unwrap().name, "q");
}

#[test]
fn trash_rule() {
    let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
    // Two old duplicates (no hash yet); one is thrown away; later the hash
    // is filled in on both: the merged entry stays out of the trash (G5).
    let mut a = item(&mut ca, "a", "ka", "", 100);
    let mut b = item(&mut cb, "b", "kb", "", 110);
    a.set_trashed(true, &mut ca, 200);
    a.set_ch("H", &mut ca, 300);
    b.set_ch("H", &mut cb, 300);
    assert!(!covers(&a), "a trash older than the hash covers only its record");
    let ms = vec![("a".to_string(), a.clone()), ("b".to_string(), b.clone())];
    assert_eq!(merge_entry(&m(&ms)).unwrap().deleted, 0, "trashing one old duplicate does not trash the entry");
    // Trashing the merged entry writes to both: in the trash.
    let (w, _) = plan_edit(&ms, &mut ca, 400, |d, c, n| d.set_trashed(true, c, n));
    assert!(w.iter().all(|(_, d)| d.deleted > 0 && covers(d)));
    assert!(merge_entry(&m(&w)).unwrap().deleted > 0);
    // A copy made before that trash on a device not seen yet: covered.
    let mut cc = Clock::new("C");
    let c_old = item(&mut cc, "c", "kc", "H", 350);
    let mut late = w.clone();
    late.push(("c".into(), c_old));
    assert!(merge_entry(&m(&late)).unwrap().deleted > 0, "the trash of the entry holds for an unseen earlier copy");
    // A copy added after it: add beats trash.
    let c_new = item(&mut cc, "c", "kc", "H", 500);
    let mut late = w.clone();
    late.push(("c".into(), c_new));
    assert_eq!(merge_entry(&m(&late)).unwrap().deleted, 0);
    // Restore of the entry: out for all.
    let (r, _) = plan_edit(&w, &mut ca, 600, |d, c, n| d.set_trashed(false, c, n));
    assert!(r.iter().all(|(_, d)| d.deleted == 0));
    assert_eq!(merge_entry(&m(&r)).unwrap().deleted, 0);
}

#[test]
fn edit_plan_writes_every_member_and_wins() {
    let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
    let mut a = item(&mut ca, "a", "ka", "H", 100);
    a.add_tag("t", &mut ca, 100);
    let mut b = item(&mut cb, "b", "kb", "H", 900_000); // clock far ahead
    b.add_tag("u", &mut cb, 900_000);
    let ms = vec![("a".to_string(), a.clone()), ("b".to_string(), b.clone())];
    let (w, _) = plan_edit(&ms, &mut ca, 200, |d, c, n| {
        d.set_name("mine", c, n);
        d.remove_tag("t", c, n);
    });
    assert_eq!(w.len(), 2);
    assert_eq!((w[0].1.file.fk.as_str(), w[1].1.file.fk.as_str()), ("ka", "kb"), "each keeps its file");
    let e = merge_entry(&m(&w)).unwrap();
    assert_eq!(e.name, "mine", "G6: beats what this device saw, even a clock ahead");
    assert_eq!(e.tag_list(), ["u"]);
    // Every member alone shows the edit too.
    assert_eq!(w[1].1.name, "mine");
    assert_eq!(w[1].1.tag_list(), ["u"]);
    // A copy C this device never saw, tagged "t" earlier: the removal,
    // stamped on A and B, is later than C's add, so it covers C as well.
    let mut cc = Clock::new("C");
    let mut c = item(&mut cc, "c", "kc", "H", 150);
    c.add_tag("t", &mut cc, 150);
    let mut late = w.clone();
    late.push(("c".into(), c));
    assert_eq!(merge_entry(&m(&late)).unwrap().tag_list(), ["u"]);
}

#[test]
fn tidy_and_add() {
    let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
    let mut a = item(&mut ca, "a", "ka", "H", 100);
    a.add_tag("cat", &mut ca, 100);
    a.set_trashed(true, &mut ca, 150); // covering, but b is newer
    let mut b = item(&mut cb, "b", "kb", "H", 200);
    b.add_tag("dog", &mut cb, 200);
    let ms = vec![("b".to_string(), b.clone()), ("a".to_string(), a.clone())];
    let e = merge_entry(&m(&ms)).unwrap();
    assert_eq!(e.deleted, 0);
    let t = plan_tidy(&ms, None, &mut ca, 300).unwrap();
    assert_eq!(plan_tidy(&ms, Some("b"), &mut ca, 300).unwrap().keep.0, "b", "the member whose original is here can be the one kept");
    assert_eq!(t.keep.0, "a");
    assert_eq!(t.delete, ids(&["b"]));
    assert_eq!(t.keep.1.tag_list(), ["cat", "dog"]);
    assert_eq!(t.keep.1.deleted, 0, "the kept record shows what the entry showed");
    assert_eq!(t.keep.1.file.fk, "ka");
    // Adding the same file again, into folder F, with a tag: applied to the entry.
    let (w, ch) = plan_edit(&[t.keep.clone()], &mut ca, 400, |d, c, n| apply_add(d, &ids(&["F"]), &ids(&["new"]), "", c, n));
    assert!(ch);
    assert_eq!(w[0].1.folder_list(), ["F"]);
    assert!(w[0].1.tag_list().contains(&"new".to_string()));
}

// ---------------------------------------------------------------- whole views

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

#[test]
fn locked_folders_are_never_merged_with_outside() {
    let mut c = Clock::new("A");
    let mut r = Replica::new("L", "A");
    let mut f = FolderDoc::new("L", None, &mut c, 1);
    f.set_lock(Some("e1"), &mut c, 2);
    let vault = VaultDoc { folder: "L".into(), ..Default::default() };
    let mut inside = item(&mut c, "in", "k1", "H", 3);
    inside.add_folder("L", &mut c, 3);
    let out1 = item(&mut c, "out1", "k2", "H", 4);
    let out2 = item(&mut c, "out2", "k3", "H", 5);
    r.commit(&[put("e1", crate::store::VAULT, None, &vault), put("L", "f", None, &f), put("x1", "i", Some("e1"), &inside), put("x2", "i", None, &out1), put("x3", "i", None, &out2)]).unwrap();
    let none = BTreeSet::new();
    let all: BTreeSet<String> = ["e1".to_string()].into();
    let v0 = crate::merge::view(&r, &none, opener(&none));
    let v1 = crate::merge::view(&r, &all, opener(&all));
    // G7: inside and outside stay apart; the outside entry is the same with or without the key.
    assert_eq!(v1.entries().count(), 2);
    assert_eq!(v0.entries().count(), 1);
    assert_eq!(v1.entry("x2"), v0.entry("x2"), "a device without the key sees nothing different");
    assert_eq!(v1.entry("x2").unwrap().members, ids(&["x2", "x3"]));
    assert!(v1.entry("x1").unwrap().members.is_empty());
    // G2, G3.
    check_entries(&v1);
    check_entries(&v0);
    assert_eq!(v1.find(None, "H"), Some("x2"));
    assert_eq!(v1.find(Some("L"), "H"), Some("x1"));
    assert_eq!(v1.find(None, "other"), None);
}

/// G2 and G3 on one view.
pub(crate) fn check_entries(v: &View) {
    let mut keys = BTreeSet::new();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for e in v.entries() {
        if let Some(k) = group_key(e) {
            assert!(keys.insert(k.clone()), "G2: two entries with key {k:?}");
        }
        let ms = if e.members.is_empty() { vec![e.id.clone()] } else { e.members.clone() };
        for x in ms {
            assert!(seen.insert(x.clone(), e.id.clone()).is_none(), "G3: {x} in two entries");
        }
    }
    let shown: BTreeSet<&String> = v.items.keys().collect();
    assert_eq!(seen.keys().collect::<BTreeSet<_>>(), shown, "G3: every shown record in exactly one entry");
}

#[test]
fn merger_follows_a_new_representative() {
    let mut c = Clock::new("A");
    let mut r = Replica::new("L", "A");
    let none = BTreeSet::new();
    let mut mg = Merger::new();
    r.commit(&[put("n", "i", None, &item(&mut c, "n", "k0", "H", 1))]).unwrap();
    mg.update(&r, None, &none, opener(&none));
    // A single entry joined by a smaller copy: "n is now shown as m".
    r.commit(&[put("m", "i", None, &item(&mut c, "m", "k1", "H", 1)), put("z", "i", None, &item(&mut c, "z", "k2", "H", 2))]).unwrap();
    let ch = mg.update(&r, Some(&mut ["m", "z"].into_iter()), &none, opener(&none));
    assert_eq!(ch.replaced.get("n").map(String::as_str), Some("m"));
    assert_eq!(mg.view().entry("m").unwrap().members, ids(&["m", "n", "z"]));
    // A smaller id with the same content arrives: it represents the entry now.
    r.commit(&[put("a", "i", None, &item(&mut c, "a", "k3", "H", 3))]).unwrap();
    let ch = mg.update(&r, Some(&mut ["a"].into_iter()), &none, opener(&none));
    assert_eq!(ch.replaced.get("m").map(String::as_str), Some("a"));
    assert!(ch.entries.contains("m") && ch.entries.contains("a"));
    assert_eq!(*mg.view(), crate::merge::view(&r, &none, opener(&none)));
    assert_eq!(mg.find(None, "H"), Some("a"));
    // The representative is deleted: the next one takes over.
    r.commit(&[Op::Delete { id: "a".into() }]).unwrap();
    let ch = mg.update(&r, Some(&mut ["a"].into_iter()), &none, opener(&none));
    assert_eq!(ch.replaced.get("a").map(String::as_str), Some("m"));
    assert_eq!(*mg.view(), crate::merge::view(&r, &none, opener(&none)));
    // Down to one: a plain entry again.
    r.commit(&[Op::Delete { id: "z".into() }, Op::Delete { id: "n".into() }]).unwrap();
    let ch = mg.update(&r, Some(&mut ["z", "n"].into_iter()), &none, opener(&none));
    assert!(mg.view().groups.is_empty() && mg.view().entry("m").is_some());
    assert!(ch.entries.contains("m"));
    assert_eq!(*mg.view(), crate::merge::view(&r, &none, opener(&none)));
}

#[test]
fn content_hash_is_sha256_base64() {
    assert_eq!(content_hash(b"abc"), "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");
    assert_eq!(content_hash(b""), "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=");
}
