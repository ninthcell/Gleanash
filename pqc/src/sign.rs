//! Signatures, format v4: pure ML-DSA-87 (FIPS 204 Algorithm 2), hedged.
//!
//! - Private key: the FIPS 204 32-byte seed `ξ`.
//! - Public key: the 2592-byte encoding; signature: 4627 bytes, fixed.
//! - Signing mixes in 32 caller-supplied random bytes `rnd` (FIPS 204's
//!   default, hedged variant); the vectors fix `rnd`.
//! - `ctx` is the FIPS 204 context string (at most 255 bytes). Gleanash's
//!   signing inputs already start with their own `gleanash <tag> v4` label,
//!   so callers pass an empty one.
//!
//! ML-DSA is strongly unforgeable: one message has one valid signature per
//! `rnd` and nobody without the key can make another, so the v3 "twin card"
//! (a re-signed ECDSA half, docs/PQC_SOURCES.md §5 item 9) cannot happen.

use libcrux_ml_dsa::ml_dsa_87 as dsa;
use sha2::{Digest, Sha512};
use zeroize::{Zeroize, Zeroizing};

pub const PK_LEN: usize = 2592;
pub const SIG_LEN: usize = 4627;
pub const SK_LEN: usize = 32;
/// The FIPS 204 encoding of an expanded signing key.
const EXPANDED_LEN: usize = 4896;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    BadLength,
    ContextTooLong,
}

/// An ML-DSA-87 private key, kept as its seed.
#[derive(Clone)]
pub struct PrivateKey {
    seed: Zeroizing<[u8; SK_LEN]>,
}

/// An ML-DSA-87 public key.
#[derive(Clone, Debug, PartialEq)]
pub struct PublicKey {
    key: Box<[u8; PK_LEN]>,
}

/// The expanded signing key (wiped when dropped) and the public key of a seed.
fn expand(seed: &[u8; SK_LEN]) -> (crate::Secret<EXPANDED_LEN>, Box<[u8; PK_LEN]>) {
    let mut kp = dsa::generate_key_pair(*seed);
    let mut sk = crate::Secret::<EXPANDED_LEN>::new();
    sk.copy_from_slice(kp.signing_key.as_slice());
    kp.signing_key.as_ref_mut().zeroize();
    (sk, Box::new(kp.verification_key.as_slice().try_into().expect("2592 bytes")))
}

/// Pure ML-DSA, hedged (FIPS 204 Algorithm 2) from an expanded key. The
/// NIST vectors check this call. libcrux gives up after a bounded number of
/// rejection-sampling rounds (probability far below 2^-100 per signature);
/// then the randomness is re-derived from `rnd` and signing repeats, so a
/// signature stays a function of (key, message, context, rnd).
fn sign_expanded(sk: &[u8; EXPANDED_LEN], ctx: &[u8], msg: &[u8], rnd: &[u8; 32]) -> Result<Vec<u8>, Error> {
    let key = dsa::MLDSA87SigningKey::new(*sk);
    let mut r = Zeroizing::new(*rnd);
    for round in 0u8.. {
        match dsa::sign(&key, msg, ctx, *r) {
            Ok(sig) => return Ok(sig.as_slice().to_vec()),
            Err(libcrux_ml_dsa::SigningError::ContextTooLongError) => return Err(Error::ContextTooLong),
            Err(libcrux_ml_dsa::SigningError::RejectionSamplingError) => {
                let h = Sha512::new().chain_update(b"gleanash v4 ml-dsa retry").chain_update([round]).chain_update(*r).finalize();
                r.copy_from_slice(&h[..32]);
            }
        }
    }
    unreachable!()
}

impl PrivateKey {
    pub fn from_seed(seed: &[u8; SK_LEN]) -> PrivateKey {
        PrivateKey { seed: Zeroizing::new(*seed) }
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<PrivateKey, Error> {
        let seed: [u8; SK_LEN] = bytes.try_into().map_err(|_| Error::BadLength)?;
        Ok(PrivateKey::from_seed(&seed))
    }

    pub fn to_bytes(&self) -> Zeroizing<[u8; SK_LEN]> {
        Zeroizing::new(*self.seed)
    }

    pub fn public_key(&self) -> PublicKey {
        PublicKey { key: expand(&self.seed).1 }
    }

    /// Sign `msg` with the context string `ctx`; `rnd`: 32 fresh random bytes.
    pub fn sign(&self, msg: &[u8], ctx: &[u8], rnd: &[u8; 32]) -> Result<Vec<u8>, Error> {
        if ctx.len() > 255 {
            return Err(Error::ContextTooLong);
        }
        sign_expanded(&expand(&self.seed).0, ctx, msg, rnd)
    }
}

impl PublicKey {
    pub fn from_bytes(bytes: &[u8]) -> Result<PublicKey, Error> {
        let key: [u8; PK_LEN] = bytes.try_into().map_err(|_| Error::BadLength)?;
        Ok(PublicKey { key: Box::new(key) })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.key.to_vec()
    }

    /// Verify a signature over `msg` with the context string `ctx`.
    pub fn verify(&self, msg: &[u8], ctx: &[u8], sig: &[u8]) -> bool {
        if ctx.len() > 255 {
            return false;
        }
        let Ok(sig) = <[u8; SIG_LEN]>::try_from(sig) else { return false };
        dsa::verify(&dsa::MLDSA87VerificationKey::new(*self.key), msg, ctx, &dsa::MLDSA87Signature::new(sig)).is_ok()
    }
}

/// Verify a signature (empty context) from an encoded public key.
pub fn verify(public: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    PublicKey::from_bytes(public).is_ok_and(|k| k.verify(msg, b"", sig))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> PrivateKey {
        PrivateKey::from_seed(&[b; 32])
    }

    #[test]
    fn round_trip_and_rejections() {
        let k = key(1);
        let pk = k.public_key();
        assert_eq!(pk.to_bytes().len(), PK_LEN);
        let sig = k.sign(b"msg", b"", &[2; 32]).unwrap();
        assert_eq!(sig.len(), SIG_LEN);
        assert!(pk.verify(b"msg", b"", &sig));
        assert!(verify(&pk.to_bytes(), b"msg", &sig));
        assert!(!pk.verify(b"msh", b"", &sig));
        assert!(!pk.verify(b"msg", b"x", &sig), "context is bound");
        assert!(!key(2).public_key().verify(b"msg", b"", &sig));
        let mut bad = sig.clone();
        bad[100] ^= 1;
        assert!(!pk.verify(b"msg", b"", &bad));
        assert!(!pk.verify(b"msg", b"", &sig[..SIG_LEN - 1]));
        let mut long = sig.clone();
        long.push(0);
        assert!(!pk.verify(b"msg", b"", &long));
        assert_eq!(k.sign(b"m", &[0; 256], &[0; 32]).err(), Some(Error::ContextTooLong));
        assert!(PublicKey::from_bytes(&[0; PK_LEN - 1]).is_err());
        assert!(PrivateKey::from_bytes(&[0; 31]).is_err());
        assert_eq!(*PrivateKey::from_bytes(&[7; 32]).unwrap().to_bytes(), [7; 32]);
    }

    #[test]
    fn hedged_signing_varies_with_rnd() {
        let k = key(3);
        let a = k.sign(b"m", b"", &[1; 32]).unwrap();
        let b = k.sign(b"m", b"", &[2; 32]).unwrap();
        assert_ne!(a, b);
        assert_eq!(a, k.sign(b"m", b"", &[1; 32]).unwrap());
        assert!(k.public_key().verify(b"m", b"", &b));
    }

    /// NIST ACVP ML-DSA-87: key generation from the seed, pure hedged
    /// signatures with a context (from the expanded key ACVP gives), and
    /// verification, valid and invalid.
    #[test]
    fn nist_acvp_ml_dsa_87() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/data/nist_acvp.json")).unwrap();
        let h = |s: &serde_json::Value| crate::unhex(s.as_str().unwrap()).unwrap();
        let d = &v["mldsa87"];
        for t in d["keygen"].as_array().unwrap() {
            let seed: [u8; 32] = h(&t["seed"]).try_into().unwrap();
            assert_eq!(PrivateKey::from_seed(&seed).public_key().to_bytes(), h(&t["pk"]), "keygen tcId {}", t["tcId"]);
        }
        for t in d["siggen_hedged_pure"].as_array().unwrap() {
            let sk: [u8; EXPANDED_LEN] = h(&t["sk"]).try_into().unwrap();
            let rnd: [u8; 32] = h(&t["rnd"]).try_into().unwrap();
            assert_eq!(sign_expanded(&sk, &h(&t["context"]), &h(&t["message"]), &rnd).unwrap(), h(&t["signature"]), "siggen tcId {}", t["tcId"]);
        }
        let mut seen = (0, 0);
        for t in d["sigver_pure"].as_array().unwrap() {
            let ok = PublicKey::from_bytes(&h(&t["pk"])).is_ok_and(|k| k.verify(&h(&t["message"]), &h(&t["context"]), &h(&t["signature"])));
            assert_eq!(ok, t["testPassed"].as_bool().unwrap(), "sigver tcId {} ({})", t["tcId"], t["reason"]);
            if ok { seen.0 += 1 } else { seen.1 += 1 }
        }
        assert!(seen.0 > 0 && seen.1 > 0, "valid and invalid signatures covered");
    }
}
