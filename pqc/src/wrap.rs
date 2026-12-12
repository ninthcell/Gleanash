//! The recipient wrap of membership documents, format v4
//! single-shot HPKE base mode (RFC 9180)
//! with ML-KEM-1024, HKDF-SHA384 and AES-256-GCM ([`crate::hpke`]).
//!
//! ```text
//! rk    = ML-KEM-1024 encapsulation key (1568 bytes)        the recipient key
//! wrap  = SealBase(pkR = rk, info = "gleanash wrap v4", aad, plaintext)
//!       = enc(1568) || AES-256-GCM ciphertext(plaintext + 16)
//! ```
//!
//! - The document's own AAD (version, kind, library, epoch, issuer,
//!   recipient) is the AEAD's associated data.
//! - The sender is authenticated by the signature of the document that
//!   carries the wrap; the wrap only keeps the plaintext to the recipient.
//! - The recipient's private key is the 64-byte ML-KEM seed `d || z`.

use crate::hpke::{self, HpkeError};
use zeroize::Zeroizing;

pub use crate::hpke::{decap as mlkem_decap, encap as mlkem_encap, public_key as mlkem_public};

pub const RK_LEN: usize = hpke::EK_LEN;
pub const MLKEM_CT_LEN: usize = hpke::ENC_LEN;
pub const SK_LEN: usize = hpke::SEED_LEN;
pub const TAG_LEN: usize = hpke::TAG_LEN;
/// Bytes a wrap adds to its plaintext.
pub const OVERHEAD: usize = MLKEM_CT_LEN + TAG_LEN;

pub const INFO: &[u8] = b"gleanash wrap v4";

pub type WrapError = HpkeError;

/// Wrap `plaintext` to the recipient key `rk`. `m`: 32 fresh random bytes
/// (FIPS 203 encapsulation randomness).
pub fn seal(rk: &[u8], m: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, WrapError> {
    if rk.len() != RK_LEN {
        return Err(HpkeError::BadKey);
    }
    hpke::seal_base(rk, m, INFO, aad, plaintext)
}

/// A recipient's key: the ML-KEM-1024 seed `d || z` kept by the device.
#[derive(Clone)]
pub struct Recipient(hpke::Recipient);

impl Recipient {
    pub fn from_seed(seed: &[u8; SK_LEN]) -> Recipient {
        Recipient(hpke::Recipient::from_seed(seed))
    }

    pub fn from_bytes(sk: &[u8]) -> Option<Recipient> {
        let mut seed = Zeroizing::new([0u8; SK_LEN]);
        if sk.len() != SK_LEN {
            return None;
        }
        seed.copy_from_slice(sk);
        Some(Recipient::from_seed(&seed))
    }

    /// The recipient key `rk` (1568 bytes) that goes on the card.
    pub fn public_bytes(&self) -> [u8; RK_LEN] {
        self.0.public_bytes()
    }

    /// Open a wrap made for this recipient.
    pub fn open(&self, aad: &[u8], wrap: &[u8]) -> Result<Zeroizing<Vec<u8>>, WrapError> {
        self.0.open_base(INFO, aad, wrap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rcpt(a: u8) -> Recipient {
        Recipient::from_seed(&[a; 64])
    }

    #[test]
    fn round_trip_and_binding() {
        let r = rcpt(1);
        let rk = r.public_bytes();
        let w = seal(&rk, &[4; 32], b"aad", b"new DK").unwrap();
        assert_eq!(w.len(), OVERHEAD + 6);
        assert_eq!(&r.open(b"aad", &w).unwrap()[..], b"new DK");
        assert_eq!(r.open(b"other aad", &w).err(), Some(HpkeError::Open));
        for at in [0usize, 3, MLKEM_CT_LEN + 1, w.len() - 1] {
            let mut bad = w.clone();
            bad[at] ^= 1;
            assert!(r.open(b"aad", &bad).is_err(), "byte {at}");
        }
        assert!(r.open(b"aad", &w[..OVERHEAD - 1]).is_err());
    }

    #[test]
    fn a_wrap_opens_only_for_its_recipient() {
        let a = rcpt(1);
        let w = seal(&a.public_bytes(), &[4; 32], b"aad", b"secret").unwrap();
        assert!(rcpt(5).open(b"aad", &w).is_err());
        assert!(Recipient::from_bytes(&[1; 64]).unwrap().open(b"aad", &w).is_ok());
        assert!(Recipient::from_bytes(&[1; 63]).is_none());
    }

    /// Fixed inputs and every intermediate, for the browser and the
    /// independent check (`tools/pqc-xcheck`, Go `crypto/hpke`).
    #[test]
    fn wrap_vectors() {
        use serde_json::json;
        let seed: [u8; 64] = std::array::from_fn(|i| (i as u8).wrapping_mul(3).wrapping_add(1));
        let m: [u8; 32] = std::array::from_fn(|i| (i as u8).wrapping_mul(13).wrapping_add(5));
        let aad = b"gleanash:wrap:v4:example";
        let pt: [u8; 32] = std::array::from_fn(|i| i as u8);
        let r = Recipient::from_seed(&seed);
        let rk = r.public_bytes();
        let w = seal(&rk, &m, aad, &pt).unwrap();
        assert_eq!(&r.open(aad, &w).unwrap()[..], &pt);
        let (_, ss) = mlkem_encap(&rk, &m).unwrap();
        let v = json!({
            "comment": "Gleanash v4 recipient wrap: HPKE base mode (RFC 9180), KEM 0x0042 ML-KEM-1024, KDF 0x0002 HKDF-SHA384, AEAD 0x0002 AES-256-GCM. Hex; info and aad are UTF-8.",
            "mlkem_seed": crate::hex(&seed),
            "rk": crate::hex(&rk),
            "mlkem_m": crate::hex(&m),
            "enc": crate::hex(&w[..MLKEM_CT_LEN]),
            "ss_mlkem": crate::hex(&*ss),
            "info": String::from_utf8_lossy(INFO),
            "aad": String::from_utf8_lossy(aad),
            "plaintext": crate::hex(&pt),
            "wrap": crate::hex(&w),
        });
        crate::check_vector(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors_v4.json"), "wrap", v);
    }

    #[test]
    fn bad_inputs() {
        let rk = rcpt(1).public_bytes();
        assert_eq!(seal(&rk[..100], &[4; 32], b"", b"x").err(), Some(HpkeError::BadKey));
        let mut bad = rk;
        bad.iter_mut().for_each(|b| *b = 0xff);
        assert_eq!(seal(&bad, &[4; 32], b"", b"x").err(), Some(HpkeError::BadKey));
    }
}
