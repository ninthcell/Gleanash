//! The API through `call`, as JavaScript uses it ("seal" here = a readable
//! stand-in; the real sealing is Web Crypto's, tested in web/tests).

use super::call;
use serde_json::{json, Value};

fn c(op: &str, a: Value) -> Value {
    let r: Value = serde_json::from_str(&call(op, &a.to_string())).unwrap();
    assert!(r.get("err").is_none(), "{op}: {r}");
    r["ok"].clone()
}
fn e(op: &str, a: Value) -> String {
    let r: Value = serde_json::from_str(&call(op, &a.to_string())).unwrap();
    r["err"].as_str().unwrap_or("").to_string()
}

/// "Decrypt" everything pending: sealed text is "<key>|<json>".
fn open_all(h: u64, keys: &[&str]) {
    let p = c("open.pending", json!({"h": h, "keys": keys}));
    let items: Vec<Value> = p
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            let v = x["v"].as_str().unwrap();
            let want = x["k"].as_str().unwrap_or("DK");
            let plain = v.split_once('|').filter(|(k, _)| *k == want).map(|(_, p)| p.to_string());
            json!({"dot": x["dot"], "plain": plain})
        })
        .collect();
    c("open.provide", json!({"h": h, "items": items}));
}

/// Seal and commit the ops an edit helper returned.
fn commit(h: u64, ops: &Value) -> Value {
    let mut list = vec![];
    let mut expect = serde_json::Map::new();
    for o in ops.as_array().unwrap() {
        let id = o["id"].as_str().unwrap();
        expect.insert(id.into(), o["base"].clone());
        if o["delete"] == json!(true) {
            list.push(json!({"t": "delete", "id": id}));
        } else {
            let key = o["key"].as_str();
            let v = format!("{}|{}", key.unwrap_or("DK"), o["doc"].as_str().unwrap());
            let mut op = json!({"t": "put", "id": id, "kind": o["kind"], "v": v});
            if let Some(k) = key {
                op["k"] = json!(k);
            }
            list.push(op);
        }
    }
    c("replica.commit", json!({"h": h, "ops": list, "expect": expect}))
}

#[test]
fn whole_flow_through_the_abi() {
    assert_eq!(c("version", json!(null))["api"], json!(1));
    let h = c("replica.new", json!({"lib": "L", "device": "devA"}))["h"].as_u64().unwrap();
    let k = c("clock.new", json!({"device": "devA"}))["h"].as_u64().unwrap();
    c("replica.set_gated", json!({"h": h, "on": true}));
    // library record
    let m = c("merge.edit_meta", json!({"h": h, "clock": k, "now": 1000, "id": "library", "kind": "n", "set": {"name": "Lib"}}));
    commit(h, &json!([m]));
    // a folder and two items
    let f = c("merge.edit_folders", json!({"h": h, "clock": k, "now": 1001, "actions": [{"a": "create", "id": "F", "name": "Trips"}]}));
    commit(h, &f["ops"]);
    open_all(h, &[]);
    for (id, folders) in [("x", json!(["F"])), ("y", json!([]))] {
        let o = c("merge.new_item", json!({"h": h, "clock": k, "now": 1002, "id": id, "name": id, "file": {"ext": "jpg", "fk": "fk", "has_thumb": true, "added": 5}, "folders": folders, "tags": ["a"]}));
        assert!(o["key"].is_null());
        commit(h, &json!([o]));
    }
    // nothing leaves before the durable mark
    assert_eq!(e("replica.delta_for", json!({"h": h, "v": {}})), "NotDurable");
    let info = c("replica.info", json!({"h": h}));
    assert_eq!(info["counter"], json!(4));
    assert!(c("replica.hello", json!({"h": h}))["v"].get("devA").is_none());
    c("replica.mark_durable", json!({"h": h, "n": 4}));
    assert_eq!(c("replica.hello", json!({"h": h}))["v"]["devA"], json!(4));

    open_all(h, &[]);
    let v = c("merge.view", json!({"h": h}));
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
    assert_eq!(v["meta"]["library"]["name"], json!("Lib"));
    assert_eq!(v["unopened"], json!(0));

    // edit: rename + tags (whole list) + star, then a precondition failure
    let ed = c("merge.edit_items", json!({"h": h, "clock": k, "now": 2000, "ids": ["x"], "patch": {"name": "renamed", "tags": ["b"], "star": 4}}));
    let stale = ed["ops"].clone();
    commit(h, &ed["ops"]);
    let r: Value = serde_json::from_str(&call("replica.commit", &json!({"h": h, "ops": [{"t": "put", "id": "x", "kind": "i", "v": "DK|{}"}], "expect": {"x": stale[0]["base"]}}).to_string())).unwrap();
    assert_eq!(r["err"], json!("Changed"));
    // edits need the plaintexts first
    assert_eq!(e("merge.edit_items", json!({"h": h, "clock": k, "now": 2001, "ids": ["x"], "patch": {"star": 1}})), "NeedOpen");
    open_all(h, &[]);
    let v = c("merge.view", json!({"h": h}));
    let x = v["items"].as_array().unwrap().iter().find(|i| i["id"] == json!("x")).unwrap().clone();
    assert_eq!((x["name"].clone(), x["tags"].clone(), x["star"].clone()), (json!("renamed"), json!(["b"]), json!(4)));

    // lock F: vault record + folder + x re-sealed with the new key, in one commit
    let vault = json!({"folder": "F", "salt": "s", "iter": 1, "check": "c", "created": 1});
    let lk = c("merge.edit_folders", json!({"h": h, "clock": k, "now": 3000, "actions": [{"a": "lock", "id": "F", "kid": "K1", "vault": vault}]}));
    let ops = lk["ops"].as_array().unwrap();
    assert!(ops.iter().any(|o| o["kind"] == json!("v") && o["id"] == json!("K1")));
    assert!(ops.iter().any(|o| o["id"] == json!("x") && o["key"] == json!("K1")), "{ops:?}");
    assert!(!ops.iter().any(|o| o["id"] == json!("y")));
    commit(h, &lk["ops"]);
    open_all(h, &[]);
    let v = c("merge.view", json!({"h": h}));
    assert_eq!(v["hidden"], json!(["x"]));
    assert_eq!(v["vaults"]["K1"]["folder"], json!("F"));
    open_all(h, &["K1"]);
    let v = c("merge.view", json!({"h": h, "keys": ["K1"]}));
    assert!(v["hidden"].as_array().unwrap().is_empty());
    assert_eq!(v["items"].as_array().unwrap().iter().find(|i| i["id"] == json!("x")).unwrap()["vault"], json!("F"));
    // forgetting the key drops what it opened
    assert_eq!(c("open.forget", json!({"h": h, "keys": ["K1"]})), json!(1));

    // snapshot / restore keeps everything, and the digest is checked
    let snap = c("replica.snapshot", json!({"h": h}));
    let h2 = c("replica.restore", json!({"snapshot": snap}))["h"].as_u64().unwrap();
    assert_eq!(c("replica.info", json!({"h": h2}))["digest"], c("replica.info", json!({"h": h}))["digest"]);
    let mut bad = snap.clone();
    bad["digest"] = json!("0000000000000000");
    assert_eq!(e("replica.restore", json!({"snapshot": bad})), "Digest");

    // a second device: delta both ways, concurrent edits merge field by field
    let hb = c("replica.new", json!({"lib": "L", "device": "devB"}))["h"].as_u64().unwrap();
    let kb = c("clock.new", json!({"device": "devB"}))["h"].as_u64().unwrap();
    c("replica.mark_durable", json!({"h": h, "n": 100}));
    let d = c("replica.delta_for", json!({"h": h, "v": c("replica.hello", json!({"h": hb}))["v"]}));
    let ap = c("replica.apply_delta", json!({"h": hb, "delta": d}));
    assert_eq!(ap["rotate"], json!(false));
    open_all(hb, &["K1"]);
    open_all(h, &["K1"]);
    let a1 = c("merge.edit_items", json!({"h": h, "clock": k, "now": 4000, "keys": ["K1"], "ids": ["x"], "patch": {"name": "A name"}}));
    commit(h, &a1["ops"]);
    let b1 = c("merge.edit_items", json!({"h": hb, "clock": kb, "now": 4000, "keys": ["K1"], "ids": ["x"], "patch": {"star": 1}}));
    commit(hb, &b1["ops"]);
    c("replica.mark_durable", json!({"h": h, "n": 100}));
    let da = c("replica.delta_for", json!({"h": h, "v": c("replica.hello", json!({"h": hb}))["v"]}));
    let db = c("replica.delta_for", json!({"h": hb, "v": c("replica.hello", json!({"h": h}))["v"]}));
    c("replica.apply_delta", json!({"h": h, "delta": db}));
    c("replica.apply_delta", json!({"h": hb, "delta": da}));
    assert_eq!(c("replica.info", json!({"h": h}))["digest"], c("replica.info", json!({"h": hb}))["digest"]);
    open_all(h, &["K1"]);
    let v = c("merge.view", json!({"h": h, "keys": ["K1"]}));
    let x = v["items"].as_array().unwrap().iter().find(|i| i["id"] == json!("x")).unwrap().clone();
    assert_eq!((x["name"].clone(), x["star"].clone(), x["siblings"].clone()), (json!("A name"), json!(1), json!(2)));

    // rotation is refused while own dots are not durable
    let h3 = c("replica.new", json!({"lib": "L", "device": "devC"}))["h"].as_u64().unwrap();
    c("replica.set_gated", json!({"h": h3, "on": true}));
    c("replica.commit", json!({"h": h3, "ops": [{"t": "put", "id": "q", "kind": "i", "v": "DK|{}"}]}));
    assert_eq!(e("replica.rotate", json!({"h": h3, "device": "devC2"})), "NotDurable");
    c("replica.mark_durable", json!({"h": h3, "n": 1}));
    assert_eq!(c("replica.rotate", json!({"h": h3, "device": "devC2"}))["counter"], json!(0));

    for x in [h, h2, hb, h3, k, kb] {
        assert_eq!(c("obj.free", json!({"h": x})), json!(true));
    }
    assert_eq!(e("replica.info", json!({"h": h})), "NoHandle");
    assert_eq!(e("nope.op", json!({})), "UnknownOp");
    assert_eq!(e("replica.new", json!({"lib": 5})), "BadArgs");
}

#[test]
fn a_preview_goes_to_the_record_that_shows_the_file() {
    // Two records of one entry (equal content): a merged entry. Its file group
    // is the later write's, and a video's frame goes to the record that owns
    // that group (sealed with that record's own key), never to the others.
    let h = c("replica.new", json!({"lib": "L", "device": "d"}))["h"].as_u64().unwrap();
    let k = c("clock.new", json!({"device": "d"}))["h"].as_u64().unwrap();
    for (id, fk, now) in [("a", "fk-a", 1000), ("b", "fk-b", 1001)] {
        let o = c("merge.new_item", json!({"h": h, "clock": k, "now": now, "id": id, "name": id,
            "file": {"ext": "mp4", "mime": "video/mp4", "fk": fk, "ch": "same", "added": now}}));
        commit(h, &json!([o]));
        open_all(h, &[]);
    }
    let v = c("merge.view", json!({"h": h}));
    let items = v["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "equal content is one entry: {v}");
    assert_eq!(items[0]["id"], json!("a"));
    assert_eq!(items[0]["members"], json!(["a", "b"]));
    assert_eq!(items[0]["file"]["fk"], json!("fk-a"), "an entry shows its representative's file group");
    assert!(items[0]["file"].get("has_thumb").is_none(), "no preview yet (a zero field is left out)");
    // A record only takes a preview sealed with its own file key.
    assert_eq!(c("merge.set_preview", json!({"h": h, "clock": k, "now": 2000, "id": "a", "fk": "fk-b", "width": 9, "height": 9}))["ops"], json!([]));
    let o = c("merge.set_preview", json!({"h": h, "clock": k, "now": 2000, "id": "a", "fk": "fk-a", "width": 1280, "height": 720, "palette": [[1, 2, 3]], "palette_w": [100]}));
    assert_eq!(o["ops"].as_array().unwrap().len(), 1);
    commit(h, &o["ops"]);
    open_all(h, &[]);
    let v = c("merge.view", json!({"h": h}));
    let it = &v["items"].as_array().unwrap()[0];
    assert_eq!((it["file"]["has_thumb"].clone(), it["file"]["width"].clone(), it["file"]["height"].clone()), (json!(true), json!(1280), json!(720)));
    assert_eq!(it["file"]["fk"], json!("fk-a"), "the file key never changes");
    assert_eq!((it["file"]["palette"].clone(), it["file"]["palette_w"].clone()), (json!([[1, 2, 3]]), json!([100])));
    // The entry's other record did not claim a preview it does not have.
    assert!(c("merge.doc", json!({"h": h, "id": "b"})).get("has_thumb").is_none());
    // Once there is one, nothing is written again (another device may have a better frame).
    assert_eq!(c("merge.set_preview", json!({"h": h, "clock": k, "now": 3000, "id": "a", "fk": "fk-a", "width": 1, "height": 1}))["ops"], json!([]));
    // A record that is gone: nothing to write, no error.
    assert_eq!(c("merge.set_preview", json!({"h": h, "clock": k, "now": 3000, "id": "zz", "fk": "fk", "width": 1, "height": 1}))["ops"], json!([]));
    for x in [h, k] {
        assert_eq!(c("obj.free", json!({"h": x})), json!(true));
    }
}

#[test]
fn folder_actions_follow_the_desktop() {
    let h = c("replica.new", json!({"lib": "L", "device": "d"}))["h"].as_u64().unwrap();
    let k = c("clock.new", json!({"device": "d"}))["h"].as_u64().unwrap();
    let f = c("merge.edit_folders", json!({"h": h, "clock": k, "now": 1, "actions": [
        {"a": "create", "id": "A", "name": "A"}, {"a": "create", "id": "B", "name": "B", "parent": "A"}, {"a": "create", "id": "C", "name": "C", "parent": "B"}]}));
    commit(h, &f["ops"]);
    open_all(h, &[]);
    assert_eq!(e("merge.edit_folders", json!({"h": h, "clock": k, "now": 2, "actions": [{"a": "update", "id": "A", "parent": "C"}]})), "Cycle");
    // delete B: C moves up to A
    let d = c("merge.edit_folders", json!({"h": h, "clock": k, "now": 3, "actions": [{"a": "delete", "id": "B"}]}));
    commit(h, &d["ops"]);
    open_all(h, &[]);
    let v = c("merge.view", json!({"h": h}));
    let fs = v["folders"].as_array().unwrap();
    assert_eq!(fs.len(), 2);
    assert_eq!(fs.iter().find(|f| f["id"] == json!("C")).unwrap()["parent"], json!("A"));
    // a locked folder cannot be unlocked or deleted without its key
    let vault = json!({"folder": "A", "salt": "s", "iter": 1, "check": "c", "created": 1});
    commit(h, &c("merge.edit_folders", json!({"h": h, "clock": k, "now": 4, "actions": [{"a": "lock", "id": "A", "kid": "V", "vault": vault}]}))["ops"]);
    open_all(h, &[]);
    assert_eq!(e("merge.edit_folders", json!({"h": h, "clock": k, "now": 5, "actions": [{"a": "unlock", "id": "A"}]})), "FolderLocked");
    assert_eq!(e("merge.edit_folders", json!({"h": h, "clock": k, "now": 5, "actions": [{"a": "delete", "id": "A"}]})), "FolderLocked");
    let u = c("merge.edit_folders", json!({"h": h, "clock": k, "now": 6, "keys": ["V"], "actions": [{"a": "unlock", "id": "A"}]}));
    commit(h, &u["ops"]);
    // vault records are write-once (core rule, through the ABI)
    assert_eq!(e("replica.commit", json!({"h": h, "ops": [{"t": "delete", "id": "V"}]})), "Immutable");
    // pure helpers
    assert_eq!(c("merge.access", json!({"vers": [{"dot": ["a", 1], "v": "", "k": null}], "key": "V", "keys": []}))["access"], json!("hidden"));
    assert_eq!(c("hlc.ms_of", json!({"s": "0000000000a0001dev"})), json!(10));
}

#[test]
fn boards_through_the_abi() {
    // `merge.board_new` / `board_edit` / `board_get` (core's `board`, as the desktop's session).
    let h = c("replica.new", json!({"lib": "L", "device": "d"}))["h"].as_u64().unwrap();
    let k = c("clock.new", json!({"device": "d"}))["h"].as_u64().unwrap();
    let f = c("merge.edit_folders", json!({"h": h, "clock": k, "now": 1, "actions": [{"a": "create", "id": "F", "name": "F"}]}));
    commit(h, &f["ops"]);
    open_all(h, &[]);
    let o = c("merge.new_item", json!({"h": h, "clock": k, "now": 10, "id": "p", "name": "pose", "file": {"ext": "jpg", "mime": "image/jpeg", "size": 5, "width": 400, "height": 300, "fk": "kp", "ch": "HP", "added": 10}}));
    commit(h, &json!([o]));
    open_all(h, &[]);
    c("merge.changes", json!({"h": h, "keys": []}));
    let new = |id: &str, items: Value| json!({"h": h, "clock": k, "now": 20, "id": id, "fk": "kb", "name": "Poses", "folder": "F", "items": items});
    assert_eq!(e("merge.board_new", new("b", json!(["zz"]))), "NoSource");
    assert_eq!(e("merge.board_new", new("p", json!([]))), "Exists");
    let r = c("merge.board_new", new("b", json!(["p"])));
    assert_eq!((r["id"].clone(), r["ops"].as_array().unwrap().len()), (json!("b"), 1));
    commit(h, &r["ops"]);
    open_all(h, &[]);
    let v = c("merge.changes", json!({"h": h, "keys": []}));
    let it = v["items"].as_array().unwrap().iter().find(|i| i["id"] == json!("b")).unwrap().clone();
    assert_eq!((it["file"]["board"].clone(), it["file"]["mime"].clone(), it["folders"].clone()), (json!({"v": 1}), json!("application/x-gleanash-board"), json!(["F"])), "{it}");
    assert_eq!((it["board"]["n"].clone(), it["board"]["bbox"].clone()), (json!(1), json!([0, 0, 3000, 2250])));
    let edit = |put: Value, del: Value| json!({"h": h, "clock": k, "now": 30, "keys": [], "id": "b", "put": put, "del": del});
    assert_eq!(e("merge.board_edit", edit(json!({"e": {"t": "img", "src": "b", "w": 100, "z": "a1"}}), json!([]))), "BoardInBoard");
    assert_eq!(e("merge.board_edit", edit(json!({"e": {"t": "img", "src": "p", "w": 0, "z": "a1"}}), json!([]))), "BoardElement");
    let w = c("merge.board_edit", edit(json!({"t1": {"t": "txt", "text": "hi", "w": 3000, "size": 320, "z": "a1"}}), json!([])));
    commit(h, &w["ops"]);
    open_all(h, &[]);
    c("merge.changes", json!({"h": h, "keys": []}));
    let got = c("merge.board_get", json!({"h": h, "keys": [], "id": "b"}));
    assert_eq!((got["used"].clone(), got["elements"]["t1"]["text"].clone(), got["refs"].as_object().unwrap().len()), (json!(2), json!("hi"), 1), "{got}");
    assert_eq!(c("merge.board_edit", edit(json!({}), json!(["nothing"])))["ops"], json!([]));
    assert_eq!(e("merge.board_get", json!({"h": h, "id": "p"})), "NotBoard");
    assert_eq!(e("merge.board_get", json!({"h": h, "id": "zz"})), "NoBoard");
    // A board gets no synced preview.
    assert_eq!(c("merge.set_preview", json!({"h": h, "clock": k, "now": 40, "id": "b", "fk": "kb", "width": 1, "height": 1}))["ops"], json!([]));
    for x in [h, k] {
        assert_eq!(c("obj.free", json!({"h": x})), json!(true));
    }
}

#[test]
fn a_clip_is_one_record_and_the_same_span_makes_no_second() {
    // `merge.add_clip` (core's `clip::plan`, as the desktop's `Session::add_clip`).
    let h = c("replica.new", json!({"lib": "L", "device": "d"}))["h"].as_u64().unwrap();
    let k = c("clock.new", json!({"device": "d"}))["h"].as_u64().unwrap();
    let f = c("merge.edit_folders", json!({"h": h, "clock": k, "now": 1, "actions": [{"a": "create", "id": "F", "name": "F"}]}));
    commit(h, &f["ops"]);
    open_all(h, &[]);
    let o = c("merge.new_item", json!({"h": h, "clock": k, "now": 10, "id": "v", "name": "dance_ref", "folders": ["F"], "tags": ["pose"],
        "file": {"ext": "mp4", "mime": "video/mp4", "size": 5000, "width": 1920, "height": 1080, "fk": "kv", "has_thumb": true, "ch": "HV", "added": 10}}));
    commit(h, &json!([o]));
    open_all(h, &[]);
    let add = |now: u64, id: &str, src: &str, a: u64, b: u64| json!({"h": h, "clock": k, "now": now, "keys": [], "id": id, "fk": format!("k-{id}"), "src": src, "a": a, "b": b, "preview": {"width": 160, "height": 90, "palette": [[1, 2, 3]], "palette_w": [100]}});
    // The page's view must be current first.
    assert_eq!(e("merge.add_clip", add(20, "c1", "v", 12000, 18400)), "NoSource");
    c("merge.changes", json!({"h": h, "keys": []}));
    // The span is checked (errors have stable names).
    assert_eq!(e("merge.add_clip", add(20, "c1", "v", 5, 5)), "ClipRange");
    assert_eq!(e("merge.add_clip", add(20, "c1", "v", 1000, 1499)), "ClipTooShort");
    assert_eq!(e("merge.add_clip", add(20, "c1", "zz", 1000, 3000)), "NoSource");
    let r = c("merge.add_clip", add(20, "c1", "v", 12000, 18400));
    assert_eq!((r["id"].clone(), r["existed"].clone()), (json!("c1"), json!(false)));
    let ops = r["ops"].as_array().unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!((ops[0]["id"].clone(), ops[0]["kind"].clone(), ops[0]["delete"].clone()), (json!("c1"), json!("i"), json!(null)));
    commit(h, &r["ops"]);
    open_all(h, &[]);
    let v = c("merge.changes", json!({"h": h, "keys": []}));
    let it = v["items"].as_array().unwrap().iter().find(|i| i["id"] == json!("c1")).unwrap().clone();
    assert_eq!(it["name"], json!("dance_ref 0:12–0:18"));
    assert_eq!(it["tags"], json!(["pose"]));
    assert_eq!(it["folders"], json!(["F"]));
    let file = &it["file"];
    assert_eq!(file["clip"], json!({"src": "v", "sch": "HV", "a": 12000, "b": 18400}), "a clip is `file.clip`: {it}");
    assert_eq!((file["fk"].clone(), file["has_thumb"].clone(), file["width"].clone(), file["mime"].clone()), (json!("k-c1"), json!(true), json!(1920), json!("video/mp4")));
    assert!(file.get("size").is_none(), "no file of its own");
    assert_eq!(file["palette_w"], json!([100]));
    // The same span of the same video again: no new record, the entry that is there.
    let again = c("merge.add_clip", add(30, "c2", "v", 12000, 18400));
    assert_eq!((again["id"].clone(), again["existed"].clone(), again["ops"].clone()), (json!("c1"), json!(true), json!([])));
    // A clip of the clip is a clip of the video, and the span must lie inside the clip.
    assert_eq!(e("merge.add_clip", add(40, "c3", "c1", 11000, 15000)), "ClipOutside");
    let nested = c("merge.add_clip", add(40, "c3", "c1", 13000, 15000));
    assert_eq!(nested["id"], json!("c3"));
    commit(h, &nested["ops"]);
    open_all(h, &[]);
    c("merge.changes", json!({"h": h, "keys": []}));
    let d = c("merge.doc", json!({"h": h, "id": "c3"}));
    assert_eq!(d["clip"], json!({"src": "v", "sch": "HV", "a": 13000, "b": 15000}), "flat: it names the video, not c1");
    assert_eq!(d["name"], json!("dance_ref 0:13–0:15"));
    // In the trash, the same span puts it back (as any add of known content).
    let t = c("merge.edit_items", json!({"h": h, "clock": k, "now": 50, "keys": [], "ids": ["c3"], "patch": {"trash": true}}));
    commit(h, &t["ops"]);
    open_all(h, &[]);
    c("merge.changes", json!({"h": h, "keys": []}));
    let back = c("merge.add_clip", add(60, "c4", "v", 13000, 15000));
    assert_eq!((back["id"].clone(), back["existed"].clone()), (json!("c3"), json!(true)));
    commit(h, &back["ops"]);
    open_all(h, &[]);
    assert_eq!(c("merge.doc", json!({"h": h, "id": "c3"}))["deleted"], json!(null), "out of the trash");
    for x in [h, k] {
        assert_eq!(c("obj.free", json!({"h": x})), json!(true));
    }
}

#[test]
fn taken_probe_vectors() {
    // The same fixture core/tests/taken.rs runs natively, through the wasm
    // calling convention: the prefix plus each `need` read, replayed on every call.
    let root: Value = serde_json::from_str(include_str!("../../core/tests/fixtures/taken_vectors.json")).unwrap();
    let now = root["now_ms"].as_i64().unwrap();
    let vectors = root["vectors"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for v in vectors {
        let name = v["name"].as_str().unwrap();
        let data = gleanash_core::sha256::b64d(v["b64"].as_str().unwrap()).unwrap();
        let want = if v["expect"].is_null() {
            json!(null)
        } else {
            let mut m = json!({"taken": v["expect"]["taken"]});
            if let Some(off) = v["expect"].get("taken_off").and_then(|x| x.as_i64()) {
                m["taken_off"] = json!(off);
            }
            m
        };
        let offset_min = v.get("offset_min").and_then(|x| x.as_i64()).unwrap_or(0);
        let need_offset_ms = v.get("need_offset_ms").and_then(|x| x.as_i64());
        let prefix_len = data.len().min(64 << 10);
        let b64 = gleanash_core::sha256::b64e(&data[..prefix_len]);
        let mut reads: Vec<Value> = vec![];
        let mut bytes_read = prefix_len as u64;
        let mut asked_offset = None;
        let mut steps = 0;
        let got = loop {
            steps += 1;
            assert!(steps <= 64, "{name}: too many steps");
            let mut a = json!({"len": data.len(), "now": now, "b64": b64, "reads": reads});
            if asked_offset.is_some() {
                a["offset"] = json!(offset_min);
            }
            let r = c("taken.probe", a);
            if let Some(need) = r.get("need") {
                assert!(reads.len() + 1 < 16, "{name}: over 16 reads");
                let off = need["offset"].as_u64().unwrap();
                let len = need["len"].as_u64().unwrap();
                bytes_read += len;
                assert!(bytes_read <= 1 << 20, "{name}: over 1 MiB");
                let start = off as usize;
                let end = start + len as usize;
                assert!(end <= data.len(), "{name}: asked past the file");
                reads.push(json!({"offset": off, "b64": gleanash_core::sha256::b64e(&data[start..end])}));
            } else if let Some(ms) = r.get("need_offset") {
                asked_offset = Some(ms.as_i64().unwrap());
            } else {
                break r["done"].clone();
            }
        };
        assert_eq!(got, want, "{name}");
        assert_eq!(asked_offset, need_offset_ms, "{name}: NeedOffset instant");
    }
    assert_eq!(
        e("taken.probe", json!({"len": 1, "now": now, "b64": "not base64!"})),
        "Base64",
        "bad base64 refused"
    );
}
