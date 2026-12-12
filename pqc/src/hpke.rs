//! HPKE (RFC 9180) with the ML-KEM-1024 KEM of draft-ietf-hpke-pq (KEM id
//! `0x0042`), HKDF-SHA384 (KDF `0x0002`), and either AES-256-GCM (AEAD
//! `0x0002`, the recipient wrap) or export-only (AEAD `0xFFFF`, the
//! handshake). Only what Gleanash calls: single-shot base-mode seal/open
//! and the psk-mode key schedule with the secret export interface.
//!
//! The ML-KEM KEM of the draft adds nothing to ML-KEM: `enc` is the
//! ciphertext and the HPKE shared secret is the ML-KEM shared secret. A
//! private key is the FIPS 203 seed `d || z` (64 bytes). `DeriveKeyPair`
//! (SHAKE256) is not used: keys come from fresh random seeds.
//!
//! No randomness is read here (see the crate docs): the encapsulation
//! randomness `m` is the caller's. `tests` checks every byte against the
//! independent `hpke` crate.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use libcrux_ml_kem::mlkem1024 as kem;
use sha2::Sha384;
use zeroize::Zeroizing;

pub const KEM_ID: u16 = 0x0042;
pub const KDF_ID: u16 = 0x0002;
/// AES-256-GCM.
pub const AEAD_AES256GCM: u16 = 0x0002;
/// Export-only (RFC 9180 §5.3): no AEAD keys, only `Export`.
pub const AEAD_EXPORT_ONLY: u16 = 0xFFFF;

pub const EK_LEN: usize = 1568;
pub const ENC_LEN: usize = 1568;
pub const SEED_LEN: usize = 64;
pub const TAG_LEN: usize = 16;
const NH: usize = 48;

pub const MODE_BASE: u8 = 0x00;
pub const MODE_PSK: u8 = 0x01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HpkeError {
    /// A public key that is not a valid ML-KEM-1024 encapsulation key.
    BadKey,
    Malformed,
    /// The AEAD did not open.
    Open,
}

fn suite_id(aead: u16) -> [u8; 10] {
    let mut s = [0u8; 10];
    s[..4].copy_from_slice(b"HPKE");
    s[4..6].copy_from_slice(&KEM_ID.to_be_bytes());
    s[6..8].copy_from_slice(&KDF_ID.to_be_bytes());
    s[8..10].copy_from_slice(&aead.to_be_bytes());
    s
}

/// `LabeledExtract(salt, label, ikm)`; an empty salt is HKDF's all-zero salt.
fn labeled_extract(aead: u16, salt: &[u8], label: &[u8], ikm: &[u8]) -> Zeroizing<[u8; NH]> {
    let mut input = Zeroizing::new(Vec::with_capacity(7 + 10 + label.len() + ikm.len()));
    input.extend_from_slice(b"HPKE-v1");
    input.extend_from_slice(&suite_id(aead));
    input.extend_from_slice(label);
    input.extend_from_slice(ikm);
    let (prk, _) = Hkdf::<Sha384>::extract(Some(salt), &input);
    let mut out = Zeroizing::new([0u8; NH]);
    out.copy_from_slice(&prk);
    out
}

/// `LabeledExpand(prk, label, info, L)`.
fn labeled_expand(aead: u16, prk: &[u8; NH], label: &[u8], info: &[u8], out: &mut [u8]) {
    let mut li = Vec::with_capacity(2 + 7 + 10 + label.len() + info.len());
    li.extend_from_slice(&(out.len() as u16).to_be_bytes());
    li.extend_from_slice(b"HPKE-v1");
    li.extend_from_slice(&suite_id(aead));
    li.extend_from_slice(label);
    li.extend_from_slice(info);
    Hkdf::<Sha384>::from_prk(prk).expect("Nh bytes").expand(&li, out).expect("at most 255 * Nh");
}

/// What `KeySchedule` gives: the AEAD key and base nonce (zero for
/// export-only) and the exporter secret.
pub struct Context {
    aead: u16,
    key: Zeroizing<[u8; 32]>,
    base_nonce: [u8; 12],
    exporter_secret: Zeroizing<[u8; NH]>,
}

impl Context {
    /// `Context.Export(exporter_context, L)`.
    pub fn export(&self, exporter_context: &[u8], out: &mut [u8]) {
        labeled_expand(self.aead, &self.exporter_secret, b"sec", exporter_context, out);
    }

    /// The first `Seal` of the context (sequence number 0).
    fn seal(&self, aad: &[u8], pt: &[u8]) -> Result<Vec<u8>, HpkeError> {
        Aes256Gcm::new((&*self.key).into())
            .encrypt(Nonce::from_slice(&self.base_nonce), Payload { msg: pt, aad })
            .map_err(|_| HpkeError::Open)
    }

    fn open(&self, aad: &[u8], ct: &[u8]) -> Result<Zeroizing<Vec<u8>>, HpkeError> {
        Aes256Gcm::new((&*self.key).into())
            .decrypt(Nonce::from_slice(&self.base_nonce), Payload { msg: ct, aad })
            .map(Zeroizing::new)
            .map_err(|_| HpkeError::Open)
    }
}

/// `KeySchedule(mode, shared_secret, info, psk, psk_id)` (RFC 9180 §5.1).
/// Base mode takes an empty `psk` and `psk_id`; psk mode needs both.
pub fn key_schedule(aead: u16, mode: u8, shared_secret: &[u8], info: &[u8], psk: &[u8], psk_id: &[u8]) -> Context {
    debug_assert!(mode == MODE_BASE && psk.is_empty() && psk_id.is_empty() || mode == MODE_PSK && !psk.is_empty() && !psk_id.is_empty());
    let psk_id_hash = labeled_extract(aead, b"", b"psk_id_hash", psk_id);
    let info_hash = labeled_extract(aead, b"", b"info_hash", info);
    let mut ksc = Vec::with_capacity(1 + 2 * NH);
    ksc.push(mode);
    ksc.extend_from_slice(&*psk_id_hash);
    ksc.extend_from_slice(&*info_hash);
    let secret = labeled_extract(aead, shared_secret, b"secret", psk);
    let mut key = Zeroizing::new([0u8; 32]);
    let mut base_nonce = [0u8; 12];
    if aead != AEAD_EXPORT_ONLY {
        labeled_expand(aead, &secret, b"key", &ksc, &mut *key);
        labeled_expand(aead, &secret, b"base_nonce", &ksc, &mut base_nonce);
    }
    let mut exporter_secret = Zeroizing::new([0u8; NH]);
    labeled_expand(aead, &secret, b"exp", &ksc, &mut *exporter_secret);
    Context { aead, key, base_nonce, exporter_secret }
}

/// The FIPS 203 encoding of an expanded decapsulation key.
const DK_LEN: usize = 3168;
type Dk = crate::Secret<DK_LEN>;

/// The expanded decapsulation key (wiped when dropped) and the
/// encapsulation key of a seed `d || z`.
fn pair(seed: &[u8; SEED_LEN]) -> (Dk, [u8; EK_LEN]) {
    let (sk, pk) = kem::generate_key_pair(*seed).into_parts();
    let mut sk: [u8; DK_LEN] = sk.into();
    let mut dk = Dk::new();
    dk.copy_from_slice(&sk);
    zeroize::Zeroize::zeroize(&mut sk);
    (dk, pk.into())
}

/// The encapsulation key (public key) of a seed `d || z`.
pub fn public_key(seed: &[u8; SEED_LEN]) -> [u8; EK_LEN] {
    pair(seed).1
}

/// `Encap(pkR)` with the FIPS 203 randomness `m`: `(enc, shared_secret)`.
/// An invalid key (FIPS 203 encapsulation key check) is `BadKey`.
pub fn encap(pk: &[u8], m: &[u8; 32]) -> Result<([u8; ENC_LEN], Zeroizing<[u8; 32]>), HpkeError> {
    let pk = kem::MlKem1024PublicKey::try_from(pk).map_err(|_| HpkeError::BadKey)?;
    if !kem::validate_public_key(&pk) {
        return Err(HpkeError::BadKey);
    }
    let (ct, ss) = kem::encapsulate(&pk, *m);
    Ok((*ct.as_slice(), Zeroizing::new(ss)))
}

/// `Decap(enc, skR)`. A wrong `enc` of the right length gives another
/// (implicit-rejection) secret, never an error.
pub fn decap(seed: &[u8; SEED_LEN], enc: &[u8]) -> Result<Zeroizing<[u8; 32]>, HpkeError> {
    decap_with(&pair(seed).0, enc)
}

fn decap_with(dk: &[u8; DK_LEN], enc: &[u8]) -> Result<Zeroizing<[u8; 32]>, HpkeError> {
    let c = kem::MlKem1024Ciphertext::try_from(enc).map_err(|_| HpkeError::Malformed)?;
    let sk = kem::MlKem1024PrivateKey::from(dk);
    Ok(Zeroizing::new(kem::decapsulate(&sk, &c)))
}

/// Single-shot `SealBase(pkR, info, aad, pt)` with AES-256-GCM:
/// `enc(1568) || ciphertext(pt + 16)`.
pub fn seal_base(pk: &[u8], m: &[u8; 32], info: &[u8], aad: &[u8], pt: &[u8]) -> Result<Vec<u8>, HpkeError> {
    let (enc, ss) = encap(pk, m)?;
    let ctx = key_schedule(AEAD_AES256GCM, MODE_BASE, &*ss, info, b"", b"");
    let ct = ctx.seal(aad, pt)?;
    let mut out = Vec::with_capacity(ENC_LEN + ct.len());
    out.extend_from_slice(&enc);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// A recipient's ML-KEM-1024 key, kept expanded.
#[derive(Clone)]
pub struct Recipient {
    dk: Dk,
    public: [u8; EK_LEN],
}

impl Recipient {
    pub fn from_seed(seed: &[u8; SEED_LEN]) -> Recipient {
        let (dk, public) = pair(seed);
        Recipient { dk, public }
    }

    pub fn public_bytes(&self) -> [u8; EK_LEN] {
        self.public
    }

    /// `Decap(enc, skR)` with this key.
    pub fn decap(&self, enc: &[u8]) -> Result<Zeroizing<[u8; 32]>, HpkeError> {
        decap_with(&self.dk, enc)
    }

    /// Single-shot `OpenBase(enc, skR, info, aad, ct)` of what [`seal_base`] made.
    pub fn open_base(&self, info: &[u8], aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, HpkeError> {
        if sealed.len() < ENC_LEN + TAG_LEN {
            return Err(HpkeError::Malformed);
        }
        let ss = decap_with(&self.dk, &sealed[..ENC_LEN])?;
        key_schedule(AEAD_AES256GCM, MODE_BASE, &*ss, info, b"", b"").open(aad, &sealed[ENC_LEN..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::hpke::{aead::AesGcm256, kdf::HkdfSha384, kem::MlKem1024 as HMlKem, Deserializable, OpModeR, OpModeS, Serializable};
    use ::hpke::rand_core::{TryCryptoRng, TryRng};

    /// Hands out fixed bytes: the `hpke` crate draws exactly the 32-byte `m`
    /// for an ML-KEM encapsulation, so it encapsulates as we do.
    struct Fixed(Vec<u8>);
    impl TryRng for Fixed {
        type Error = core::convert::Infallible;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            unreachable!()
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            unreachable!()
        }
        fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
            assert!(self.0.len() >= dst.len(), "asked for more than the fixed bytes");
            let rest = self.0.split_off(dst.len());
            dst.copy_from_slice(&self.0);
            self.0 = rest;
            Ok(())
        }
    }
    impl TryCryptoRng for Fixed {}

    fn seed(k: u8) -> [u8; 64] {
        std::array::from_fn(|i| (i as u8).wrapping_mul(k).wrapping_add(1))
    }

    /// Base mode seal against the `hpke` crate, both directions.
    #[test]
    fn base_mode_matches_the_hpke_crate() {
        let s = seed(3);
        let r = Recipient::from_seed(&s);
        let m = [0x5au8; 32];
        let ours = seal_base(&r.public_bytes(), &m, b"info", b"aad", b"plaintext of 32 bytes, near DK..").unwrap();

        let pk = <HMlKem as ::hpke::Kem>::PublicKey::from_bytes(&r.public_bytes()).unwrap();
        let (enc, ct) = ::hpke::single_shot_seal_with_rng::<AesGcm256, HkdfSha384, HMlKem>(
            &OpModeS::Base, &pk, b"info", b"plaintext of 32 bytes, near DK..", b"aad", &mut Fixed(m.to_vec()),
        ).unwrap();
        let mut theirs = enc.to_bytes().to_vec();
        theirs.extend_from_slice(&ct);
        assert_eq!(ours, theirs);

        let sk = <HMlKem as ::hpke::Kem>::PrivateKey::from_bytes(&s).unwrap();
        let enc2 = <HMlKem as ::hpke::Kem>::EncappedKey::from_bytes(&ours[..ENC_LEN]).unwrap();
        let pt = ::hpke::single_shot_open::<AesGcm256, HkdfSha384, HMlKem>(&OpModeR::Base, &sk, &enc2, b"info", &ours[ENC_LEN..], b"aad").unwrap();
        assert_eq!(pt, b"plaintext of 32 bytes, near DK..");
        assert_eq!(&r.open_base(b"info", b"aad", &ours).unwrap()[..], b"plaintext of 32 bytes, near DK..");
    }

    /// Psk mode, export-only, against the `hpke` crate.
    #[test]
    fn psk_export_only_matches_the_hpke_crate() {
        use ::hpke::aead::ExportOnlyAead;
        let s = seed(7);
        let pk_bytes = public_key(&s);
        let m = [0x33u8; 32];
        let psk = [0x44u8; 48];
        let (enc, ss) = encap(&pk_bytes, &m).unwrap();
        let ctx = key_schedule(AEAD_EXPORT_ONLY, MODE_PSK, &*ss, b"info", &psk, b"psk id");
        let mut ours = [0u8; 48];
        ctx.export(b"exporter context", &mut ours);

        let pk = <HMlKem as ::hpke::Kem>::PublicKey::from_bytes(&pk_bytes).unwrap();
        let mode = OpModeS::Psk(::hpke::PskBundle::new(&psk, b"psk id").unwrap());
        let (enc2, sctx) = ::hpke::setup_sender_with_rng::<ExportOnlyAead, HkdfSha384, HMlKem>(&mode, &pk, b"info", &mut Fixed(m.to_vec())).unwrap();
        assert_eq!(enc2.to_bytes().as_slice(), &enc[..]);
        let mut theirs = [0u8; 48];
        sctx.export(b"exporter context", &mut theirs).unwrap();
        assert_eq!(ours, theirs);

        let ss_r = decap(&s, &enc).unwrap();
        assert_eq!(*ss_r, *ss);
    }

    #[test]
    fn bad_inputs() {
        let r = Recipient::from_seed(&seed(3));
        assert_eq!(seal_base(&r.public_bytes()[..100], &[1; 32], b"", b"", b"x").err(), Some(HpkeError::BadKey));
        let mut bad = r.public_bytes();
        bad.iter_mut().for_each(|b| *b = 0xff);
        assert_eq!(seal_base(&bad, &[1; 32], b"", b"", b"x").err(), Some(HpkeError::BadKey));
        let w = seal_base(&r.public_bytes(), &[1; 32], b"i", b"a", b"x").unwrap();
        assert_eq!(r.open_base(b"i", b"a", &w[..ENC_LEN + TAG_LEN - 1]).err(), Some(HpkeError::Malformed));
        assert_eq!(r.open_base(b"j", b"a", &w).err(), Some(HpkeError::Open));
        assert_eq!(r.open_base(b"i", b"b", &w).err(), Some(HpkeError::Open));
        let mut t = w.clone();
        t[10] ^= 1;
        assert_eq!(r.open_base(b"i", b"a", &t).err(), Some(HpkeError::Open));
    }

    /// NIST ACVP ML-KEM-1024 (FIPS 203): key generation from `d || z`,
    /// encapsulation with `m`, decapsulation (implicit rejection included).
    #[test]
    fn nist_acvp_ml_kem_1024() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/data/nist_acvp.json")).unwrap();
        let h = |s: &serde_json::Value| crate::unhex(s.as_str().unwrap()).unwrap();
        let k = &v["mlkem1024"];
        for t in k["keygen"].as_array().unwrap() {
            let mut seed = [0u8; 64];
            seed[..32].copy_from_slice(&h(&t["d"]));
            seed[32..].copy_from_slice(&h(&t["z"]));
            assert_eq!(public_key(&seed).to_vec(), h(&t["ek"]), "keygen tcId {}", t["tcId"]);
        }
        for t in k["encap"].as_array().unwrap() {
            let m: [u8; 32] = h(&t["m"]).try_into().unwrap();
            let (c, ss) = encap(&h(&t["ek"]), &m).unwrap();
            assert_eq!(c.to_vec(), h(&t["c"]), "encap tcId {}", t["tcId"]);
            assert_eq!(ss.to_vec(), h(&t["k"]), "encap tcId {}", t["tcId"]);
        }
        let mut seen = (0, 0);
        for t in k["decap"].as_array().unwrap() {
            let dk: [u8; DK_LEN] = h(&t["dk"]).try_into().unwrap();
            let ss = decap_with(&dk, &h(&t["c"])).unwrap();
            assert_eq!(ss.to_vec(), h(&t["k"]), "decap tcId {} ({})", t["tcId"], t["reason"]);
            if t["testPassed"].as_bool().unwrap() { seen.0 += 1 } else { seen.1 += 1 }
        }
        assert!(seen.0 > 0 && seen.1 > 0, "valid and modified ciphertexts covered");
    }
}
