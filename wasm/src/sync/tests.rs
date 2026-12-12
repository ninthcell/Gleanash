//! `sync.*` natively, as JavaScript drives it (web/js/1c-sync.js), and the
//! message reader against serde's own reading of `Msg`.

use super::{wire_in, WebHost};
use gleanash_sync::Host;
use std::collections::BTreeMap;
use crate::{call, gl_alloc, gl_free};
use gleanash_core::wire::{BlobKind, Msg, Role};
use gleanash_core::{Delta, Dot, ListEntry, Listing, Record, VClock, Version};

fn dot(dev: &str, n: u64) -> Dot {
    Dot { dev: dev.into(), n }
}
use serde_json::{json, Value};

fn c(op: &str, a: Value) -> Value {
    let r: Value = serde_json::from_str(&call(op, &a.to_string())).unwrap();
    assert!(r.get("err").is_none(), "{op}: {r}");
    r["ok"].clone()
}

fn v(pairs: &[(&str, u64)]) -> VClock {
    let mut x = VClock::new();
    for (d, n) in pairs {
        x.0.insert(d.to_string(), *n);
    }
    x
}

#[test]
fn message_reader_matches_serde() {
    let rec = Record { id: "i1".into(), kind: "i".into(), vers: vec![Version { dot: dot("a", 1), v: "sealed".into(), k: Some("kid".into()), e: 0, ef: String::new() }], tombs: vec![] };
    let d = Delta { records: vec![rec.clone()], for_v: v(&[("a", 1)]), vs: v(&[("a", 2), ("b", 3)]) };
    let l = Listing { entries: vec![], vs: v(&[("a", 2)]), hs: v(&[("b", 1)]) };
    let mut msgs = vec![
        Msg::Hello { lib: "L".into(), device: "a".into(), v: v(&[("a", 4)]), h: v(&[]), digest: "00ff".into(), role: Role::Archive, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false },
        Msg::Hello { lib: "L".into(), device: "a".into(), v: v(&[]), h: v(&[]), digest: String::new(), role: Role::Cache, proto: 1, epoch: gleanash_core::member::EpochId { n: 2, id: "e2".into() }, linger: true, chain: vec![gleanash_core::member::Card { sign: "S".into(), rk: "E".into(), cert: Default::default() }], range: false, heard: false },
        Msg::Docs { cards: vec![], rekeys: vec![gleanash_core::member::RekeyRef { v: 3, lib: "L".into(), to: 1, issuer: "i".into(), members: vec![vec!["h1".into(), "h2".into()]], ..Default::default() }], admits: vec![] },
        Msg::Docs { cards: vec![gleanash_core::member::Card { sign: "S".into(), rk: "E".into(), cert: Default::default() }], rekeys: vec![], admits: vec![gleanash_core::member::AdmitRef { v: 4, lib: "L".into(), member: vec!["h1".into()], ..Default::default() }] },
        Msg::Ack { v: v(&[("x", 9)]), digest: "ab".into(), hold: 0 },
        Msg::Ack { v: v(&[("x", 9)]), digest: "ab".into(), hold: 20_000 },
        Msg::FullReq {},
        Msg::FullWant { dots: vec![dot("a", 1), dot("b", 7)] },
        Msg::FullData { records: vec![rec.clone()], last: true },
        Msg::FullGone { dots: vec![dot("a", 2)] },
        Msg::BlobWant { id: "i1".into(), kind: BlobKind::Original, offset: 65536, user: true },
        Msg::BlobWant { id: "i1".into(), kind: BlobKind::Thumb, offset: 0, user: false },
        Msg::BlobStart { id: "i1".into(), kind: BlobKind::Thumb, stream: 3, offset: 0, total: 1234 },
        Msg::BlobNone { id: "i1".into(), kind: BlobKind::Original, reason: "tunnel".into() },
        Msg::BlobRange { id: "i1".into(), kind: BlobKind::Original, offset: 33, len: 2_097_152 },
        Msg::BlobRangeNone { id: "i1".into(), kind: BlobKind::Original, offset: 33, reason: "tunnel".into() },
        Msg::Hello { lib: "L".into(), device: "a".into(), v: v(&[]), h: v(&[]), digest: String::new(), role: Role::Archive, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: true, heard: false },
        Msg::Hello { lib: "L".into(), device: "a".into(), v: v(&[]), h: v(&[]), digest: String::new(), role: Role::Cache, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: true, heard: true },
        Msg::BlobOffer { ids: vec!["i1".into(), "i2".into()] },
        Msg::WhoHas { ids: vec!["i1".into(), "i2".into()] },
        Msg::WhoHas { ids: vec![] },
        Msg::HeldBy { acks: vec![gleanash_core::wire::HeldAck { id: "i1".into(), who: "m:ab12".into(), fk: "0123abcd".into() }, gleanash_core::wire::HeldAck { id: "i2".into(), who: "d:pc".into(), fk: "ff".into() }], v: v(&[("pc", 7)]), epoch: Default::default() },
        Msg::HeldBy { acks: vec![], v: v(&[]), epoch: gleanash_core::member::EpochId { n: 2, id: "e2".into() } },
        Msg::BlobHave { id: "i2".into(), kind: BlobKind::Original, verified: false, fk: String::new() },
        Msg::BlobHave { id: "i2".into(), kind: BlobKind::Original, verified: true, fk: "0123abcd".into() },
        Msg::FetchUrl { req: 5, url: "https://e.x/p.jpg".into(), id: "i3".into() },
        Msg::FetchUrlDone { req: 5, error: None },
        Msg::FetchUrlDone { req: 6, error: Some("404".into()) },
    ];
    msgs.extend(gleanash_core::wire::delta_messages(&d, 10));
    let mut l = l;
    l.entries.push(ListEntry { id: "i1".into(), kind: "i".into(), vers: vec![dot("a", 1)], tombs: vec![dot("b", 2)] });
    msgs.extend(gleanash_core::wire::listing_messages(&l, 10));
    for m in msgs {
        let text = serde_json::to_string(&m).unwrap();
        let t = serde_json::from_str::<Value>(&text).unwrap()["t"].as_str().unwrap().to_string();
        let mine = wire_in::msg(&t, &text).unwrap_or_else(|e| panic!("{t}: {}", e.msg));
        assert_eq!(mine, m, "{t}");
        assert_eq!(serde_json::from_str::<Msg>(&text).unwrap(), mine, "{t}");
    }
}

/// Bytes into module memory as the loader does (gl_alloc + copy).
fn bytes_in(b: &[u8]) -> (usize, usize) {
    let p = gl_alloc(b.len());
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len()) };
    (p as usize, b.len())
}
/// Bytes out of an action, then freed (gl_free).
fn bytes_out(a: &Value) -> Vec<u8> {
    let (p, n) = (a["ptr"].as_u64().unwrap() as usize, a["len"].as_u64().unwrap() as usize);
    if p == 0 {
        return vec![];
    }
    let v = unsafe { std::slice::from_raw_parts(p as *const u8, n) }.to_vec();
    unsafe { gl_free(p as *mut u8, n) };
    v
}

struct Dev {
    lib: u64,
    s: u64,
    journal: Vec<Value>,
    blobs: std::collections::BTreeMap<String, Vec<u8>>,
    part: Vec<u8>,
}

fn feed(d: &mut Dev, now: u64, input: Value, msg: Option<&Value>) -> Vec<Value> {
    let head = json!({"s": d.s, "lib": d.lib, "now": now, "in": input, "ids": ["fresh1", "fresh2"]});
    let args = format!("{}\n{}", head, msg.map(|m| m.to_string()).unwrap_or_default());
    let r: Value = serde_json::from_str(&call("sync.feed", &args)).unwrap();
    assert!(r.get("err").is_none(), "{r}");
    let r = &r["ok"];
    d.journal.extend(r["journal"].as_array().unwrap().iter().cloned());
    r["acts"].as_array().unwrap().clone()
}

/// Two engines, one `archive`: hello, a delta applied and returned as a
/// journal unit, a blob offered by the cache, served as raw bytes, written in order,
/// finished; then the archive's ack makes the original evictable on the cache.
#[test]
fn two_engines_sync_records_and_a_blob() {
    let mk = |dev: &str, role: &str| {
        let lib = c("replica.new", json!({"lib": "L", "device": dev}))["h"].as_u64().unwrap();
        c("replica.set_gated", json!({"h": lib, "on": true}));
        let s = c("sync.new", json!({"lib": lib, "cfg": {"role": role, "chunk": 1000}}))["s"].as_u64().unwrap();
        Dev { lib, s, journal: vec![], blobs: Default::default(), part: vec![] }
    };
    let mut a = mk("devA", "cache");
    let mut b = mk("devB", "archive");
    // A local item with an original on the cache.
    let r = c("replica.commit", json!({"h": a.lib, "ops": [{"t": "put", "id": "item1", "kind": "i", "v": "sealed"}]}));
    c("replica.mark_durable", json!({"h": a.lib, "n": r["counter"]}));
    let orig: Vec<u8> = (0..2500u32).map(|i| (i * 7) as u8).collect();
    a.blobs.insert("item1/original".into(), orig.clone());
    c("sync.blobs", json!({"s": a.s, "set": [{"id": "item1", "kind": "original", "len": orig.len()}]}));

    // A tiny transport: queues of (to, input, msg, bytes).
    let mut q: std::collections::VecDeque<(char, Value, Option<Value>, Vec<u8>)> = Default::default();
    let mut now = 1000u64;
    for (me, other) in [('a', "pB"), ('b', "pA")] {
        let dev = if me == 'a' { "devB" } else { "devA" };
        let kind = if me == 'a' { "desktop" } else { "web" };
        q.push_back((me, json!({"in": "peer_up", "peer": other, "device": dev, "kind": kind, "path": "direct"}), None, vec![]));
    }
    for _ in 0..4000 {
        now += 5;
        if q.is_empty() {
            q.push_back(('a', json!({"in": "tick"}), None, vec![]));
            q.push_back(('b', json!({"in": "tick"}), None, vec![]));
        }
        let (to, mut input, msg, bytes) = q.pop_front().unwrap();
        let d = if to == 'a' { &mut a } else { &mut b };
        if !bytes.is_empty() {
            let (p, n) = bytes_in(&bytes);
            input["ptr"] = json!(p);
            input["len"] = json!(n);
        }
        let acts = feed(d, now, input, msg.as_ref());
        let (peer_of_other, other) = if to == 'a' { ("pA", 'b') } else { ("pB", 'a') };
        for act in acts {
            match act["act"].as_str().unwrap() {
                "send" => {
                    q.push_back((other, json!({"in": "message", "peer": peer_of_other, "t": act["msg"]["t"]}), Some(act["msg"].clone()), vec![]));
                }
                "send_blob" => {
                    let data = bytes_out(&act);
                    q.push_back((other, json!({"in": "blob", "peer": peer_of_other, "stream": act["stream"], "offset": act["offset"]}), None, data));
                }
                "read_blob" => {
                    let k = format!("{}/{}", act["id"].as_str().unwrap(), act["kind"].as_str().unwrap());
                    let (off, len) = (act["offset"].as_u64().unwrap() as usize, act["len"].as_u64().unwrap() as usize);
                    let data = d.blobs[&k][off..(off + len).min(d.blobs[&k].len())].to_vec();
                    q.push_front((to, json!({"in": "blob_read", "peer": act["peer"], "stream": act["stream"], "offset": act["offset"]}), None, data));
                }
                "write_blob" => {
                    assert_eq!(act["offset"].as_u64().unwrap() as usize, d.part.len(), "pieces in order");
                    let data = bytes_out(&act);
                    // Every chunk names the sealed length the finished file will have (A1: a host that lets
                    // the part be read while it grows needs it as the file's size).
                    let total = act["total"].as_u64().expect("write_blob carries total") as usize;
                    assert!(total >= d.part.len() + data.len() && total > 0, "total {total} covers the part so far");
                    d.part.extend(data);
                }
                "finish_blob" => {
                    assert_eq!(d.part.len() as u64, act["total"].as_u64().unwrap());
                    let k = format!("{}/{}", act["id"].as_str().unwrap(), act["kind"].as_str().unwrap());
                    d.blobs.insert(k, std::mem::take(&mut d.part));
                    q.push_front((to, json!({"in": "blob_stored", "id": act["id"], "kind": act["kind"], "verdict": "good", "fk": "kitem1"}), None, vec![]));
                }
                "flush" => q.push_front((to, json!({"in": "durable"}), None, vec![])),
                _ => {}
            }
        }
        let st = |d: &Dev| c("sync.status", json!({"s": d.s, "lib": d.lib}));
        if b.blobs.contains_key("item1/original") && st(&a)["local_only"].as_array().unwrap().is_empty() {
            break;
        }
    }
    assert_eq!(b.blobs.get("item1/original"), Some(&orig), "the archive got the original, byte for byte");
    let ia = c("replica.info", json!({"h": a.lib}));
    let ib = c("replica.info", json!({"h": b.lib}));
    assert_eq!(ia["v"], ib["v"]);
    assert_eq!(ia["digest"], ib["digest"]);
    assert!(b.journal.iter().any(|u| u["t"] == "delta"), "the archive journaled the delta it applied");
    assert_eq!(c("sync.may_evict", json!({"s": a.s, "lib": a.lib, "ids": ["item1"], "fks": {"item1": "kitem1"}})), json!(["item1"]), "acknowledged by the archive");
    // Only for that key (A11): the cache's own record names another one, or none readable here.
    assert_eq!(c("sync.may_evict", json!({"s": a.s, "lib": a.lib, "ids": ["item1"], "fks": {"item1": "kother"}})), json!([]));
    assert_eq!(c("sync.may_evict", json!({"s": a.s, "lib": a.lib, "ids": ["item1"]})), json!([]));
    let st = c("sync.status", json!({"s": a.s, "lib": a.lib}));
    assert_eq!(st["peers"][0]["sync"], "in_sync");
    assert_eq!(st["acked"], 1);
    // The archive goes away (N2): its word counts
    // for 7 days after this device last saw it, by this device's clock (`wall`),
    // and not when that clock went back.
    let (t0, day) = (1_800_000_000_000u64, 86_400_000u64);
    let head = json!({"s": a.s, "lib": a.lib, "now": now + 10, "wall": t0, "in": {"in": "peer_down", "peer": "pB"}});
    let r: Value = serde_json::from_str(&call("sync.feed", &format!("{head}\n"))).unwrap();
    assert!(r.get("err").is_none(), "{r}");
    let may = |wall: u64| c("sync.may_evict", json!({"s": a.s, "lib": a.lib, "ids": ["item1"], "fks": {"item1": "kitem1"}, "wall": wall}));
    assert_eq!(may(t0 + 6 * day), json!(["item1"]));
    assert_eq!(may(t0 + 7 * day), json!([]), "not seen for 7 days");
    assert_eq!(may(t0 - 1), json!([]), "a clock that went back");
    let head = json!({"s": a.s, "lib": a.lib, "now": now + 20, "wall": t0 + 8 * day, "in": {"in": "tick"}});
    let r: Value = serde_json::from_str(&call("sync.feed", &format!("{head}\n"))).unwrap();
    assert!(r.get("err").is_none(), "{r}");
    let st = c("sync.status", json!({"s": a.s, "lib": a.lib}));
    assert_eq!(st["archives_unseen"], json!([{"who": "d:devB", "device": "devB", "days": 8}]));
    for d in [&a, &b] {
        assert_eq!(c("sync.free", json!({"s": d.s})), json!(true));
    }
}

#[test]
fn bad_inputs_are_refused_and_bytes_freed() {
    let lib = c("replica.new", json!({"lib": "L", "device": "d"}))["h"].as_u64().unwrap();
    let s = c("sync.new", json!({"lib": lib}))["s"].as_u64().unwrap();
    let (p, n) = bytes_in(&[1, 2, 3]);
    let head = json!({"s": s, "lib": lib, "now": 1, "in": {"in": "nonsense", "ptr": p, "len": n}});
    let r: Value = serde_json::from_str(&call("sync.feed", &format!("{head}\n"))).unwrap();
    assert_eq!(r["err"], "BadArgs");
    let head = json!({"s": s, "lib": lib, "now": 1, "in": {"in": "message", "peer": "p", "t": "no_such"}});
    let r: Value = serde_json::from_str(&call("sync.feed", &format!("{head}\n{{}}"))).unwrap();
    assert_eq!(r["err"], "BadArgs");
    let head = json!({"s": 999, "lib": lib, "now": 1, "in": {"in": "tick"}});
    let r: Value = serde_json::from_str(&call("sync.feed", &format!("{head}\n"))).unwrap();
    assert_eq!(r["err"], "NoHandle");
}

#[test]
fn where_original_is_the_shared_rule() {
    let devices = json!([{"id": "me", "role": "cache"}, {"id": "pc", "role": "archive"}, {"id": "nas", "role": "archive"}, {"id": "tab", "role": "cache"}]);
    assert_eq!(c("sync.where_original", json!({"devices": devices, "me": "me", "online": ["pc"]})), json!(["nas"]));
    assert_eq!(c("sync.where_original", json!({"devices": devices, "me": "me", "online": ["pc", "nas"]})), json!(["tab"]));
    assert_eq!(c("sync.where_original", json!({"devices": devices, "me": "me", "online": ["pc", "nas", "tab"]})), json!([]));
}

/// A range preview through the JSON surface (B'1): `want_range` in, `range_data` (bytes handed over
/// as memory) and `range_failed` out; nothing of it is a download.
#[test]
fn a_range_preview_comes_back_as_range_data_and_failures_as_range_failed() {
    let mk = |dev: &str, role: &str| {
        let lib = c("replica.new", json!({"lib": "L", "device": dev}))["h"].as_u64().unwrap();
        c("replica.set_gated", json!({"h": lib, "on": true}));
        let s = c("sync.new", json!({"lib": lib, "cfg": {"role": role}}))["s"].as_u64().unwrap();
        Dev { lib, s, journal: vec![], blobs: Default::default(), part: vec![] }
    };
    let mut holder = mk("devH", "archive");
    let mut req = mk("devR", "cache");
    let blob: Vec<u8> = (0..300_000u32).map(|i| (i * 13 + (i >> 9)) as u8).collect();
    holder.blobs.insert("vid1/original".into(), blob.clone());
    c("sync.blobs", json!({"s": holder.s, "set": [{"id": "vid1", "kind": "original", "len": blob.len()}]}));

    // No peer: it fails at once.
    let acts = feed(&mut req, 10, json!({"in": "want_range", "id": "vid1", "kind": "original", "offset": 33, "length": 1000}), None);
    assert!(acts.iter().any(|a| a["act"] == "range_failed" && a["reason"] == "offline" && a["offset"] == 33 && a["id"] == "vid1"), "{acts:?}");
    // A bad kind or a missing field is refused as input.
    let head = json!({"s": req.s, "lib": req.lib, "now": 11, "in": {"in": "want_range", "id": "vid1", "kind": "movie", "offset": 0, "length": 1}});
    let r: Value = serde_json::from_str(&call("sync.feed", &format!("{head}\n"))).unwrap();
    assert_eq!(r["err"], "BadArgs");
    let head = json!({"s": req.s, "lib": req.lib, "now": 11, "in": {"in": "want_range", "id": "vid1", "kind": "original", "offset": 0}});
    let r: Value = serde_json::from_str(&call("sync.feed", &format!("{head}\n"))).unwrap();
    assert_eq!(r["err"], "BadArgs");

    let mut q: std::collections::VecDeque<(char, Value, Option<Value>, Vec<u8>)> = Default::default();
    for (me, other, dev) in [('h', "pR", "devR"), ('r', "pH", "devH")] {
        q.push_back((me, json!({"in": "peer_up", "peer": other, "device": dev, "kind": "desktop", "path": "direct"}), None, vec![]));
    }
    let (off, len) = (blob.len() as u64 - 100_000, 100_000u64);
    let mut asked = false;
    let mut quiet = 0;
    let mut got: Vec<u8> = vec![];
    let mut writes = 0;
    let mut now = 100u64;
    for _ in 0..4000 {
        now += 5;
        if q.is_empty() {
            if asked && quiet >= 3 {
                break;
            }
            quiet += 1;
            if quiet == 3 && !asked {
                // Both sides are up and have said hello: now the range.
                asked = true;
                quiet = 0;
                q.push_back(('r', json!({"in": "want_range", "id": "vid1", "kind": "original", "offset": off, "length": len}), None, vec![]));
            } else {
                q.push_back(('h', json!({"in": "tick"}), None, vec![]));
                q.push_back(('r', json!({"in": "tick"}), None, vec![]));
            }
        }
        let (to, mut input, msg, bytes) = q.pop_front().unwrap();
        let d = if to == 'h' { &mut holder } else { &mut req };
        if !bytes.is_empty() {
            let (p, n) = bytes_in(&bytes);
            input["ptr"] = json!(p);
            input["len"] = json!(n);
        }
        let acts = feed(d, now, input, msg.as_ref());
        let (peer_of_other, other) = if to == 'h' { ("pH", 'r') } else { ("pR", 'h') };
        for act in acts {
            match act["act"].as_str().unwrap() {
                "send" => q.push_back((other, json!({"in": "message", "peer": peer_of_other, "t": act["msg"]["t"]}), Some(act["msg"].clone()), vec![])),
                "send_blob" => {
                    let data = bytes_out(&act);
                    q.push_back((other, json!({"in": "blob", "peer": peer_of_other, "stream": act["stream"], "offset": act["offset"]}), None, data));
                }
                "read_blob" => {
                    let (o, l) = (act["offset"].as_u64().unwrap() as usize, act["len"].as_u64().unwrap() as usize);
                    let data = holder.blobs["vid1/original"][o..(o + l).min(blob.len())].to_vec();
                    q.push_front((to, json!({"in": "blob_read", "peer": act["peer"], "stream": act["stream"], "offset": act["offset"]}), None, data));
                }
                "range_data" => {
                    assert_eq!(act["id"], "vid1");
                    assert_eq!(act["total"].as_u64().unwrap(), blob.len() as u64);
                    assert_eq!(act["offset"].as_u64().unwrap() as usize, off as usize + got.len(), "in order");
                    got.extend(bytes_out(&act));
                }
                "write_blob" | "finish_blob" => writes += 1,
                "range_failed" => panic!("{act}"),
                "flush" => q.push_front((to, json!({"in": "durable"}), None, vec![])),
                _ => {}
            }
        }
    }
    assert_eq!(got, &blob[off as usize..], "the range, byte for byte");
    assert_eq!(writes, 0, "not a download");
    // A peer that does not say `range` gets no blob_range: the failure says why.
    let mut old = mk("devO", "archive");
    let acts = feed(&mut old, 1, json!({"in": "peer_up", "peer": "pX", "device": "devX", "kind": "web", "path": "direct"}), None);
    let _ = acts;
    let hello = json!({"t": "hello", "lib": "L", "device": "devX", "v": {}, "h": {}, "digest": "", "role": "archive", "proto": 1});
    feed(&mut old, 2, json!({"in": "message", "peer": "pX", "t": "hello"}), Some(&hello));
    let acts = feed(&mut old, 3, json!({"in": "want_range", "id": "vid1", "kind": "original", "offset": 0, "length": 100}), None);
    assert!(acts.iter().any(|a| a["act"] == "range_failed" && a["reason"] == "no_range"), "{acts:?}");
    assert!(!acts.iter().any(|a| a["act"] == "send" && a["msg"]["t"] == "blob_range"));
    for d in [&holder, &req, &old] {
        assert_eq!(c("sync.free", json!({"s": d.s})), json!(true));
    }
}

/// `focus_original` through the JSON surface: `id` or `null` in, and what the engine
/// does with it: the original looked at gets asked for at once as a user request, the others that
/// were user requests are asked for again as background requests (`user: false`, from what is
/// here); `null` lets go and asks for nothing.
#[test]
fn focus_original_takes_the_other_originals_to_the_background() {
    let lib = c("replica.new", json!({"lib": "L", "device": "devR"}))["h"].as_u64().unwrap();
    c("replica.set_gated", json!({"h": lib, "on": true}));
    let s = c("sync.new", json!({"lib": lib, "cfg": {"role": "cache"}}))["s"].as_u64().unwrap();
    let mut req = Dev { lib, s, journal: vec![], blobs: Default::default(), part: vec![] };
    feed(&mut req, 1, json!({"in": "peer_up", "peer": "pH", "device": "devH", "kind": "desktop", "path": "direct"}), None);
    let hello = json!({"t": "hello", "lib": "L", "device": "devH", "v": {}, "h": {}, "digest": "", "role": "archive", "proto": 1});
    feed(&mut req, 2, json!({"in": "message", "peer": "pH", "t": "hello"}), Some(&hello));
    let wants = |acts: &[Value]| -> Vec<(String, u64, bool)> {
        acts.iter().filter(|a| a["act"] == "send" && a["msg"]["t"] == "blob_want").map(|a| (a["msg"]["id"].as_str().unwrap().to_string(), a["msg"]["offset"].as_u64().unwrap(), a["msg"]["user"].as_bool().unwrap_or(false))).collect()
    };
    // Five user requests: four are asked for (four user slots), the fifth waits.
    let mut first = vec![];
    for (n, id) in ["vid1", "vid2", "vid3", "vid4", "vid5"].iter().enumerate() {
        first.extend(wants(&feed(&mut req, 10 + n as u64, json!({"in": "want_original", "id": id}), None)));
    }
    assert_eq!(first.len(), 4, "{first:?}");
    assert!(first.iter().all(|w| w.2 && w.1 == 0 && w.0 != "vid5"));
    // The fifth is looked at.
    let acts = feed(&mut req, 20, json!({"in": "focus_original", "id": "vid5"}), None);
    let sent = wants(&acts);
    assert!(sent.contains(&("vid5".to_string(), 0, true)), "{sent:?}");
    for id in ["vid1", "vid2", "vid3", "vid4"] {
        assert!(sent.contains(&(id.to_string(), 0, false)), "{id} asked again in the background: {sent:?}");
    }
    assert_eq!(sent.len(), 5);
    // The same focus again changes nothing; letting go asks for nothing.
    assert!(wants(&feed(&mut req, 21, json!({"in": "focus_original", "id": "vid5"}), None)).is_empty());
    assert!(wants(&feed(&mut req, 22, json!({"in": "focus_original", "id": null}), None)).is_empty());
    // `id` left out is the same as null; a bad id lets go as well.
    assert!(wants(&feed(&mut req, 23, json!({"in": "focus_original"}), None)).is_empty());
    assert!(wants(&feed(&mut req, 24, json!({"in": "focus_original", "id": "../x"}), None)).is_empty());
    assert_eq!(c("sync.free", json!({"s": req.s})), json!(true));
}

/// `sync.status` carries `local_only_blocked {n, bytes}`: 0 with no archive and by default, the
/// originals over the tunnel limit once an archive is there on the tunnel only, 0 again on a direct path.
#[test]
fn status_carries_the_originals_the_tunnel_cannot_carry() {
    let lib = c("replica.new", json!({"lib": "L", "device": "devP"}))["h"].as_u64().unwrap();
    c("replica.set_gated", json!({"h": lib, "on": true}));
    // A tunnel limit of 1000 bytes: "big1" (2500) is over it, "small1" (500) is not.
    let s = c("sync.new", json!({"lib": lib, "cfg": {"role": "cache", "tunnel_original_limit": 1000, "local_only_ms": 0}}))["s"].as_u64().unwrap();
    let mut d = Dev { lib, s, journal: vec![], blobs: Default::default(), part: vec![] };
    let r = c("replica.commit", json!({"h": lib, "ops": [{"t": "put", "id": "big1", "kind": "i", "v": "sealed"}, {"t": "put", "id": "small1", "kind": "i", "v": "sealed"}]}));
    c("replica.mark_durable", json!({"h": lib, "n": r["counter"]}));
    c("sync.blobs", json!({"s": s, "set": [{"id": "big1", "kind": "original", "len": 2500}, {"id": "small1", "kind": "original", "len": 500}]}));
    feed(&mut d, 1, json!({"in": "changed"}), None);
    let blocked = |d: &Dev| c("sync.status", json!({"s": d.s, "lib": d.lib}))["local_only_blocked"].clone();
    let st = c("sync.status", json!({"s": s, "lib": lib}));
    assert_eq!(st["local_only"], json!(["big1", "small1"]));
    assert_eq!(blocked(&d), json!({"n": 0, "bytes": 0}), "no archive connected: the PC has to be turned on, nothing is blocked");
    let hello = |dev: &str| json!({"t": "hello", "lib": "L", "device": dev, "v": {}, "h": {}, "digest": "", "role": "archive", "proto": 1});
    feed(&mut d, 2, json!({"in": "peer_up", "peer": "pH", "device": "devH", "kind": "desktop", "path": "tunnel"}), None);
    feed(&mut d, 3, json!({"in": "message", "peer": "pH", "t": "hello"}), Some(&hello("devH")));
    assert_eq!(blocked(&d), json!({"n": 1, "bytes": 2500}), "through the tunnel only: the big original waits for a direct path");
    feed(&mut d, 4, json!({"in": "path", "peer": "pH", "path": "direct"}), None);
    assert_eq!(blocked(&d), json!({"n": 0, "bytes": 0}), "a direct path carries it");
    feed(&mut d, 5, json!({"in": "path", "peer": "pH", "path": "tunnel"}), None);
    assert_eq!(blocked(&d), json!({"n": 1, "bytes": 2500}));
    assert_eq!(c("sync.free", json!({"s": s})), json!(true));
}

/// `sync.space {files: true}` stops requesting files only. The records
/// still arrive, an original the user asks for is reported as `blob_no_space` (not requested), and it comes
/// once there is room again. `sync.space` without `files` still pauses the records.
#[test]
fn files_without_room_stop_files_not_records() {
    let mk = |dev: &str, role: &str| {
        let lib = c("replica.new", json!({"lib": "L", "device": dev}))["h"].as_u64().unwrap();
        c("replica.set_gated", json!({"h": lib, "on": true}));
        let s = c("sync.new", json!({"lib": lib, "cfg": {"role": role, "chunk": 1000}}))["s"].as_u64().unwrap();
        Dev { lib, s, journal: vec![], blobs: Default::default(), part: vec![] }
    };
    let mut cache = mk("devA", "cache");
    let mut arch = mk("devB", "archive");
    let r = c("replica.commit", json!({"h": arch.lib, "ops": [{"t": "put", "id": "item1", "kind": "i", "v": "sealed"}]}));
    c("replica.mark_durable", json!({"h": arch.lib, "n": r["counter"]}));
    let orig: Vec<u8> = (0..2500u32).map(|i| (i * 7) as u8).collect();
    arch.blobs.insert("item1/original".into(), orig.clone());
    c("sync.blobs", json!({"s": arch.s, "set": [{"id": "item1", "kind": "original", "len": orig.len()}]}));
    c("sync.space", json!({"s": cache.s, "ok": false, "files": true}));

    let mut q: std::collections::VecDeque<(char, Value, Option<Value>, Vec<u8>)> = Default::default();
    let mut now = 1000u64;
    for (me, other, dev, kind) in [('a', "pB", "devB", "desktop"), ('b', "pA", "devA", "web")] {
        q.push_back((me, json!({"in": "peer_up", "peer": other, "device": dev, "kind": kind, "path": "direct"}), None, vec![]));
    }
    // (the cache's blob_want sent, the cache's no-space notes, the cache's chunks written)
    let (wants, notes, writes) = (std::cell::Cell::new(0), std::cell::Cell::new(0), std::cell::Cell::new(0));
    let run = |cache: &mut Dev, arch: &mut Dev, q: &mut std::collections::VecDeque<(char, Value, Option<Value>, Vec<u8>)>, now: &mut u64, steps: u32| {
        for _ in 0..steps {
            *now += 5;
            if q.is_empty() {
                q.push_back(('a', json!({"in": "tick"}), None, vec![]));
                q.push_back(('b', json!({"in": "tick"}), None, vec![]));
            }
            let (to, mut input, msg, bytes) = q.pop_front().unwrap();
            let d = if to == 'a' { &mut *cache } else { &mut *arch };
            if !bytes.is_empty() {
                let (p, n) = bytes_in(&bytes);
                input["ptr"] = json!(p);
                input["len"] = json!(n);
            }
            let acts = feed(d, *now, input, msg.as_ref());
            let (peer_of_other, other) = if to == 'a' { ("pA", 'b') } else { ("pB", 'a') };
            for act in acts {
                match act["act"].as_str().unwrap() {
                    "send" => {
                        if to == 'a' && act["msg"]["t"] == "blob_want" {
                            wants.set(wants.get() + 1);
                        }
                        q.push_back((other, json!({"in": "message", "peer": peer_of_other, "t": act["msg"]["t"]}), Some(act["msg"].clone()), vec![]));
                    }
                    "send_blob" => {
                        let data = bytes_out(&act);
                        q.push_back((other, json!({"in": "blob", "peer": peer_of_other, "stream": act["stream"], "offset": act["offset"]}), None, data));
                    }
                    "read_blob" => {
                        let k = format!("{}/{}", act["id"].as_str().unwrap(), act["kind"].as_str().unwrap());
                        let (off, len) = (act["offset"].as_u64().unwrap() as usize, act["len"].as_u64().unwrap() as usize);
                        let data = d.blobs[&k][off..(off + len).min(d.blobs[&k].len())].to_vec();
                        q.push_front((to, json!({"in": "blob_read", "peer": act["peer"], "stream": act["stream"], "offset": act["offset"]}), None, data));
                    }
                    "write_blob" => {
                        writes.set(writes.get() + 1);
                        d.part.extend(bytes_out(&act));
                    }
                    "finish_blob" => {
                        let k = format!("{}/{}", act["id"].as_str().unwrap(), act["kind"].as_str().unwrap());
                        d.blobs.insert(k, std::mem::take(&mut d.part));
                        q.push_front((to, json!({"in": "blob_stored", "id": act["id"], "kind": act["kind"], "verdict": "good", "fk": "kitem1"}), None, vec![]));
                    }
                    "flush" => q.push_front((to, json!({"in": "durable"}), None, vec![])),
                    "note" if to == 'a' && act["note"]["note"] == "blob_no_space" => {
                        assert_eq!((act["note"]["id"].as_str(), act["note"]["kind"].as_str()), (Some("item1"), Some("original")));
                        notes.set(notes.get() + 1);
                    }
                    _ => {}
                }
            }
        }
    };
    // Records arrive although files have no room.
    run(&mut cache, &mut arch, &mut q, &mut now, 400);
    assert_eq!(c("replica.info", json!({"h": cache.lib}))["v"], c("replica.info", json!({"h": arch.lib}))["v"], "the cache took the record");
    assert!(cache.journal.iter().any(|u| u["t"] == "delta"), "and journaled it");
    // The user opens the original: not requested, told.
    q.push_back(('a', json!({"in": "want_original", "id": "item1"}), None, vec![]));
    run(&mut cache, &mut arch, &mut q, &mut now, 400);
    assert_eq!((wants.get(), writes.get()), (0, 0), "no file was requested");
    assert!(notes.get() >= 1, "the user is told");
    assert!(!cache.blobs.contains_key("item1/original"));
    // Room again.
    c("sync.space", json!({"s": cache.s, "ok": true, "files": true}));
    run(&mut cache, &mut arch, &mut q, &mut now, 2000);
    assert_eq!(cache.blobs.get("item1/original"), Some(&orig), "with room the original came");
    // The replica without room (not only files) still pauses everything (the "files" flag is not "ok" for it).
    c("sync.space", json!({"s": cache.s, "ok": false}));
    let r = c("replica.commit", json!({"h": arch.lib, "ops": [{"t": "put", "id": "item2", "kind": "i", "v": "sealed2"}]}));
    c("replica.mark_durable", json!({"h": arch.lib, "n": r["counter"]}));
    q.push_back(('b', json!({"in": "changed"}), None, vec![]));
    run(&mut cache, &mut arch, &mut q, &mut now, 600);
    assert_ne!(c("replica.info", json!({"h": cache.lib}))["v"], c("replica.info", json!({"h": arch.lib}))["v"], "no room for the replica: the delta waits");
    c("sync.space", json!({"s": cache.s, "ok": true}));
    run(&mut cache, &mut arch, &mut q, &mut now, 2000);
    assert_eq!(c("replica.info", json!({"h": cache.lib}))["v"], c("replica.info", json!({"h": arch.lib}))["v"], "with room it caught up");
    for d in [&cache, &arch] {
        assert_eq!(c("sync.free", json!({"s": d.s})), json!(true));
    }
}

/// A clip has a preview to fetch and no original, so the engine
/// asks no peer for the original of a clip (and `missing_blobs`, which feeds the back-fill and the
/// "originals missing" count, leaves it out), while the video itself is wanted as before.
#[test]
fn a_clip_has_no_original_to_fetch() {
    let lib = c("replica.new", json!({"lib": "L", "device": "devA"}))["h"].as_u64().unwrap();
    let clock = c("clock.new", json!({"device": "devA"}))["h"].as_u64().unwrap();
    // A record of the page's library with its plaintext opened (what `open.provide` hands over).
    let write = |o: &Value| {
        let id = o["id"].as_str().unwrap();
        let r = c("replica.commit", json!({"h": lib, "ops": [{"t": "put", "id": id, "kind": "i", "v": "sealed"}], "expect": {id: o["base"]}}));
        let items: Vec<Value> = r["dots"].as_array().unwrap().iter().map(|d| json!({"dot": d, "plain": o["doc"]})).collect();
        c("open.provide", json!({"h": lib, "items": items}));
    };
    let video = c("merge.new_item", json!({"h": lib, "clock": clock, "now": 1000, "id": "vid", "name": "video", "file": {"ext": "mp4", "mime": "video/mp4", "size": 99, "fk": "kv", "has_thumb": true, "ch": "HV", "added": 1}}));
    write(&video);
    c("merge.changes", json!({"h": lib, "keys": []}));
    let made = c("merge.add_clip", json!({"h": lib, "clock": clock, "now": 2000, "keys": [], "id": "clp", "fk": "kc", "src": "vid", "a": 1000, "b": 3000, "preview": {"width": 16, "height": 9}}));
    assert_eq!(made["existed"], json!(false));
    write(&made["ops"][0]);
    // Another clip whose picture is not made yet: a key, no preview.
    let bare = c("merge.add_clip", json!({"h": lib, "clock": clock, "now": 2001, "keys": [], "id": "bare", "fk": "kb", "src": "vid", "a": 4000, "b": 9000}));
    write(&bare["ops"][0]);
    c("merge.changes", json!({"h": lib, "keys": []}));
    let blobs = BTreeMap::new();
    let (mut spare, mut journal) = (vec![], vec![]);
    crate::with_lib(lib as u32, |l| {
        let host = WebHost { lib: l, blobs: &blobs, spare: &mut spare, journal: &mut journal, full: false, files_full: false, wall: None, indexed: true };
        let mut orig = host.missing_blobs(BlobKind::Original);
        let mut thumb = host.missing_blobs(BlobKind::Thumb);
        orig.sort();
        thumb.sort();
        assert_eq!(orig, ["vid"], "the video's original is wanted, a clip has none");
        assert_eq!(thumb, ["clp", "vid"], "the clip's preview is wanted; a clip without a picture yet has none to want");
        // Before the page opened the record (locked, not arrived): unknown counts as yes, as for any item.
        Ok(())
    })
    .unwrap();
    // A board has neither an original nor a preview to fetch.
    let board = c("merge.board_new", json!({"h": lib, "clock": clock, "now": 3000, "id": "brd", "fk": "kboard", "name": "b", "items": ["vid"]}));
    write(&board["ops"][0]);
    c("merge.changes", json!({"h": lib, "keys": []}));
    crate::with_lib(lib as u32, |l| {
        let host = WebHost { lib: l, blobs: &blobs, spare: &mut spare, journal: &mut journal, full: false, files_full: false, wall: None, indexed: true };
        for kind in [BlobKind::Original, BlobKind::Thumb] {
            assert!(!host.missing_blobs(kind).contains(&"brd".to_string()), "{kind:?}");
        }
        Ok(())
    })
    .unwrap();
}

/// §13.4 through the JSON surface: an engine over a frozen replica (`sync.new {frozen}`, no library
/// handle) hands the base of its epoch to a follower in that room.
#[test]
fn a_frozen_replica_hands_its_base_out() {
    use gleanash_core::member::{member_id, path_fps, Card, Cert, EpochId, Rekey, Tree};
    use gleanash_core::{epoch_device_id, Replica};
    // Model documents (every check counts as verified): the root opens epoch 1.
    let key = |n: usize| gleanash_core::sha256::b64e(&{
        let mut b = vec![4u8, 1];
        b.resize(n, 1);
        b
    });
    let (sign, rk) = (key(2592), key(1568));
    let me = member_id(&sign).unwrap();
    let g = EpochId::genesis();
    let chain = vec![Card { sign, rk, cert: Cert { by: me.clone(), epoch: g.clone(), at: 1, sig: "s".into() } }];
    let mut base = Replica::new("legacylib0001", "iia");
    base.put("item1", "i", "sealed", None).unwrap();
    let cut = base.vector().clone();
    let mut doc = Rekey::draft("legacylib0001", &g, &me, 2, &cut, &[(me.clone(), chain.clone())].into(), &Default::default());
    doc.wraps.insert(me.clone(), "w".into());
    doc.sig = "s".into();
    let e1 = doc.epoch();
    let docs = json!({"rekeys": [doc], "admits": [], "ok": Tree::checks(std::slice::from_ref(&doc), &[])});
    let fps = path_fps(&[g.clone(), e1.clone()]);
    base.set_epoch(1, fps.clone(), [(0, cut.clone())].into());
    base.rotate(epoch_device_id("iib", 1, &fps[&1])).unwrap();
    let text = base.freeze().unwrap();

    let s = c("sync.new", json!({"frozen": text, "cfg": {"room": e1}}))["s"].as_u64().unwrap();
    let mut h = Dev { lib: 0, s, journal: vec![], blobs: Default::default(), part: vec![] };
    let lib = c("replica.new", json!({"lib": "legacylib0001", "device": epoch_device_id("ff", 1, &fps[&1])}))["h"].as_u64().unwrap();
    c("replica.set_epoch", json!({"h": lib, "epoch": 1, "cuts": {"0": cut}, "fps": fps}));
    let s = c("sync.new", json!({"lib": lib, "cfg": {"room": e1}}))["s"].as_u64().unwrap();
    let mut f = Dev { lib, s, journal: vec![], blobs: Default::default(), part: vec![] };

    // The device that froze it lives elsewhere (epoch 0 here); the follower lives in epoch 1.
    for (d, at) in [(&mut h, &g), (&mut f, &e1)] {
        feed(d, 1, json!({"in": "identity"}), Some(&json!({"member": me, "chain": chain, "epoch": at})));
        feed(d, 1, json!({"in": "docs"}), Some(&docs));
    }
    let mut q: std::collections::VecDeque<(char, Value, Option<Value>)> = Default::default();
    q.push_back(('h', json!({"in": "peer_up", "peer": "f", "device": "ff", "kind": "web", "path": "direct"}), None));
    q.push_back(('f', json!({"in": "peer_up", "peer": "h", "device": "iib", "kind": "web", "path": "direct"}), None));
    let mut now = 1000u64;
    for _ in 0..400 {
        now += 100;
        if q.is_empty() {
            q.push_back(('h', json!({"in": "tick"}), None));
            q.push_back(('f', json!({"in": "tick"}), None));
        }
        let (to, input, msg) = q.pop_front().unwrap();
        let (d, other, from) = if to == 'h' { (&mut h, 'f', "h") } else { (&mut f, 'h', "f") };
        for act in feed(d, now, input, msg.as_ref()) {
            match act["act"].as_str().unwrap() {
                "send" => q.push_back((other, json!({"in": "message", "peer": from, "t": act["msg"]["t"]}), Some(act["msg"].clone()))),
                "flush" => q.push_front((to, json!({"in": "durable"}), None)),
                _ => {}
            }
        }
        if !f.journal.is_empty() {
            break;
        }
    }
    assert_eq!(c("replica.info", json!({"h": f.lib}))["v"], json!(base.vector()), "the follower holds the base");
    assert_eq!(c("sync.status", json!({"s": h.s, "lib": 0}))["linger"], json!(false), "serving");
    assert!(h.journal.is_empty(), "nothing is written there");
}
