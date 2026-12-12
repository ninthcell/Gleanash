//! Known-answer vectors of the sealed file format, shared with the web app
//! (`web/tests/parity.mjs` seals and opens the same cases with Web Crypto).
//! `GLEANASH_WRITE_VECTORS=1 cargo test -p gleanash-fileseal --test vectors`
//! rewrites `vectors.json` (only when the format deliberately changes).

use gleanash_fileseal::*;
use serde_json::{json, Value};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// Plaintext byte `i` of every case: `(i * 31 + 7) mod 256`.
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 31 + 7) % 256) as u8).collect()
}

fn header(seg_log: u8, k: u8) -> Header {
    Header { seg_log, salt: std::array::from_fn(|i| k.wrapping_mul(16).wrapping_add(i as u8)), prefix: std::array::from_fn(|i| 0xa0 + k + i as u8) }
}

fn cases() -> Value {
    let fk: Key = std::array::from_fn(|i| i as u8);
    let mut seg = vec![];
    for (k, (seg_log, aad, n)) in [
        (10u8, "gleanash:original:abcd2345", 0usize),
        (10, "gleanash:original:abcd2345", 1),
        (10, "gleanash:original:abcd2345", 1024),
        (10, "gleanash:original:abcd2345", 2500),
        (10, "gleanash:thumb:abcd2345", 2500),
        (16, "gleanash:original:한글id아님", 70_000),
    ]
    .into_iter()
    .enumerate()
    {
        let h = header(seg_log, k as u8);
        let p = pattern(n);
        let sealed = seal_bytes_with(&fk, aad, h, &p);
        // The sealed bytes' SHA-256 (the 70 KB case is not spelled out).
        use sha2::Digest;
        let digest = hex(&sha2::Sha256::digest(&sealed));
        let mut c = json!({"aad": aad, "seg_log": seg_log, "salt": hex(&h.salt), "prefix": hex(&h.prefix), "plain_len": n, "sealed_len": sealed.len(), "sealed_sha256": digest, "info": key_info(seg_log, aad)});
        if sealed.len() <= 4000 {
            c["sealed"] = json!(hex(&sealed));
        }
        seg.push(c);
    }
    let legacy = legacy_seal(&fk, "gleanash:original:abcd2345", &pattern(100), *b"nonce-12byte");
    json!({
        "doc": "docs/FILE_FORMAT.md; plaintext byte i = (i*31+7) mod 256; fk byte i = i",
        "fk": hex(&fk),
        "magic": hex(&MAGIC),
        "segmented": seg,
        "legacy": [{"aad": "gleanash:original:abcd2345", "plain_len": 100, "sealed": hex(&legacy)}],
    })
}

#[test]
fn vectors_match_the_shared_file() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("vectors.json");
    let now = cases();
    if std::env::var("GLEANASH_WRITE_VECTORS").is_ok() {
        std::fs::write(&path, serde_json::to_string_pretty(&now).unwrap() + "\n").unwrap();
    }
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("tests/vectors.json")).unwrap();
    assert_eq!(file, now, "the format changed: these vectors pin it (and the web app checks them)");
    // And every case opens from the file's bytes.
    let fk: Key = unhex(file["fk"].as_str().unwrap()).try_into().unwrap();
    for c in file["segmented"].as_array().unwrap() {
        if let Some(s) = c["sealed"].as_str() {
            let b = unhex(s);
            assert_eq!(open_bytes(&fk, c["aad"].as_str().unwrap(), &b).unwrap(), pattern(c["plain_len"].as_u64().unwrap() as usize));
        }
    }
    for c in file["legacy"].as_array().unwrap() {
        let b = unhex(c["sealed"].as_str().unwrap());
        assert_eq!(open_bytes(&fk, c["aad"].as_str().unwrap(), &b).unwrap(), pattern(100));
    }
}
