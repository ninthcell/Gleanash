//! Device identities and key-epoch cryptography,
//! format v4: the native half of what
//! `gleanash_core::member` leaves to the caller. The browser does the same
//! with `core.wasm` (`web/js/0-crypto.js`); both are pinned by
//! `tests/vectors.json` and `pqc/tests/vectors_v4.json`.
//!
//! Formats:
//! - identity: an ML-DSA-87 signing key (seed 32 bytes) and an ML-KEM-1024
//!   recipient key (seed `d || z` 64 bytes); 96 private bytes
//!   ([`Identity::to_bytes`]). Public keys are standard base64 (2592 and
//!   1568 bytes). Member id = `gleanash_core::member::member_id`.
//! - signatures: pure ML-DSA-87 signatures (hedged, empty context) over the
//!   UTF-8 of the canonical text the core builds, base64.
//! - wraps: one `gleanash_pqc::wrap` (HPKE base mode) per recipient (a fresh
//!   ML-KEM encapsulation each), base64. The AAD names library,
//!   epochs, issuer and member ([`Rekey::wrap_aad`], [`Admit::wrap_aad`]); an
//!   admission wraps the key ring `DK₀ ‖ … ‖ DK_E` of its path.
//! - forward link into epoch `to`: `seal(DK_prev, link_aad, DK_to)`.
//! - key ring bundle (base epoch `b > 0`): `wrapped_dk = seal(KEK, ring_aad,
//!   DK₀ ‖ … ‖ DK_b)`, KEK as for the library bundle
//!   (`HKDF-SHA384(PBKDF2-HMAC-SHA384(password), "gleanash kek")`). Base 0 is
//!   today's bundle.
//!
//! [`Rekey::wrap_aad`]: gleanash_core::member::Rekey::wrap_aad
//! [`Admit::wrap_aad`]: gleanash_core::member::Admit::wrap_aad

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use gleanash_core::member::keychain::{self, Bundle};
use gleanash_core::member::{member_id, Admit, EpochId, Rekey, SigCheck};
use gleanash_core::sha256::{b64d, b64e};
use gleanash_pqc::{sign as mldsa, wrap};
use sha2::Digest;
use std::collections::{BTreeSet, HashSet};
use std::sync::Mutex;
use zeroize::Zeroizing;

pub type Key = [u8; 32];

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system random numbers");
    b
}

// ---------------------------------------------------------------- AES / HKDF

pub fn seal_with(key: &Key, aad: &str, data: &[u8], nonce: [u8; 12]) -> String {
    let ct = Aes256Gcm::new(key.into()).encrypt(Nonce::from_slice(&nonce), Payload { msg: data, aad: aad.as_bytes() }).expect("encryption");
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    b64e(&out)
}

pub fn seal(key: &Key, aad: &str, data: &[u8]) -> String {
    seal_with(key, aad, data, random())
}

pub fn open(key: &Key, aad: &str, sealed: &str) -> Option<Vec<u8>> {
    let b = b64d(sealed)?;
    if b.len() < 28 {
        return None;
    }
    Aes256Gcm::new(key.into()).decrypt(Nonce::from_slice(&b[..12]), Payload { msg: &b[12..], aad: aad.as_bytes() }).ok()
}

pub fn hkdf(ikm: &[u8], info: &str) -> Key {
    let mut out = [0u8; 32];
    hkdf::Hkdf::<sha2::Sha384>::new(None, ikm).expand(info.as_bytes(), &mut out).expect("32 bytes");
    out
}

// ---------------------------------------------------------------- signatures

/// Signatures that verified in this process, by SHA-384 of (key, text,
/// signature): one document or card is verified once, however often the
/// tree is rebuilt (docs/PQC_DESIGN.md §4.2). Bounded; emptied when full.
static VERIFIED: Mutex<Option<HashSet<[u8; 48]>>> = Mutex::new(None);
const VERIFIED_MAX: usize = 65_536;

fn check_key(key: &str, msg: &str, sig: &str) -> [u8; 48] {
    let mut h = sha2::Sha384::new();
    for part in [key, msg, sig] {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    }
    h.finalize().into()
}

/// Verify `sig` (base64 ML-DSA-87 signature) by `key` (base64 ML-DSA-87
/// public key) over the UTF-8 of `msg`. Anything else is refused.
pub fn verify(key: &str, msg: &str, sig: &str) -> bool {
    let id = check_key(key, msg, sig);
    if VERIFIED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(&id)) {
        return true;
    }
    let (Some(k), Some(s)) = (b64d(key), b64d(sig)) else { return false };
    if !mldsa::verify(&k, msg.as_bytes(), &s) {
        return false;
    }
    let mut g = VERIFIED.lock().unwrap_or_else(|e| e.into_inner());
    let set = g.get_or_insert_with(HashSet::new);
    if set.len() >= VERIFIED_MAX {
        set.clear();
    }
    set.insert(id);
    true
}

/// The checks that verify (for `Tree::build` and friends), each distinct
/// check once.
pub fn verify_all(checks: &[SigCheck]) -> BTreeSet<SigCheck> {
    let distinct: BTreeSet<&SigCheck> = checks.iter().collect();
    distinct.into_iter().filter(|c| verify(&c.key, &c.msg, &c.sig)).cloned().collect()
}

// ---------------------------------------------------------------- wraps

/// Wrap `data` to a recipient key (base64) with fresh randomness: base64 of
/// the `gleanash_pqc::wrap` bytes.
pub fn wrap_to(rk: &str, aad: &str, data: &[u8]) -> Option<String> {
    let rk = b64d(rk)?;
    let m = Zeroizing::new(random::<32>());
    wrap::seal(&rk, &m, aad.as_bytes(), data).ok().map(|w| b64e(&w))
}

/// Fill in a drafted rekey's `wraps` (the new key for every listed member)
/// and sign it with the issuer's identity.
pub fn finish_rekey(doc: &mut Rekey, dk: &Key, issuer: &Identity) -> Option<()> {
    doc.wraps.clear();
    for c in doc.members.clone() {
        let card = c.last()?;
        let m = card.id();
        doc.wraps.insert(m.clone(), wrap_to(&card.rk, &doc.wrap_aad(&m), dk)?);
    }
    doc.sig = issuer.sign(&doc.signing_input());
    Some(())
}

/// Fill in an admission (wrap the ring for its member) and sign it.
pub fn finish_admit(a: &mut Admit, ring: &[Key], by: &Identity) -> Option<()> {
    let ring = Zeroizing::new(ring.concat());
    a.wrap = wrap_to(&a.member.last()?.rk, &a.wrap_aad(), &ring)?;
    a.sig = by.sign(&a.signing_input());
    Some(())
}

// ---------------------------------------------------------------- identity

/// Private bytes of an identity: ML-DSA-87 seed (32), ML-KEM-1024 seed (64).
pub const IDENTITY_LEN: usize = mldsa::SK_LEN + wrap::SK_LEN;

/// A device's two key pairs (kept by the desktop sealed in its app data).
#[derive(Clone)]
pub struct Identity {
    sign: mldsa::PrivateKey,
    rcpt: wrap::Recipient,
    rcpt_sk: Zeroizing<[u8; wrap::SK_LEN]>,
}

impl Identity {
    pub fn generate() -> Identity {
        let mut b = Zeroizing::new([0u8; IDENTITY_LEN]);
        getrandom::fill(&mut *b).expect("system random numbers");
        Identity::from_bytes(&*b).expect("the right length")
    }

    /// From the stored private bytes (`IDENTITY_LEN`); None if the length is
    /// wrong (identities of earlier formats are 192 bytes).
    pub fn from_bytes(b: &[u8]) -> Option<Identity> {
        if b.len() != IDENTITY_LEN {
            return None;
        }
        let sign = mldsa::PrivateKey::from_bytes(&b[..mldsa::SK_LEN]).ok()?;
        let rcpt = wrap::Recipient::from_bytes(&b[mldsa::SK_LEN..])?;
        let mut rcpt_sk = Zeroizing::new([0u8; wrap::SK_LEN]);
        rcpt_sk.copy_from_slice(&b[mldsa::SK_LEN..]);
        Some(Identity { sign, rcpt, rcpt_sk })
    }

    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(IDENTITY_LEN));
        out.extend_from_slice(&*self.sign.to_bytes());
        out.extend_from_slice(&*self.rcpt_sk);
        out
    }

    pub fn sign_public(&self) -> String {
        b64e(&self.sign.public_key().to_bytes())
    }

    pub fn rk_public(&self) -> String {
        b64e(&self.rcpt.public_bytes())
    }

    pub fn member_id(&self) -> String {
        member_id(&self.sign_public()).expect("own key")
    }

    /// Base64 ML-DSA-87 signature over the UTF-8 of `msg`, hedged with fresh
    /// randomness.
    pub fn sign(&self, msg: &str) -> String {
        self.sign_with(msg, &random())
    }

    /// The same with a given `rnd` (vectors).
    pub fn sign_with(&self, msg: &str, rnd: &[u8; 32]) -> String {
        b64e(&self.sign.sign(msg.as_bytes(), b"", rnd).expect("an empty context"))
    }

    /// Open a wrap made for me.
    pub fn unwrap(&self, sealed: &str, aad: &str) -> Option<Zeroizing<Vec<u8>>> {
        self.rcpt.open(aad.as_bytes(), &b64d(sealed)?).ok()
    }

    /// My new key from a rekey that lists me.
    pub fn unwrap_rekey(&self, doc: &Rekey) -> Option<Key> {
        let m = self.member_id();
        let raw = self.unwrap(doc.wraps.get(&m)?, &doc.wrap_aad(&m))?;
        raw[..].try_into().ok()
    }

    /// The key ring from an admission of me.
    pub fn unwrap_admit(&self, a: &Admit) -> Option<Vec<Key>> {
        let raw = self.unwrap(&a.wrap, &a.wrap_aad())?;
        (raw.len() % 32 == 0 && !raw.is_empty()).then(|| raw.chunks(32).map(|c| c.try_into().unwrap()).collect())
    }
}

// ---------------------------------------------------------------- key chain (§13.7)

pub fn seal_link(prev: &Key, lib: &str, to: &EpochId, dk: &Key) -> String {
    seal(prev, &keychain::link_aad(lib, to), dk)
}

pub fn open_link(prev: &Key, lib: &str, to: &EpochId, sealed: &str) -> Option<Key> {
    open(prev, &keychain::link_aad(lib, to), sealed)?.try_into().ok()
}

pub fn kek(password: &str, salt_b64: &str, iter: u32) -> Option<Key> {
    let mut mk = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha384>(password.as_bytes(), &b64d(salt_b64)?, iter, &mut mk);
    Some(hkdf(&mk, "gleanash kek"))
}

/// A bundle for the ring of keys on the path to `base` (oldest first) under
/// a password. Base 0 gives today's bundle.
pub fn ring_bundle_with(password: &str, lib: &str, base: &EpochId, ring: &[Key], salt: [u8; 16], iter: u32, nonce: [u8; 12]) -> Bundle {
    let salt = b64e(&salt);
    let k = kek(password, &salt, iter).expect("fresh salt");
    Bundle { e: base.n, eid: base.id.clone(), salt, iter, wrapped_dk: seal_with(&k, &keychain::ring_aad(lib, base), &ring.concat(), nonce), ..Default::default() }
}

pub fn ring_bundle(password: &str, lib: &str, base: &EpochId, ring: &[Key], iter: u32) -> Bundle {
    ring_bundle_with(password, lib, base, ring, random(), iter, random())
}

/// The ring (oldest first) if the password is right.
pub fn open_ring(password: &str, lib: &str, b: &Bundle) -> Option<Vec<Key>> {
    let raw = open(&kek(password, &b.salt, b.iter)?, &keychain::ring_aad(lib, &b.base()), &b.wrapped_dk)?;
    (raw.len() == 32 * (b.e as usize + 1)).then(|| raw.chunks(32).map(|c| c.try_into().unwrap()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gleanash_core::member::{bound_lib_id, cert_input, Card, Cert, Chain, Tree};
    use gleanash_core::VClock;
    use std::collections::BTreeMap;

    fn card(lib: &str, me: &Identity, by: &Identity, epoch: &EpochId, at: u64) -> Card {
        let (sign, rk) = (me.sign_public(), me.rk_public());
        let sig = by.sign(&cert_input(lib, &sign, &rk, &by.member_id(), epoch, at));
        Card { sign, rk, cert: Cert { by: by.member_id(), epoch: epoch.clone(), at, sig } }
    }

    #[test]
    fn identity_round_trip_signs_and_wraps() {
        let a = Identity::generate();
        let b = Identity::generate();
        let a2 = Identity::from_bytes(&a.to_bytes()).unwrap();
        assert_eq!((a2.sign_public(), a2.rk_public()), (a.sign_public(), a.rk_public()));
        assert_eq!(a.member_id().len(), 64);
        assert!(Identity::from_bytes(&a.to_bytes()[1..]).is_none());
        let s = a.sign("hello");
        assert!(verify(&a.sign_public(), "hello", &s));
        assert!(verify(&a.sign_public(), "hello", &s), "the cached answer");
        assert!(!verify(&a.sign_public(), "hellO", &s));
        assert!(!verify(&b.sign_public(), "hello", &s));
        assert!(!verify(&a.rk_public(), "hello", &s), "a recipient key is not a signing key");
        let w = wrap_to(&b.rk_public(), "aad", b"the data key").unwrap();
        assert_eq!(b.unwrap(&w, "aad").as_deref().map(|v| &v[..]), Some(&b"the data key"[..]));
        assert!(b.unwrap(&w, "other").is_none());
        assert!(a.unwrap(&w, "aad").is_none());
    }

    #[test]
    fn rekey_and_admit_pass_the_core_tree() {
        let a = Identity::generate();
        let b = Identity::generate();
        let c = Identity::generate();
        let lib = bound_lib_id(&a.sign_public()).unwrap();
        let g = EpochId::genesis();
        let root = card(&lib, &a, &a, &g, 1);
        let mut members = BTreeMap::new();
        members.insert(a.member_id(), vec![root.clone()]);
        members.insert(b.member_id(), vec![root.clone(), card(&lib, &b, &a, &g, 2)]);
        members.insert(c.member_id(), vec![root.clone(), card(&lib, &c, &a, &g, 3)]);
        let removed: BTreeSet<String> = [c.member_id()].into_iter().collect();
        let mut doc = Rekey::draft(&lib, &g, &a.member_id(), 3, &VClock::new(), &members, &removed);
        finish_rekey(&mut doc, &[9u8; 32], &a).unwrap();
        assert_eq!(b.unwrap_rekey(&doc), Some([9u8; 32]));
        assert_eq!(a.unwrap_rekey(&doc), Some([9u8; 32]));
        assert_eq!(c.unwrap_rekey(&doc), None, "no wrap for the removed member");
        // Swapping two members' wraps after signing: refused, and neither opens.
        let mut swapped = doc.clone();
        let (wa, wb) = (doc.wraps[&a.member_id()].clone(), doc.wraps[&b.member_id()].clone());
        swapped.wraps.insert(a.member_id(), wb);
        swapped.wraps.insert(b.member_id(), wa);
        assert!(b.unwrap_rekey(&swapped).is_none());
        let ok = verify_all(&Tree::checks(&[swapped.clone()], &[]));
        assert_eq!(Tree::build(&lib, &[swapped], &[], &ok).rejected.values().next().map(String::as_str), Some("signature"));

        let ok = verify_all(&doc.checks());
        let tree = Tree::build(&lib, &[doc.clone()], &[], &ok);
        assert!(tree.rejected.is_empty(), "{:?}", tree.rejected);
        let n = doc.epoch();
        let admitted: Chain = vec![root.clone(), card(&lib, &c, &a, &n, 4)];
        let mut ad = Admit { lib: lib.clone(), epoch: n.clone(), member: admitted, ..Default::default() };
        finish_admit(&mut ad, &[[1u8; 32], [9u8; 32]], &a).unwrap();
        assert_eq!(c.unwrap_admit(&ad), Some(vec![[1u8; 32], [9u8; 32]]));
        assert!(b.unwrap_admit(&ad).is_none());
        let mut checks = doc.checks();
        checks.extend(ad.checks());
        let ok = verify_all(&checks);
        let tree = Tree::build(&lib, &[doc], &[ad], &ok);
        assert!(tree.admits.get(&n.id).is_some_and(|m| m.contains_key(&c.member_id())));
    }

    /// Another root key gives another library id; a card signed by it is not
    /// anchored.
    #[test]
    fn a_root_with_another_key_is_refused() {
        let a = Identity::generate();
        let lib = bound_lib_id(&a.sign_public()).unwrap();
        let mut sk = a.to_bytes();
        sk[0] ^= 1; // the ML-DSA seed
        let other = Identity::from_bytes(&sk).unwrap();
        assert_eq!(other.rk_public(), a.rk_public(), "only the signing key differs");
        assert_ne!(bound_lib_id(&other.sign_public()).unwrap(), lib);
        let g = EpochId::genesis();
        let fake_root = card(&lib, &other, &other, &g, 1);
        let ok = verify_all(&gleanash_core::member::chain_checks(&lib, &[fake_root.clone()]));
        assert!(!gleanash_core::member::chain_ok(&lib, &[fake_root], &ok));
        assert!(!verify(&a.sign_public(), "t", &other.sign("t")));
    }
}
