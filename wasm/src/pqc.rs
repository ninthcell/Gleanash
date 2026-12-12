//! `pqc.*`: format v4 cryptography for the web app.
//!
//! Web Crypto has no ML-KEM, ML-DSA or HPKE in every browser, so all of the
//! post-quantum part runs here (crate `gleanash-pqc`, the same code as the
//! desktop): signatures, recipient wraps (the whole HPKE), and the
//! handshake's ML-KEM and key schedule. The page keeps only the PSK (a
//! non-extractable HMAC key: the INIT tag and `psk_hs`) and the storage
//! key derivations and seals in Web Crypto.
//!
//! **Secrets cross as bytes, never as JSON text.** An argument written
//! `[ptr, len]` is memory the page filled after `gl_alloc(len)` (`HCore.secretIn`);
//! this module takes it over and wipes it after use. A secret result is
//! `[ptr, len]` too: the page copies it and frees it with `gl_free_wipe`
//! (`HCore.secretOut`), which zeroes it first. Public values and randomness
//! that is not secret after use (`rnd`) are hex; signed texts and AADs are
//! JSON strings (their UTF-8 is what is signed or bound).
//!
//! ```text
//! pqc.sign_public  {seed: [ptr,len](32)}                                  -> {pk: hex(2592)}
//! pqc.sign         {seed: [ptr,len](32), msg: text, rnd: hex(32)}         -> {sig: hex(4627)}
//! pqc.verify       {sign: base64, msg: text, sig: base64}                 -> {ok}
//! pqc.mlkem_public {seed: [ptr,len](64)}                                  -> {ek: hex(1568)}
//! pqc.mlkem_encap  {ek: hex, m: [ptr,len](32)}                            -> {ct: hex(1568), ss: [ptr,len](32)}
//! pqc.mlkem_decap  {seed: [ptr,len](64), ct: hex}                         -> {ss: [ptr,len](32)}
//! pqc.wrap_seal    {rk: base64, aad: text, data: [ptr,len], m: [ptr,len](32)} -> {wrap: base64}
//! pqc.wrap_open    {seed: [ptr,len](64), aad: text, wrap: base64}        -> {data: [ptr,len] | null}
//! pqc.hs_derive    {psk_hs: [ptr,len](48), ss: [ptr,len](32), t1: hex(48), sid_r: hex(16), t2: hex(48)}
//!                  -> {i2r: [ptr,len](32), r2i: [ptr,len](32), conf_i: [ptr,len](48), conf_r: [ptr,len](48)}
//! ```
//!
//! `wrap_open` answers `data: null` for a wrap that is not this recipient's
//! (or was altered), like `HCrypto.unwrapFrom`.

use crate::{args, fail, out, Fail, Res};
use gleanash_core::sha256::{b64d, b64e};
use gleanash_pqc::{handshake as hs, sign, unhex, wrap};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

fn hex_arg(name: &str, s: &str) -> Result<Vec<u8>, Fail> {
    unhex(s).ok_or_else(|| fail("BadArgs", format!("{name} must be hex")))
}

fn hex_n<const N: usize>(name: &str, s: &str) -> Result<[u8; N], Fail> {
    hex_arg(name, s)?.try_into().map_err(|_| fail("BadArgs", format!("{name} must be {N} bytes")))
}

/// Take over bytes the page put at `[ptr, len]`; wiped when dropped.
fn bytes_in(name: &str, at: [usize; 2]) -> Result<Zeroizing<Vec<u8>>, Fail> {
    let [p, n] = at;
    if p == 0 {
        return Err(fail("BadArgs", format!("{name}: no bytes")));
    }
    // SAFETY: the loader allocated exactly this with gl_alloc(n) (capacity
    // n.max(1)) and hands it over.
    Ok(Zeroizing::new(unsafe { Vec::from_raw_parts(p as *mut u8, n, n.max(1)) }))
}

/// A secret of exactly `N` bytes from `[ptr, len]`; wiped when dropped.
fn secret_in<const N: usize>(name: &str, at: [usize; 2]) -> Result<Zeroizing<[u8; N]>, Fail> {
    let v = bytes_in(name, at)?;
    if v.len() != N {
        return Err(fail("BadArgs", format!("{name} must be {N} bytes")));
    }
    let mut out = Zeroizing::new([0u8; N]);
    out.copy_from_slice(&v);
    Ok(out)
}

/// Hand a secret to the page as `[ptr, len]` (it copies, then calls
/// `gl_free_wipe(ptr, len)`).
fn secret_out(b: &[u8]) -> [usize; 2] {
    let v: Box<[u8]> = b.to_vec().into_boxed_slice();
    let n = v.len();
    [Box::into_raw(v) as *mut u8 as usize, n]
}

#[derive(Deserialize)]
struct Seed {
    seed: [usize; 2],
}

pub fn pqc_op(name: &str, a: &str) -> Res {
    match name {
        "sign_public" => {
            let s = secret_in::<32>("seed", args::<Seed>(a)?.seed)?;
            out(&json!({"pk": gleanash_pqc::hex(&sign::PrivateKey::from_seed(&s).public_key().to_bytes())}))
        }
        "sign" => {
            #[derive(Deserialize)]
            struct A {
                seed: [usize; 2],
                msg: String,
                rnd: String,
            }
            let A { seed, msg, rnd } = args(a)?;
            let seed = secret_in::<32>("seed", seed)?;
            let rnd = hex_n::<32>("rnd", &rnd)?;
            let sig = sign::PrivateKey::from_seed(&seed).sign(msg.as_bytes(), b"", &rnd).map_err(|_| fail("BadArgs", "context"))?;
            out(&json!({"sig": gleanash_pqc::hex(&sig)}))
        }
        "verify" => {
            #[derive(Deserialize)]
            struct A {
                sign: String,
                msg: String,
                sig: String,
            }
            let A { sign: key, msg, sig } = args(a)?;
            let ok = matches!((b64d(&key), b64d(&sig)), (Some(k), Some(s)) if sign::verify(&k, msg.as_bytes(), &s));
            out(&json!({"ok": ok}))
        }
        "mlkem_public" => {
            let s = secret_in::<64>("seed", args::<Seed>(a)?.seed)?;
            out(&json!({"ek": gleanash_pqc::hex(&wrap::mlkem_public(&s))}))
        }
        "mlkem_encap" => {
            #[derive(Deserialize)]
            struct A {
                ek: String,
                m: [usize; 2],
            }
            let A { ek, m } = args(a)?;
            let m = secret_in::<32>("m", m)?;
            let (ct, ss) = wrap::mlkem_encap(&hex_arg("ek", &ek)?, &m).map_err(|_| fail("BadKey", "ML-KEM encapsulation key"))?;
            out(&json!({"ct": gleanash_pqc::hex(&ct), "ss": secret_out(&*ss)}))
        }
        "mlkem_decap" => {
            #[derive(Deserialize)]
            struct A {
                seed: [usize; 2],
                ct: String,
            }
            let A { seed, ct } = args(a)?;
            let seed = secret_in::<64>("seed", seed)?;
            let ss = wrap::mlkem_decap(&seed, &hex_arg("ct", &ct)?).map_err(|_| fail("BadArgs", "ML-KEM ciphertext"))?;
            out(&json!({"ss": secret_out(&*ss)}))
        }
        "wrap_seal" => {
            #[derive(Deserialize)]
            struct A {
                rk: String,
                aad: String,
                data: [usize; 2],
                m: [usize; 2],
            }
            let A { rk, aad, data, m } = args(a)?;
            let data = bytes_in("data", data)?;
            let m = secret_in::<32>("m", m)?;
            let rk = b64d(&rk).ok_or_else(|| fail("BadKey", "recipient key"))?;
            let w = wrap::seal(&rk, &m, aad.as_bytes(), &data).map_err(|_| fail("BadKey", "recipient key"))?;
            out(&json!({"wrap": b64e(&w)}))
        }
        "wrap_open" => {
            #[derive(Deserialize)]
            struct A {
                seed: [usize; 2],
                aad: String,
                wrap: String,
            }
            let A { seed, aad, wrap: w } = args(a)?;
            let seed = secret_in::<64>("seed", seed)?;
            let opened = b64d(&w).and_then(|w| wrap::Recipient::from_seed(&seed).open(aad.as_bytes(), &w).ok());
            out(&json!({"data": opened.map(|d| secret_out(&d))}))
        }
        "hs_derive" => {
            #[derive(Deserialize)]
            struct A {
                psk_hs: [usize; 2],
                ss: [usize; 2],
                t1: String,
                sid_r: String,
                t2: String,
            }
            let A { psk_hs, ss, t1, sid_r, t2 } = args(a)?;
            let psk_hs = secret_in::<48>("psk_hs", psk_hs)?;
            let ss = secret_in::<32>("ss", ss)?;
            let d = hs::derive(&psk_hs, &ss, &hex_n::<48>("t1", &t1)?, &hex_n::<16>("sid_r", &sid_r)?, &hex_n::<48>("t2", &t2)?);
            out(&json!({"i2r": secret_out(&d.i2r), "r2i": secret_out(&d.r2i), "conf_i": secret_out(&d.conf_i), "conf_r": secret_out(&d.conf_r)}))
        }
        _ => Err(fail("UnknownOp", format!("pqc.{name}"))),
    }
}

#[cfg(test)]
mod tests {
    use crate::call;
    use serde_json::Value;

    fn ok(op: &str, a: Value) -> Value {
        let r: Value = serde_json::from_str(&call(op, &a.to_string())).unwrap();
        assert!(r.get("ok").is_some(), "{op}: {r}");
        r["ok"].clone()
    }

    /// Put bytes where `bytes_in` takes them over (what `HCore.secretIn` does).
    fn bytes_in(b: &[u8]) -> [usize; 2] {
        let p = crate::gl_alloc(b.len());
        // SAFETY: gl_alloc gave at least b.len() bytes.
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len()) };
        [p as usize, b.len()]
    }

    fn bytes_out(v: &Value) -> Vec<u8> {
        let p = v[0].as_u64().unwrap() as usize;
        let n = v[1].as_u64().unwrap() as usize;
        // SAFETY: secret_out handed out a boxed slice of n bytes.
        let b = unsafe { std::slice::from_raw_parts(p as *const u8, n) }.to_vec();
        unsafe { crate::gl_free_wipe(p as *mut u8, n) };
        b
    }

    #[test]
    fn the_vector_file_through_the_calls() {
        use gleanash_core::sha256::b64e;
        let v: Value = serde_json::from_str(include_str!("../../pqc/tests/vectors_v4.json")).unwrap();
        let h = |s: &Value| gleanash_pqc::unhex(s.as_str().unwrap()).unwrap();

        // Signatures: a fixed seed and rnd give the same bytes as the desktop.
        let seed = [7u8; 32];
        let pk = h(&ok("pqc.sign_public", serde_json::json!({"seed": bytes_in(&seed)}))["pk"]);
        let want = gleanash_pqc::sign::PrivateKey::from_seed(&seed);
        assert_eq!(pk, want.public_key().to_bytes());
        let rnd = [9u8; 32];
        let sig = h(&ok("pqc.sign", serde_json::json!({"seed": bytes_in(&seed), "msg": "gleanash test v4\n{}", "rnd": gleanash_pqc::hex(&rnd)}))["sig"]);
        assert_eq!(sig, want.sign(b"gleanash test v4\n{}", b"", &rnd).unwrap());
        assert!(ok("pqc.verify", serde_json::json!({"sign": b64e(&pk), "msg": "gleanash test v4\n{}", "sig": b64e(&sig)}))["ok"].as_bool().unwrap());
        assert!(!ok("pqc.verify", serde_json::json!({"sign": b64e(&pk), "msg": "gleanash test v4\n{ }", "sig": b64e(&sig)}))["ok"].as_bool().unwrap());

        // Wrap: the vector's wrap opens, and sealing with its m gives its bytes.
        let w = &v["wrap"];
        let r = ok("pqc.mlkem_public", serde_json::json!({"seed": bytes_in(&h(&w["mlkem_seed"]))}));
        assert_eq!(h(&r["ek"]), h(&w["rk"]));
        let aad = w["aad"].as_str().unwrap();
        let r = ok("pqc.wrap_seal", serde_json::json!({"rk": b64e(&h(&w["rk"])), "aad": aad, "data": bytes_in(&h(&w["plaintext"])), "m": bytes_in(&h(&w["mlkem_m"]))}));
        assert_eq!(gleanash_core::sha256::b64d(r["wrap"].as_str().unwrap()).unwrap(), h(&w["wrap"]));
        let r = ok("pqc.wrap_open", serde_json::json!({"seed": bytes_in(&h(&w["mlkem_seed"])), "aad": aad, "wrap": b64e(&h(&w["wrap"]))}));
        assert_eq!(bytes_out(&r["data"]), h(&w["plaintext"]));
        let r = ok("pqc.wrap_open", serde_json::json!({"seed": bytes_in(&h(&w["mlkem_seed"])), "aad": "other", "wrap": b64e(&h(&w["wrap"]))}));
        assert!(r["data"].is_null());

        // Handshake: ML-KEM and the key schedule.
        let s = &v["handshake"];
        let r = ok("pqc.mlkem_encap", serde_json::json!({"ek": s["eph_i_mlkem_public"], "m": bytes_in(&h(&s["mlkem_m"]))}));
        assert_eq!(h(&r["ct"]), h(&s["enc"]));
        assert_eq!(bytes_out(&r["ss"]), h(&s["ss_mlkem"]));
        let r = ok("pqc.mlkem_decap", serde_json::json!({"seed": bytes_in(&h(&s["eph_i_mlkem_seed"])), "ct": s["enc"]}));
        assert_eq!(bytes_out(&r["ss"]), h(&s["ss_mlkem"]));
        let r = ok("pqc.hs_derive", serde_json::json!({"psk_hs": bytes_in(&h(&s["session_psk"])), "ss": bytes_in(&h(&s["ss_mlkem"])), "t1": s["t1"], "sid_r": s["sid_r"], "t2": s["t2"]}));
        for (k, j) in [("i2r", "i2r"), ("r2i", "r2i"), ("conf_i", "conf_i"), ("conf_r", "conf_r")] {
            assert_eq!(bytes_out(&r[k]), h(&s["keys"][j]), "{k}");
        }

        // Wrong sizes are refused (and the bytes still taken over).
        let r: Value = serde_json::from_str(&call("pqc.sign_public", &serde_json::json!({"seed": bytes_in(&[1; 31])}).to_string())).unwrap();
        assert_eq!(r["err"], "BadArgs");
    }
}
