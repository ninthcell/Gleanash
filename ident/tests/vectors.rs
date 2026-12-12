//! Fixed vectors of the §13 formats, format v4 (identities, certificates,
//! rekey signature input and wraps, forward links, key ring bundles), shared
//! with the browser: web/tests/parity.mjs asserts the same file with
//! core.wasm. Regenerate (only when a format changes on purpose):
//!   GLEANASH_WRITE_VECTORS=1 cargo test -p gleanash-ident --test vectors

use gleanash_core::member::{self, cert_input, Card, Cert, Chain, EpochId, Rekey, Tree};
use gleanash_core::sha256::{b64d, b64e, hex, sha256};
use gleanash_core::VClock;
use gleanash_ident::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Fixed bytes from a tag (SHA-256 counter blocks).
fn bytes(tag: &str, n: usize) -> Vec<u8> {
    (0u8..).flat_map(|i| sha256(format!("gleanash test {tag} {i}").as_bytes())).take(n).collect()
}

fn ident(tag: &str) -> (Identity, Vec<u8>) {
    let b = bytes(tag, IDENTITY_LEN);
    (Identity::from_bytes(&b).expect("the right length"), b)
}

fn lib() -> String {
    member::bound_lib_id(&ident("A").0.sign_public()).unwrap()
}

fn card(lib: &str, who: &Identity, by: &Identity, epoch: &EpochId, at: u64, rnd: &str) -> Card {
    let (sign, rk) = (who.sign_public(), who.rk_public());
    let by_id = by.member_id();
    let sig = by.sign_with(&cert_input(lib, &sign, &rk, &by_id, epoch, at), &bytes(rnd, 32).try_into().unwrap());
    Card { sign, rk, cert: Cert { by: by_id, epoch: epoch.clone(), at, sig } }
}

fn compute() -> Value {
    let lib = lib();
    let lib = lib.as_str();
    let (a, a_sk) = ident("A");
    let (b, b_sk) = ident("B");
    let (c, _) = ident("C");
    let g = EpochId::genesis();
    let ra = card(lib, &a, &a, &g, 1000, "rnd ra");
    let cb = card(lib, &b, &a, &g, 2000, "rnd cb");
    let cc = card(lib, &c, &a, &g, 2500, "rnd cc");
    let chain_a: Chain = vec![ra.clone()];
    let chain_b: Chain = vec![ra.clone(), cb.clone()];
    let chain_c: Chain = vec![ra.clone(), cc];
    let mut members = BTreeMap::new();
    for ch in [&chain_a, &chain_b, &chain_c] {
        members.insert(ch.last().unwrap().id(), ch.clone());
    }
    let removed: BTreeSet<String> = [c.member_id()].into_iter().collect();
    let mut cut = VClock::new();
    cut.raise("dev-a", 3);
    let mut doc = Rekey::draft(lib, &g, &a.member_id(), 3000, &cut, &members, &removed);
    let dk: Key = [7; 32];
    // Fixed wrap randomness per member: the ML-KEM `m`.
    let mut wrap_rand = BTreeMap::new();
    for m in doc.member_ids() {
        let mm: [u8; 32] = bytes(&format!("m {m}"), 32).try_into().unwrap();
        let rk = b64d(&members[&m].last().unwrap().rk).unwrap();
        let w = gleanash_pqc::wrap::seal(&rk, &mm, doc.wrap_aad(&m).as_bytes(), &dk).unwrap();
        doc.wraps.insert(m.clone(), b64e(&w));
        wrap_rand.insert(m.clone(), json!({ "m": hex(&mm) }));
    }
    doc.sig = a.sign_with(&doc.signing_input(), &bytes("rnd rekey", 32).try_into().unwrap());
    let to = doc.epoch();
    let prev: Key = [5; 32];
    let link = seal_with(&prev, &member::keychain::link_aad(lib, &to), &dk, [3; 12]);
    let bundle0 = ring_bundle_with("비밀번호 ring", lib, &g, &[prev], [9; 16], 1000, [4; 12]);
    let bundle1 = ring_bundle_with("비밀번호 ring", lib, &to, &[prev, dk], [9; 16], 1000, [4; 12]);
    let set = member::DocSet::pack(&[doc.clone()], &[], &BTreeSet::new());
    json!({
        "comment": "Formats v4; see ident/src/lib.rs. Private bytes are hex (ML-DSA-87 seed 32, ML-KEM-1024 seed 64); keys, signatures and sealed values base64.",
        "lib": lib,
        "a": { "sk": hex(&a_sk), "sign": a.sign_public(), "rk": a.rk_public(), "member": a.member_id() },
        "b": { "sk": hex(&b_sk), "sign": b.sign_public(), "rk": b.rk_public(), "member": b.member_id() },
        "cert_b": { "input": cert_input(lib, &cb.sign, &cb.rk, &cb.cert.by, &g, 2000), "sig": cb.cert.sig, "card_hash": cb.hash() },
        "rekey": { "doc": doc, "signing_input": doc.signing_input(), "id": doc.id(), "wrap_aad_b": doc.wrap_aad(&b.member_id()), "wrap_rand": wrap_rand },
        "docset": set,
        "dk": b64e(&dk),
        "link": { "prev": b64e(&prev), "aad": member::keychain::link_aad(lib, &to), "nonce": b64e(&[3; 12]), "sealed": link },
        "bundle0": bundle0,
        "bundle1": bundle1,
        "ring_aad1": member::keychain::ring_aad(lib, &to),
        "password": "비밀번호 ring",
    })
}

#[test]
fn vectors_match_the_file() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors.json");
    let v = compute();
    if std::env::var("GLEANASH_WRITE_VECTORS").is_ok() {
        std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
    }
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("tests/vectors.json")).unwrap();
    assert_eq!(v, file, "a §13 format changed (regenerate only on purpose)");
}

#[test]
fn rekey_round_trip_and_tree() {
    let v = compute();
    let lib = lib();
    let doc: Rekey = serde_json::from_value(v["rekey"]["doc"].clone()).unwrap();
    let (a, _) = ident("A");
    let (b, _) = ident("B");
    let (c, _) = ident("C");
    assert_eq!(b.unwrap_rekey(&doc), Some([7; 32]));
    assert_eq!(a.unwrap_rekey(&doc), Some([7; 32]));
    assert_eq!(c.unwrap_rekey(&doc), None);
    let wa = &doc.wraps[&a.member_id()];
    assert!(b.unwrap(wa, &doc.wrap_aad(&a.member_id())).is_none());
    // The wire form resolves to the same document.
    let set: member::DocSet = serde_json::from_value(v["docset"].clone()).unwrap();
    let (r, _, un) = set.unpack(&|_| None);
    assert_eq!(r, vec![doc.clone()]);
    assert!(un.missing.is_empty());
    let ok = verify_all(&Tree::checks(&[doc.clone()], &[]));
    let t = Tree::build(&lib, &[doc.clone()], &[], &ok);
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    assert!(t.is_member(&doc.epoch(), &b.member_id()) && !t.is_member(&doc.epoch(), &c.member_id()));
    let mut bad = doc.clone();
    bad.at += 1;
    let ok = verify_all(&Tree::checks(&[bad.clone()], &[]));
    assert_eq!(Tree::build(&lib, &[bad], &[], &ok).rejected.values().next().unwrap(), "signature");
    let mut d2 = Rekey::draft(&lib, &doc.epoch(), &a.member_id(), 4000, &VClock::new(), &t.nodes[&doc.id()].members, &BTreeSet::new());
    finish_rekey(&mut d2, &[8; 32], &a).unwrap();
    assert_eq!(b.unwrap_rekey(&d2), Some([8; 32]));
    let ok = verify_all(&Tree::checks(&[doc.clone(), d2.clone()], &[]));
    assert!(Tree::build(&lib, &[doc, d2], &[], &ok).rejected.is_empty());
}

#[test]
fn signatures_links_and_rings() {
    let lib = lib();
    let lib = lib.as_str();
    let (a, _) = ident("A");
    let s = a.sign("hello");
    assert!(verify(&a.sign_public(), "hello", &s));
    assert!(!verify(&a.sign_public(), "hellO", &s));
    let v = compute();
    let e1 = EpochId { n: 1, id: v["rekey"]["id"].as_str().unwrap().into() };
    let sealed = seal_link(&[5; 32], lib, &e1, &[7; 32]);
    assert_eq!(open_link(&[5; 32], lib, &e1, &sealed), Some([7; 32]));
    assert_eq!(open_link(&[6; 32], lib, &e1, &sealed), None, "only the previous key opens a forward link");
    let b1: member::keychain::Bundle = serde_json::from_value(v["bundle1"].clone()).unwrap();
    assert_eq!(open_ring("비밀번호 ring", lib, &b1), Some(vec![[5; 32], [7; 32]]));
    assert_eq!(open_ring("wrong", lib, &b1), None);
    let b0: member::keychain::Bundle = serde_json::from_value(v["bundle0"].clone()).unwrap();
    assert_eq!((b0.e, b0.eid.as_str()), (0, ""));
    assert_eq!(open_ring("비밀번호 ring", lib, &b0), Some(vec![[5; 32]]), "base 0 is today's `gleanash:dk` bundle");
    let (b, _) = ident("B");
    let card_b = Card { sign: b.sign_public(), rk: b.rk_public(), cert: Cert { by: a.member_id(), epoch: e1.clone(), at: 1, sig: String::new() } };
    let mut ad = member::Admit { lib: lib.into(), epoch: e1, member: vec![card_b], ..Default::default() };
    finish_admit(&mut ad, &[[5; 32], [7; 32]], &a).unwrap();
    assert_eq!(b.unwrap_admit(&ad), Some(vec![[5; 32], [7; 32]]));
}
