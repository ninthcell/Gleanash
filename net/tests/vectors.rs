//! v4 protocol vectors: the shared Gleanash handshake vector
//! (`pqc/tests/vectors_v4.json`, section `handshake`) plus the session frames that follow from its
//! keys. The browser implementation must assert the same files.
//!
//! Regenerate only when the protocol changes on purpose:
//!   GLEANASH_WRITE_NET_VECTORS=1 cargo test -p gleanash-net --test vectors

use gleanash_net::frame::{Dir, Opened};
use gleanash_net::handshake;
use gleanash_net::keys::{self, hex, unhex};
use gleanash_net::session::{fragments, KIND_APP};
use gleanash_net::*;
use serde_json::{json, Value};

fn v4() -> Value {
    let all: Value = serde_json::from_str(include_str!("../../pqc/tests/vectors_v4.json")).expect("pqc v4 vectors");
    all["handshake"].clone()
}

fn compute() -> Value {
    let pv = v4();
    let room: [u8; 16] = unhex(pv["room"].as_str().unwrap()).unwrap().try_into().unwrap();
    let psk: [u8; 48] = unhex(pv["psk"].as_str().unwrap()).unwrap().try_into().unwrap();
    let sid_i: [u8; 16] = unhex(pv["sid_i"].as_str().unwrap()).unwrap().try_into().unwrap();
    let sid_r: [u8; 16] = unhex(pv["sid_r"].as_str().unwrap()).unwrap().try_into().unwrap();
    let ml_i: [u8; 64] = unhex(pv["eph_i_mlkem_seed"].as_str().unwrap()).unwrap().try_into().unwrap();
    let m: [u8; 32] = unhex(pv["mlkem_m"].as_str().unwrap()).unwrap().try_into().unwrap();

    let (i, init) = handshake::initiate(&room, &psk, "alice", "bob", sid_i, &ml_i).unwrap();
    let (r, resp) = handshake::respond(&room, &psk, "bob", "alice", &init, sid_r, &m).unwrap();
    let (ki, fin) = i.finish(&psk, &resp).unwrap();
    let kr = r.confirm(&fin).unwrap();
    assert_eq!(ki.tx, kr.rx);
    assert_eq!(ki.rx, kr.tx);

    // The room/PSK derivation agreed on by desktop and browser.
    let dk: [u8; 32] = unhex(pv["secrets_from_dk"]["dk"].as_str().unwrap()).unwrap().try_into().unwrap();
    let lib = RoomSecrets::from_dk(&dk);
    assert_eq!(lib.room, pv["secrets_from_dk"]["room"].as_str().unwrap());
    assert_eq!(hex(&lib.psk), pv["secrets_from_dk"]["psk"].as_str().unwrap());
    let code = pv["secrets_from_pairing_code"]["code"].as_str().unwrap();
    let iter = pv["secrets_from_pairing_code"]["iter"].as_u64().unwrap() as u32;
    let pair = RoomSecrets::from_pairing_code(code, iter);
    assert_eq!(pair.room, pv["secrets_from_pairing_code"]["room"].as_str().unwrap());
    assert_eq!(hex(&pair.psk), pv["secrets_from_pairing_code"]["psk"].as_str().unwrap());

    // The relay QR tag: `r`'s canonical form, how it is written
    // into a link, and `m`, for the library PSK above.
    let relay_qr: Vec<Value> = [
        "wss://gleanash-relay.myname.workers.dev",
        "WSS://Relay.Example.com:8443/",
        "wss://relay.example.com/room",
        "ws://127.0.0.1:8787",
        "wss://",
    ]
    .iter()
    .map(|relay| match keys::relay_qr_form(relay) {
        Some(r) => json!({"relay": relay, "r": r, "r_link": keys::relay_qr_encode(&r), "m": keys::relay_qr_tag(&lib.psk, &r), "params": keys::relay_qr_params(relay, &lib.psk)}),
        None => json!({"relay": relay, "r": null}),
    })
    .collect();

    // What a link gets: nothing on the build relay (any spelling of it), else `&r=&m=`.
    let link_extra: Vec<Value> = [
        ("wss://relay.build.example", "wss://relay.build.example"),
        ("wss://Relay.Build.Example/", "wss://relay.build.example"),
        ("wss://gleanash-relay.myname.workers.dev", "wss://relay.build.example"),
        ("wss://relay.example.com/room", ""),
        ("", "wss://relay.build.example"),
    ]
    .iter()
    .map(|(lib_relay, build)| json!({"lib_relay": lib_relay, "build": build, "extra": keys::pairing_link_extra(lib_relay, build, &lib.psk)}))
    .collect();

    // A re-pair's key proof (docs/PROTOCOL.md §9.4) under the library PSK. The text is what
    // `gleanash_core::member::repair_input` builds from these fields (with an empty chain);
    // web/tests/net_unit.mjs checks that through core.wasm.
    let [r_lib, r_room, r_offer, r_join, r_sign, r_rk] = [format!("s{}", "a".repeat(52)).as_str(), pair.room.as_str(), "p0011223344556677", "p8899aabbccddeeff", "c2lnbg==", "cms="].map(str::to_string);
    let text = format!(
        "gleanash repair v4\n{{\"lib\":\"{r_lib}\",\"room\":\"{r_room}\",\"offer\":\"{r_offer}\",\"join\":\"{r_join}\",\"sign\":\"{r_sign}\",\"rk\":\"{r_rk}\",\"chain\":[]}}"
    );
    let proof = keys::repair_proof(&lib.psk, &text);
    assert!(keys::repair_proof_ok(&lib.psk, &text, &proof));
    assert!(!keys::repair_proof_ok(&lib.psk, &format!("{text} "), &proof) && !keys::repair_proof_ok(&pair.psk, &text, &proof) && !keys::repair_proof_ok(&lib.psk, &text, ""));
    let repair = json!({"lib": r_lib, "room": r_room, "offer": r_offer, "join": r_join, "sign": r_sign, "rk": r_rk, "text": text, "proof": proof});

    let tx = Dir::new(&ki.tx, ki.tag);
    let rx = Dir::new(&kr.tx, kr.tag);
    let hello = fragments(KIND_APP, br#"{"t":"hello"}"#);
    let session::Unit::Data(plain) = &hello[0] else { unreachable!() };
    let data = tx.seal_data(0, plain);
    let blob = tx.seal_blob(1, 7, 65536, b"blob!");
    let ack = rx.seal_ack(0, 2, 0);

    json!({
        "comment": "Gleanash v4 transport vectors: the handshake from pqc/tests/vectors_v4.json and the session frames its keys produce. Hex.",
        "handshake": {
            "init": hex(&init), "resp": hex(&resp), "fin": hex(&fin),
            "sid": hex(&ki.sid), "tag": hex(&ki.tag),
            "key_i2r": hex(&ki.tx), "key_r2i": hex(&ki.rx),
        },
        "device": "device-A",
        "peer_id": peer_id_for(&lib.psk, "device-A"),
        "relay_qr": relay_qr,
        "link_extra": link_extra,
        "repair": repair,
        "frames": {
            "data_seq0_plain": hex(plain),
            "data_seq0": hex(&data),
            "blob_seq1_stream7_offset65536_payload": hex(b"blob!"),
            "blob_seq1": hex(&blob),
            "ack_from_responder_actr0_upto2": hex(&ack),
        }
    })
}

#[test]
fn protocol_vectors_v4() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors_v4.json");
    let got = compute();
    if std::env::var("GLEANASH_WRITE_NET_VECTORS").is_ok() {
        std::fs::write(path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
    }
    let want: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("vectors_v4.json")).unwrap();
    assert_eq!(got, want, "v4 transport vectors changed");

    let hs = &want["handshake"];
    let k = |s: &str| -> [u8; 32] { unhex(hs[s].as_str().unwrap()).unwrap().try_into().unwrap() };
    let tag: [u8; 4] = unhex(hs["tag"].as_str().unwrap()).unwrap().try_into().unwrap();
    let rx = Dir::new(&k("key_i2r"), tag);
    let f = &want["frames"];
    let data = unhex(f["data_seq0"].as_str().unwrap()).unwrap();
    assert!(matches!(rx.open(&data), Some(Opened::Data { seq: 0, .. })));
    let blob = unhex(f["blob_seq1"].as_str().unwrap()).unwrap();
    assert_eq!(rx.open(&blob), Some(Opened::Blob { seq: 1, stream: 7, offset: 65536, payload: b"blob!".to_vec() }));
    let ack = unhex(f["ack_from_responder_actr0_upto2"].as_str().unwrap()).unwrap();
    assert_eq!(Dir::new(&k("key_r2i"), tag).open_ack(&ack), Some((0, 2, 0)));
}
