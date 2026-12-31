//! End-to-end encryption. Everything written to the library folder (and so
//! everything another device receives) is sealed here first; the phone app
//! does exactly the same with the browser's Web Crypto. Formats:
//!
//! - password key  MK  = PBKDF2-HMAC-SHA384(password, salt, iter, 32 bytes)
//! - wrapping key  KEK = HKDF-SHA384(MK, info "gleanash kek")
//!   (format v3, docs/PQC_DESIGN.md §1: SHA-384 wherever a key is derived;
//!   the content hash below stays SHA-256, a comparison value)
//! - data key      DK  = 32 random bytes, kept as seal(KEK, "gleanash:dk", DK)
//!   in the key bundle {salt, iter, wrapped_dk} (keys.json, and the synced
//!   library record so a password change reaches every device, §5.4)
//! - seal(key, aad, data) = nonce(12) ‖ AES-256-GCM(key, nonce, data, aad)
//! - record version = base64(seal(key, "gleanash:<kind>:"+id, JSON)), kind
//!   `item` / `folder` / `vault` / `meta` / `device`; items in a locked
//!   folder use the folder password's key, everything else the DK
//! - original/preview = segmented file under the item file key with AAD
//!   "gleanash:original:"+id / "gleanash:thumb:"+id (docs/FILE_FORMAT.md,
//!   `gleanash_fileseal`); files of the older one-message format
//!   seal(file key, aad, bytes) are still read, never written
//! - folder password (vault record `kid`): key = PBKDF2(password, salt, iter);
//!   check = base64(seal(key, "gleanash:lock:"+kid, "ok"))


use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use gleanash_core::merge::FolderLock;
pub use gleanash_store::KeyBundle;
use std::collections::HashMap;

pub type Key = [u8; 32];
pub const ITER: u32 = 600_000;
/// PBKDF2 iterations accepted from stored or received material (a bundle, a
/// folder lock, an archive's head): data from elsewhere must not make the key
/// derivation run for hours.
pub const MIN_ITER: u32 = 100_000;
pub const MAX_ITER: u32 = 16 * ITER;

pub fn iter_ok(iter: u32) -> bool {
    (MIN_ITER..=MAX_ITER).contains(&iter)
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system random numbers");
    b
}

pub fn b64e(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub fn b64d(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s.trim()).ok()
}

/// The content hash of an original (`gleanash_core::dedupe::content_hash`,
/// with the optimised SHA-256): base64 of SHA-256 of the plaintext bytes.
pub fn content_hash(bytes: &[u8]) -> String {
    use sha2::Digest;
    b64e(&sha2::Sha256::digest(bytes))
}

/// SHA-256 as a key (a mood board's card picture, `Session::board_thumb`).
pub fn sha256(bytes: &[u8]) -> Key {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).into()
}

pub fn key_from(b: &[u8]) -> Option<Key> {
    b.try_into().ok()
}

pub fn pbkdf2(password: &str, salt: &[u8], iter: u32) -> Key {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha384>(password.as_bytes(), salt, iter, &mut out);
    out
}

pub fn hkdf(mk: &Key, info: &str) -> Key {
    let h = hkdf::Hkdf::<sha2::Sha384>::new(None, mk);
    let mut out = [0u8; 32];
    h.expand(info.as_bytes(), &mut out).expect("32 bytes is a valid HKDF length");
    out
}

pub fn seal_with(key: &Key, aad: &str, data: &[u8], nonce: [u8; 12]) -> Vec<u8> {
    let c = Aes256Gcm::new(key.into());
    let ct = c.encrypt(Nonce::from_slice(&nonce), Payload { msg: data, aad: aad.as_bytes() }).expect("encryption");
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    out
}

pub fn seal(key: &Key, aad: &str, data: &[u8]) -> Vec<u8> {
    seal_with(key, aad, data, random::<12>())
}

pub fn open(key: &Key, aad: &str, sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 12 + 16 {
        return None;
    }
    let c = Aes256Gcm::new(key.into());
    c.decrypt(Nonce::from_slice(&sealed[..12]), Payload { msg: &sealed[12..], aad: aad.as_bytes() }).ok()
}

pub fn seal_b64(key: &Key, aad: &str, data: &[u8]) -> String {
    b64e(&seal(key, aad, data))
}

pub fn open_b64(key: &Key, aad: &str, s: &str) -> Option<Vec<u8>> {
    open(key, aad, &b64d(s)?)
}

/// Wrapping key from the password.
pub fn kek(password: &str, salt_b64: &str, iter: u32) -> Option<Key> {
    let mk = pbkdf2(password, &b64d(salt_b64)?, iter);
    Some(hkdf(&mk, "gleanash kek"))
}

/// A key bundle for the data key under a (new) password.
pub fn new_bundle(password: &str, dk: &Key) -> KeyBundle {
    let salt = b64e(&random::<16>());
    let k = kek(password, &salt, ITER).expect("fresh salt");
    KeyBundle { salt, iter: ITER, wrapped_dk: seal_b64(&k, "gleanash:dk", dk), ..Default::default() }
}

/// The AAD of a backup key wrapped for a password or sealed under a library
/// key (the web uses the same word).
pub const BK_AAD: &str = "gleanash:bk";

/// The field of the library record that holds the backup key of key epoch
/// `eid` (later than the bundle's base): `seal(DK of that epoch, BK)`, written
/// by the issuer of the rekey like the forward link `link.<eid>`.
pub fn bk_field(eid: &str) -> String {
    format!("bk.{eid}")
}

pub fn seal_bk(key: &Key, bk: &Key) -> String {
    seal_b64(key, BK_AAD, bk)
}

pub fn open_bk(key: &Key, sealed: &str) -> Option<Key> {
    key_from(&open_b64(key, BK_AAD, sealed)?)
}

/// The AAD of the backup key of a generation sealed under the library key of the epoch `eid`
/// (the manifest's `seal(DK_e, BK)`): bound to the
/// epoch id, so a seal of one epoch is not a seal of another.
pub fn bk_seal_aad(eid: &str) -> String {
    format!("{BK_AAD}:{eid}")
}

pub fn seal_bk_for(dk: &Key, eid: &str, bk: &Key) -> String {
    seal_b64(dk, &bk_seal_aad(eid), bk)
}

pub fn open_bk_for(dk: &Key, eid: &str, sealed: &str) -> Option<Key> {
    key_from(&open_b64(dk, &bk_seal_aad(eid), sealed)?)
}

/// `b` with the backup key added: `wrapped_bk` under the password (the key
/// `wrapped_dk` is under) and `bk` under the library key of the bundle's base
/// epoch `base_dk`.
pub fn bundle_with_bk(mut b: KeyBundle, password: &str, base_dk: &Key, bk: &Key) -> KeyBundle {
    let k = kek(password, &b.salt, b.iter).expect("a bundle's own salt");
    b.wrapped_bk = seal_bk(&k, bk);
    b.bk = seal_bk(base_dk, bk);
    b
}

/// The backup key a password opens from a bundle (None: wrong password, or no `wrapped_bk`).
pub fn open_bundle_bk(password: &str, b: &KeyBundle) -> Option<Key> {
    if !iter_ok(b.iter) || b.wrapped_bk.is_empty() {
        return None;
    }
    open_bk(&kek(password, &b.salt, b.iter)?, &b.wrapped_bk)
}

/// The data key, if the password is right (checked by GCM).
pub fn open_bundle(password: &str, b: &KeyBundle) -> Option<Key> {
    if !iter_ok(b.iter) {
        return None;
    }
    key_from(&open_b64(&kek(password, &b.salt, b.iter)?, "gleanash:dk", &b.wrapped_dk)?)
}

/// The AAD word of a record kind.
fn kind_word(kind: &str) -> &str {
    match kind {
        "i" => "item",
        "f" => "folder",
        "v" => "vault",
        "n" => "meta",
        "d" => "device",
        k => k,
    }
}

pub fn seal_record(key: &Key, kind: &str, id: &str, json: &[u8]) -> String {
    seal_b64(key, &format!("gleanash:{}:{id}", kind_word(kind)), json)
}

pub fn open_record(key: &Key, kind: &str, id: &str, sealed: &str) -> Option<String> {
    String::from_utf8(open_b64(key, &format!("gleanash:{}:{id}", kind_word(kind)), sealed)?).ok()
}

/// The keys this app holds right now: the data key, and the keys of folder
/// passwords entered in this session (by vault record id).
#[derive(Clone, Default)]
pub struct Keys {
    /// The library key of the current key epoch (seals every new version).
    pub dk: Key,
    pub vaults: HashMap<String, Key>,
    /// The library keys of every epoch on this device's path (§13: index =
    /// epoch number), to open versions sealed in an earlier epoch. Empty:
    /// epoch 0 only (`dk`).
    pub ring: Vec<Key>,
}

impl Keys {
    /// Library key for None (the current one).
    pub fn get(&self, kid: Option<&str>) -> Option<&Key> {
        match kid {
            None => Some(&self.dk),
            Some(k) => self.vaults.get(k),
        }
    }
    /// The key that opens a version: its folder key, or the library key of
    /// the epoch it was sealed in.
    pub fn for_version(&self, kid: Option<&str>, epoch: u32) -> Option<&Key> {
        match kid {
            None if self.ring.is_empty() => (epoch == 0).then_some(&self.dk),
            None => self.ring.get(epoch as usize),
            Some(k) => self.vaults.get(k),
        }
    }
}

/// A new folder password, for the vault record `kid`: its lock and key.
pub fn new_lock(kid: &str, password: &str) -> (FolderLock, Key) {
    let salt = random::<16>();
    let key = pbkdf2(password, &salt, ITER);
    let check = seal_b64(&key, &format!("gleanash:lock:{kid}"), b"ok");
    (FolderLock { salt: b64e(&salt), iter: ITER, check }, key)
}

/// The key of vault record `kid` if the password is right.
pub fn open_lock(kid: &str, lock: &FolderLock, password: &str) -> Option<Key> {
    if !iter_ok(lock.iter) {
        return None;
    }
    let key = pbkdf2(password, &b64d(&lock.salt)?, lock.iter);
    (open_b64(&key, &format!("gleanash:lock:{kid}"), &lock.check)? == b"ok").then_some(key)
}

/// The AAD of a file: `kind` "original" or "thumb".
pub fn file_aad(id: &str, kind: &str) -> String {
    format!("gleanash:{kind}:{id}")
}

/// Seal a small file held in memory (previews): segmented format.
pub fn seal_file(fk: &Key, id: &str, kind: &str, data: &[u8]) -> Vec<u8> {
    gleanash_fileseal::seal_bytes(fk, &file_aad(id, kind), data)
}

/// Open a file held in memory, either format.
pub fn open_file(fk_b64: &str, id: &str, kind: &str, data: &[u8]) -> Option<Vec<u8>> {
    gleanash_fileseal::open_bytes(&key_from(&b64d(fk_b64)?)?, &file_aad(id, kind), data).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixed vectors also checked by web/tests/parity.mjs with the
    /// browser's Web Crypto: both apps must produce and read the same bytes.
    #[test]
    fn matches_web_crypto() {
        let mk = pbkdf2("비밀번호 pass", b"0123456789abcdef", 1000);
        assert_eq!(b64e(&mk), VECTOR_MK);
        assert_eq!(b64e(&hkdf(&mk, "gleanash auth")), VECTOR_AUTH);
        let kek = hkdf(&mk, "gleanash kek");
        assert_eq!(b64e(&kek), VECTOR_KEK);
        let sealed = seal_with(&kek, "gleanash:item:abcd", "한글 {\"x\":1}".as_bytes(), *b"nonce-12byte");
        assert_eq!(b64e(&sealed), VECTOR_SEALED);
        assert_eq!(open(&kek, "gleanash:item:abcd", &sealed).unwrap(), "한글 {\"x\":1}".as_bytes());
        assert!(open(&kek, "gleanash:item:other", &sealed).is_none(), "a record moved to another id does not open");
    }

    #[test]
    fn bundles_records_and_locks() {
        let dk: Key = random();
        let b = new_bundle("library pw", &dk);
        assert_eq!(open_bundle("library pw", &b), Some(dk));
        assert_eq!(open_bundle("wrong", &b), None);
        let s = seal_record(&dk, "i", "item1", "사진".as_bytes());
        assert!(!s.contains("사진"));
        assert_eq!(open_record(&dk, "i", "item1", &s).as_deref(), Some("사진"));
        assert_eq!(open_record(&dk, "f", "item1", &s), None, "kind is bound");
        assert_eq!(open_record(&dk, "i", "item2", &s), None, "id is bound");
        let (lock, k) = new_lock("kid1", "pw");
        assert_eq!(open_lock("kid1", &lock, "pw"), Some(k));
        assert_eq!(open_lock("kid1", &lock, "nope"), None);
        assert_eq!(open_lock("kid2", &lock, "pw"), None, "the check names its key id");
    }

    #[test]
    fn a_bundle_carries_the_backup_key_under_the_password_and_the_library_key() {
        let (dk, bk): (Key, Key) = (random(), random());
        let b = bundle_with_bk(new_bundle("pw one", &dk), "pw one", &dk, &bk);
        assert_eq!(open_bundle("pw one", &b), Some(dk), "the library key is still wrapped as before");
        assert_eq!(open_bundle_bk("pw one", &b), Some(bk));
        assert_eq!(open_bundle_bk("pw two", &b), None);
        assert_eq!(open_bk(&dk, &b.bk), Some(bk), "a member knows it without the password");
        assert_eq!(open_bk(&random(), &b.bk), None);
        // A bundle without it (older, or none made yet) opens as before and yields no backup key.
        let plain = new_bundle("pw one", &dk);
        assert!(plain.wrapped_bk.is_empty() && plain.bk.is_empty() && open_bundle_bk("pw one", &plain).is_none());
        assert!(!serde_json::to_string(&plain).unwrap().contains("bk\":"), "an old bundle keeps its bytes"); // (a field's name: the values are random base64)
        // The same password wraps a new salt differently: another bundle, the same backup key.
        let b2 = bundle_with_bk(new_bundle("pw one", &dk), "pw one", &dk, &bk);
        assert_ne!(b.wrapped_bk, b2.wrapped_bk);
        assert_eq!(open_bundle_bk("pw one", &b2), Some(bk));
    }

    #[test]
    fn iteration_counts_out_of_range_are_refused() {
        let dk: Key = random();
        let salt = b64e(&[1; 16]);
        // Bundles and locks that would open, but for their count.
        let bundle = |iter| KeyBundle { salt: salt.clone(), iter, wrapped_dk: seal_b64(&kek("pw", &salt, iter).unwrap(), "gleanash:dk", &dk), ..Default::default() };
        let lock = |iter| FolderLock { salt: salt.clone(), iter, check: seal_b64(&pbkdf2("pw", &[1; 16], iter), "gleanash:lock:kid1", b"ok") };
        for iter in [1, MIN_ITER - 1] {
            assert_eq!(open_bundle("pw", &bundle(iter)), None, "{iter}");
            assert_eq!(open_lock("kid1", &lock(iter), "pw"), None, "{iter}");
        }
        assert_eq!(open_bundle("pw", &bundle(MIN_ITER)), Some(dk));
        assert!(open_lock("kid1", &lock(MIN_ITER), "pw").is_some());
        // Above the range: refused before deriving (this would run for minutes).
        let huge = KeyBundle { iter: u32::MAX, ..bundle(MIN_ITER) };
        assert_eq!(open_bundle("pw", &huge), None);
        assert_eq!(open_lock("kid1", &FolderLock { iter: u32::MAX, ..lock(MIN_ITER) }, "pw"), None);
        assert!(iter_ok(ITER) && iter_ok(MAX_ITER) && !iter_ok(MAX_ITER + 1));
    }

    // Filled in from the Web Crypto run (see web/tests/parity.mjs).
    const VECTOR_MK: &str = "pwRXJmO7zKSz5gam9Zfojh+1QecSwbSu+mDaUAM+sGI=";
    const VECTOR_AUTH: &str = "S5RhtGR+y3ClXM8zCJ4Hw3PCBDcLQtYhFc48sqvbsNU=";
    const VECTOR_KEK: &str = "OmUSEofVwPgaYbKL6z6HpPQ5JQocOmZi7usr9Wv30XI=";
    const VECTOR_SEALED: &str = "bm9uY2UtMTJieXRlUxb7K+EzofIgb/IHFVNWekRq1AGMiKvk69n2iahT";
}
