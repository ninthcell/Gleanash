//! A fixed vector for the update format (`vectors.json`): fixed keys, a fixed
//! manifest and fixed signing randomness give one exact `stable.json`. When the
//! manifest fields, the envelope, the signed bytes or the signature change,
//! this test fails: that is a format change and needs a new `format` number
//! and a deliberate regeneration, because apps in the field keep the old one.
//!
//! Regenerate with `GLEANASH_WRITE_UPDATE_VECTORS=1 cargo test -p gleanash-update --test vectors`.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use gleanash_pqc::sign::PrivateKey;
use gleanash_pqc::hex;
use gleanash_update::trust::{KeyEntry, TrustFile};
use gleanash_update::*;
use serde_json::{json, Value};

const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors.json");

/// Test-only keys derived from fixed bytes. Not secret.
fn key(n: u8) -> PrivateKey {
    let ml: [u8; 32] = std::array::from_fn(|i| (i as u8).wrapping_mul(5).wrapping_add(n));
    PrivateKey::from_seed(&ml)
}

fn fixed_manifest() -> Manifest {
    Manifest {
        format: 1,
        channel: "stable".into(),
        platform: "windows-x86_64".into(),
        seq: 12,
        version: "0.2.0".into(),
        issued: "2026-12-20T09:00:00Z".into(),
        url: "https://dl.example.com/windows/0.2.0-12/gleanash.exe".into(),
        size: 21_000_000,
        sha256: "0123456789abcdef".repeat(4),
        rollout: 10,
        min_seq: Some(8),
        revoke: vec!["K0".into()],
        notes: [("en".to_string(), "Fixed vector.".to_string()), ("ko".to_string(), "고정 벡터.".to_string())].into_iter().collect(),
    }
}

fn build() -> (Value, Vec<u8>, Trust) {
    let (k1, k2) = (key(1), key(2));
    let payload = fixed_manifest().to_payload();
    let mut f = SignedFile::unsigned(&payload);
    f.set_sig("K1", &sign(&k1, &payload, &std::array::from_fn(|i| (i as u8).wrapping_mul(9).wrapping_add(4))));
    f.set_sig("K2", &sign(&k2, &payload, &std::array::from_fn(|i| (i as u8).wrapping_mul(7).wrapping_add(5))));
    let file = f.to_json();
    let keys_file = TrustFile {
        format: 1,
        keys: vec![
            KeyEntry { name: "K1".into(), public: B64.encode(k1.public_key().to_bytes()), role: None },
            KeyEntry { name: "K2".into(), public: B64.encode(k2.public_key().to_bytes()), role: None },
        ],
        hosts: vec!["dl.example.com".into()],
    };
    let keys_json = serde_json::to_string_pretty(&keys_file).unwrap();
    let v = json!({
        "comment": "Update manifest vector: pure ML-DSA-87 (FIPS 204, empty context) over 'gleanash-update-v1\0' || payload. Keys from fixed bytes (tests only).",
        "domain": hex(DOMAIN),
        "payload": String::from_utf8(payload).unwrap(),
        "signing_input_sha256": hex(&{
            use sha2::Digest;
            sha2::Sha256::digest(signing_input(&fixed_manifest().to_payload())).to_vec()
        }),
        "update_keys_json": keys_json,
        "stable_json": String::from_utf8(file.clone()).unwrap(),
    });
    (v, file, Trust::parse(&keys_json).unwrap())
}

#[test]
fn the_update_format_is_pinned() {
    let (v, file, trust) = build();
    if std::env::var("GLEANASH_WRITE_UPDATE_VECTORS").is_ok() {
        std::fs::write(PATH, serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
        return;
    }
    let want: Value = serde_json::from_str(&std::fs::read_to_string(PATH).expect("tests/vectors.json")).unwrap();
    assert_eq!(want, v, "update manifest format changed (see the file header)");

    // The pinned bytes themselves verify: what an app of this format accepts.
    let pinned = want["stable_json"].as_str().unwrap().as_bytes();
    assert_eq!(pinned, &file[..]);
    let ctx = Context { platform: "windows-x86_64", channel: "stable", own_seq: 11 };
    let m = verify(pinned, &trust, &State::new(), &ctx).expect("the pinned file verifies");
    assert_eq!(m, fixed_manifest());
    let s = verify_signed(pinned, &trust, &State::new(), &ctx).unwrap();
    assert_eq!(s.signers, vec!["K1".to_string(), "K2".to_string()]);
}
