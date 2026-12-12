//! Device membership and key epochs: 연결 끊기, disconnecting a device
//! format v4.
//!
//! Every device has an identity (an ML-DSA-87 signing key and an
//! ML-KEM-1024 recipient key; the private keys
//! never leave it) and a [`Card`]: its two public keys and a [`Cert`], the
//! introduction signed by the device that admitted it (a root signs its
//! own). A member id is SHA-384 of the signing key (256 bits). Removing a
//! device issues a self-verifying [`Rekey`] document that wraps a fresh
//! library key (the next key epoch) to every remaining member; see [`Tree`]
//! for how competing documents are validated and [`choose`]n between,
//! [`carry`] for what a follower keeps across, and [`keychain`] for the
//! password-wrapped key bundle with its forward links.
//!
//! **Documents name cards by hash.** A [`Rekey`] or [`Admit`] holds the
//! chains it lists (resolved, as the tree needs them), but its signed text
//! names each card only by its [`Card::hash`]. On the wire and in pairing
//! bundles the documents travel as [`RekeyRef`] / [`AdmitRef`] inside a
//! [`DocSet`] that carries every card once; the receiver resolves the hashes
//! against the cards it has ([`DocSet::unpack`]) and holds a document whose
//! cards have not arrived yet. The signed text of a resolved document and of
//! its reference form is the same string, so the signature covers the cards.
//!
//! As the rest of the core this is pure logic. Cryptography is the caller's:
//! the core says what must be verified ([`SigCheck`]s, the canonical text
//! each signature covers, the AAD of each wrap) and takes the results back
//! as a [`Verified`] set, the same hand-off as decryption in `wasm/` (Web
//! Crypto is asynchronous and keeps keys non-extractable).
//!
//! Formats (implemented by `ident/`, `gleanash-pqc` and
//! `web/js/1e-member.js`): keys are standard base64 (signing key 2592 bytes,
//! recipient key 1568 bytes), signatures base64 ML-DSA-87 signatures over the
//! UTF-8 of a canonical text (`gleanash <tag> v4\n` + compact JSON with a
//! fixed field order), see [`cert_input`], [`device_input`],
//! [`Rekey::signing_input`], [`Admit::signing_input`].

pub mod carry;
pub mod keychain;

use crate::sha256::{b64d, hex, sha384};
use crate::vclock::VClock;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The format of documents, cards and ids made here.
pub const FORMAT: u8 = 4;
/// Bytes of a signing key (ML-DSA-87).
pub const SIGN_KEY_LEN: usize = 2592;
/// Bytes of a recipient key (ML-KEM-1024 encapsulation key).
pub const RECIPIENT_KEY_LEN: usize = 1568;

/// 64 lowercase hex characters: SHA-384 of a label and the raw signing key,
/// first 32 bytes.
pub type MemberId = String;

/// 64 lowercase hex characters: [`Card::hash`].
pub type CardHash = String;

fn sha384_parts(parts: &[&[u8]]) -> [u8; 48] {
    let mut v = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
    for p in parts {
        v.extend_from_slice(p);
    }
    sha384(&v)
}

/// A key epoch: its number and the id of the rekey document that opened it
/// (empty for epoch 0). Two rekeys from the same epoch open two different
/// epochs with the same number (branches, §13.6); the id tells them apart.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EpochId {
    pub n: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
}

impl EpochId {
    pub fn genesis() -> EpochId {
        EpochId::default()
    }
    /// The tree key of this epoch ("" for epoch 0).
    pub fn key(&self) -> &str {
        &self.id
    }
    /// Its fingerprint in replica labels ([`crate::store::epoch_fp`]; "" for epoch 0).
    pub fn fp(&self) -> String {
        crate::store::epoch_fp(&self.id)
    }
}

/// The fingerprints of a path of epochs (from epoch 0), by number, for
/// [`crate::Replica::set_epoch`] (VERIFY_FINDINGS G4).
pub fn path_fps(path: &[EpochId]) -> BTreeMap<u32, String> {
    path.iter().filter(|e| e.n > 0).map(|e| (e.n, e.fp())).collect()
}

/// An introduction: `by` vouches for a card's keys in `epoch` at `at` (ms).
/// A root's certificate is signed by itself (`by` = its own id, epoch 0).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cert {
    pub by: MemberId,
    pub epoch: EpochId,
    pub at: u64,
    pub sig: String,
}

/// A device identity as others see it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    /// ML-DSA-87 signing public key (verifies its signatures; names it).
    pub sign: String,
    /// ML-KEM-1024 recipient key (receives wrapped library keys).
    pub rk: String,
    pub cert: Cert,
}

impl Card {
    pub fn id(&self) -> MemberId {
        member_id(&self.sign).unwrap_or_default()
    }
    /// The name documents use for this card: SHA-384 of a label and the
    /// card's canonical JSON (fixed field order, the signature included),
    /// first 32 bytes.
    ///
    /// Memoized per thread: a tree build names each card many times. The
    /// memo is keyed by the certificate signature but a hit is used only
    /// when the whole card is equal, so a card can never take another card's
    /// hash.
    pub fn hash(&self) -> CardHash {
        thread_local! {
            static MEMO: std::cell::RefCell<std::collections::HashMap<String, (Card, CardHash)>> = std::cell::RefCell::new(std::collections::HashMap::new());
        }
        const MEMO_MAX: usize = 4096;
        if let Some(h) = MEMO.with(|m| m.borrow().get(&self.cert.sig).filter(|(c, _)| c == self).map(|(_, h)| h.clone())) {
            return h;
        }
        let json = serde_json::to_string(self).unwrap_or_default();
        let h = hex(&sha384_parts(&[b"gleanash card v4\n", json.as_bytes()])[..32]);
        MEMO.with(|m| {
            let mut m = m.borrow_mut();
            if m.len() >= MEMO_MAX {
                m.clear();
            }
            m.insert(self.cert.sig.clone(), (self.clone(), h.clone()));
        });
        h
    }
}

/// A member's chain of cards from a root down to itself; each card's
/// certificate is signed by the previous card's key.
pub type Chain = Vec<Card>;

/// The member id of a signing key (None if it is not a base64 ML-DSA-87 key).
pub fn member_id(sign: &str) -> Option<MemberId> {
    let raw = b64d(sign)?;
    (raw.len() == SIGN_KEY_LEN).then(|| hex(&sha384_parts(&[b"gleanash member id v4", &raw])[..32]))
}

/// Is this a recipient key (base64, ML-KEM-1024)?
pub fn recipient_key_ok(rk: &str) -> bool {
    b64d(rk).is_some_and(|r| r.len() == RECIPIENT_KEY_LEN)
}

fn canon<T: Serialize>(tag: &str, body: &T) -> String {
    format!("gleanash {tag} v4\n{}", serde_json::to_string(body).unwrap_or_default())
}

/// The text a certificate signs.
pub fn cert_input(lib: &str, sign: &str, rk: &str, by: &str, epoch: &EpochId, at: u64) -> String {
    #[derive(Serialize)]
    struct B<'a> {
        lib: &'a str,
        sign: &'a str,
        rk: &'a str,
        by: &'a str,
        epoch: &'a EpochId,
        at: u64,
    }
    canon("cert", &B { lib, sign, rk, by, epoch, at })
}

/// The text a member signs to claim a replica device id as its own (field
/// `msig` of the device record, kind `d`), so the device list can show which
/// member wrote under which replica id without trusting the (writable)
/// record. Optional: following a rekey no longer depends on it ([`carry`]
/// replays only a device's own log).
pub fn device_input(lib: &str, device: &str, member: &str) -> String {
    #[derive(Serialize)]
    struct B<'a> {
        lib: &'a str,
        device: &'a str,
        member: &'a str,
    }
    canon("device", &B { lib, device, member })
}

/// The text a re-pairing device MACs with the library's epoch-0 PSK (every
/// device that ever had a key of the library holds it): the pairing session
/// (the code's room and the two random peer ids in it) and the keys asking
/// to come back, so a proof says nothing in another session or for other
/// keys (docs/PROTOCOL.md §9.4).
pub fn repair_input(lib: &str, room: &str, offer: &str, join: &str, sign: &str, rk: &str, chain: &[Card]) -> String {
    #[derive(Serialize)]
    struct B<'a> {
        lib: &'a str,
        room: &'a str,
        offer: &'a str,
        join: &'a str,
        sign: &'a str,
        rk: &'a str,
        chain: &'a [CardHash],
    }
    canon("repair", &B { lib, room, offer, join, sign, rk, chain: &hashes(chain) })
}

/// The chain a re-pairing device may show: a certified one ([`chain_ok`]),
/// or a single self-signed card, which is what a restored backup has (its
/// identity is new; the key proof is what lets it in). Either way the last
/// card binds the two keys.
pub fn repair_chain_ok(lib: &str, chain: &[Card], ok: &dyn Verified) -> bool {
    if chain_ok(lib, chain, ok) {
        return true;
    }
    let [c] = chain else { return false };
    c.cert.by == c.id() && !c.id().is_empty() && c.cert.epoch == EpochId::genesis() && recipient_key_ok(&c.rk) && ok.ok(&cert_check(lib, chain, 0))
}

/// Was the device asking to re-pair disconnected, as seen from epoch `at`?
/// `chains[0]` is the chain it shows, the others are chains known here. Yes if
/// a rekey on the path names it in `removed`, or if [`choose`] from `at` stops
/// at `removed` for one of its certified chains (the issuer did not know it and
/// its introducer did not stay). A removal by a barred rekey counts only
/// when it is on the path to `at` (the branch I chose at a contested epoch):
/// a removed device's rekeys cannot lock others out. Only the asker counts, not the cards above it: a
/// device that stayed keeps a removed introducer's card in its chain. A single
/// self-signed card says nothing (a restored backup's is never listed). The
/// caller lets a current member in whatever this says.
pub fn repair_removed(tree: &Tree, at: &EpochId, chains: &[Chain]) -> bool {
    let Some(id) = chains.first().and_then(|c| c.last()).map(Card::id) else { return false };
    let named = tree.path_to(at).iter().filter_map(|e| tree.node(e).and_then(|n| n.doc.as_ref())).any(|d| d.removed.contains(&id));
    named || chains.iter().filter(|c| c.len() > 1 && c.last().is_some_and(|x| x.id() == id)).any(|c| choose(tree, &id, c, at, &Answers::new()).stop == "removed")
}

/// One signature to verify: `sig` by `key` over the UTF-8 of `msg`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SigCheck {
    pub key: String,
    pub msg: String,
    pub sig: String,
}

/// The signatures that verified (the caller checked [`SigCheck`]s).
pub trait Verified {
    fn ok(&self, c: &SigCheck) -> bool;
}

impl Verified for BTreeSet<SigCheck> {
    fn ok(&self, c: &SigCheck) -> bool {
        self.contains(c)
    }
}

// ---------------------------------------------------------------- roots

/// The id alphabet of the apps (no 0, 1, l, o).
const ID_ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
/// First character of a format v4 library id.
pub const LIB_PREFIX: char = 's';
/// Characters of a format v4 library id: the prefix and 256 bits in base 32.
pub const LIB_ID_LEN: usize = 53;

fn base32(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len() * 8 / 5 + 1);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &x in b {
        acc = (acc << 8) | x as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ID_ALPHABET[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ID_ALPHABET[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Library ids bound to their root: `s` + SHA-384 of a label and the root's
/// signing key, first 256 bits in base 32. Only that key can be the root, so
/// no member can plant another one, and another key with the same id is a
/// 256-bit second preimage. None if `root_sign` is not an ML-DSA-87 key.
/// Libraries made before §13 have random short ids ("legacy"): every
/// self-signed card of epoch 0 is a root there (see the module docs of
/// [`Tree`]); the apps open only bound v4 libraries ([`is_current_lib`]).
pub fn bound_lib_id(root_sign: &str) -> Option<String> {
    let raw = b64d(root_sign).filter(|r| r.len() == SIGN_KEY_LEN)?;
    let h = sha384_parts(&[b"gleanash library id v4", &raw]);
    Some(std::iter::once(LIB_PREFIX).chain(base32(&h[..32]).chars()).collect())
}

/// A library id bound to a root key.
pub fn is_bound(lib: &str) -> bool {
    lib.len() == LIB_ID_LEN && lib.starts_with(LIB_PREFIX) && lib[1..].bytes().all(|b| ID_ALPHABET.contains(&b))
}

/// A library of the current format, the only kind the apps open or pair
/// into. Older libraries (P-256 `r…`, first
/// PQC implementation `q…`, the P-384 hybrid format v3 `p…`, legacy random
/// ids) are refused with a message.
pub fn is_current_lib(lib: &str) -> bool {
    is_bound(lib)
}

fn root_ok(lib: &str, card: &Card) -> bool {
    card.cert.by == card.id() && card.cert.epoch == EpochId::genesis() && (!is_bound(lib) || bound_lib_id(&card.sign).as_deref() == Some(lib))
}

// ---------------------------------------------------------------- chains

/// The check for card `i` of a chain (signed by card `i-1`, a root by itself).
pub fn cert_check(lib: &str, chain: &[Card], i: usize) -> SigCheck {
    let c = &chain[i];
    let signer = if i == 0 { &c.sign } else { &chain[i - 1].sign };
    SigCheck { key: signer.clone(), msg: cert_input(lib, &c.sign, &c.rk, &c.cert.by, &c.cert.epoch, c.cert.at), sig: c.cert.sig.clone() }
}

pub fn chain_checks(lib: &str, chain: &[Card]) -> Vec<SigCheck> {
    (0..chain.len()).map(|i| cert_check(lib, chain, i)).collect()
}

/// The distinct checks of many chains (a root card appears in every chain).
pub fn chains_checks<'a>(lib: &str, chains: impl IntoIterator<Item = &'a Chain>) -> Vec<SigCheck> {
    let set: BTreeSet<SigCheck> = chains.into_iter().flat_map(|c| chain_checks(lib, c)).collect();
    set.into_iter().collect()
}

/// Signatures and links of a chain: a root first, each later card certified
/// by the previous one. A member may appear twice (a root re-admitted by a
/// device it introduced, after it came back too late to follow).
pub fn chain_ok(lib: &str, chain: &[Card], ok: &dyn Verified) -> bool {
    let Some(root) = chain.first() else { return false };
    if !root_ok(lib, root) {
        return false;
    }
    for (i, c) in chain.iter().enumerate() {
        let id = c.id();
        if id.is_empty() || !recipient_key_ok(&c.rk) || (i > 0 && c.cert.by == id) {
            return false;
        }
        if i > 0 && c.cert.by != chain[i - 1].id() {
            return false;
        }
        if !ok.ok(&cert_check(lib, chain, i)) {
            return false;
        }
    }
    true
}

/// Is `chain` a member of the epoch whose anchors are `anchors` (None:
/// epoch 0, anchored at the roots)? The longest prefix that is an anchor's
/// recorded chain (exactly: a member cannot present an older, more senior
/// chain for itself) must be followed only by cards certified in this very
/// epoch: members admitted since the epoch began. A card certified in an
/// earlier epoch by someone who is no longer a member (a removed device
/// signing backdated introductions) is not anchored.
pub fn anchored(lib: &str, epoch: &EpochId, anchors: Option<&BTreeMap<MemberId, Chain>>, chain: &[Card], ok: &dyn Verified) -> bool {
    if !chain_ok(lib, chain, ok) {
        return false;
    }
    let j = match anchors {
        None => 0,
        Some(a) => match (0..chain.len()).rev().find(|&j| a.get(&chain[j].id()).is_some_and(|c| c[..] == chain[..=j])) {
            Some(j) => j,
            None => return false,
        },
    };
    chain[j + 1..].iter().all(|c| &c.cert.epoch == epoch)
}

/// Seniority (§13.2): smaller is more senior. Shallower first, then the
/// introduction times along the chain from the root (so a member's
/// introductions rank after everything its introducer outranks: backdating
/// an introduction cannot jump the introducer's own place), then the id.
pub fn seniority(chain: &[Card]) -> (usize, Vec<u64>, MemberId) {
    (chain.len(), chain.iter().map(|c| c.cert.at).collect(), chain.last().map(Card::id).unwrap_or_default())
}

/// Members to remove with `targets` by default (§13.3): every member whose
/// chain passes through a target (introduced by it, directly or not).
pub fn cascade(members: &BTreeMap<MemberId, Chain>, targets: &BTreeSet<MemberId>) -> BTreeSet<MemberId> {
    let mut out = targets.clone();
    for (id, chain) in members {
        if chain[..chain.len().saturating_sub(1)].iter().any(|c| targets.contains(&c.id())) {
            out.insert(id.clone());
        }
    }
    out
}

/// Keep the most senior chain per member.
fn add_member(out: &mut BTreeMap<MemberId, Chain>, chain: Chain) {
    let id = chain.last().map(Card::id).unwrap_or_default();
    match out.get(&id) {
        Some(c) if seniority(c) <= seniority(&chain) => {}
        _ => {
            out.insert(id, chain);
        }
    }
}

fn hashes(chain: &[Card]) -> Vec<CardHash> {
    chain.iter().map(Card::hash).collect()
}

// ---------------------------------------------------------------- rekey document

/// The rekey document (§13.2): from epoch `from` to `to = from.n + 1`.
/// Members are listed with their chains (sorted by member id); `wraps` holds
/// the new library key for each of them, one recipient wrap
/// (`gleanash-pqc` `wrap`) per member with [`Rekey::wrap_aad`]. `cut` is the
/// issuer's version vector when it issued: the new epoch's replica is the
/// issuer's replica. No `back` / forward key seals here (deviation from
/// §13.2): the document travels in the old room, where removed devices
/// listen. Its signed text names the cards by hash; on the wire it is a
/// [`RekeyRef`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rekey {
    pub lib: String,
    pub from: EpochId,
    pub to: u32,
    pub issuer: MemberId,
    pub at: u64,
    pub cut: VClock,
    pub members: Vec<Chain>,
    #[serde(default)]
    pub removed: Vec<MemberId>,
    #[serde(default)]
    pub wraps: BTreeMap<MemberId, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sig: String,
}

/// The signed text of a rekey, from either form.
#[allow(clippy::too_many_arguments)]
fn rekey_input(lib: &str, from: &EpochId, to: u32, issuer: &str, at: u64, cut: &VClock, members: &[Vec<CardHash>], removed: &[MemberId], wraps: &BTreeMap<MemberId, String>) -> String {
    #[derive(Serialize)]
    struct B<'a> {
        lib: &'a str,
        from: &'a EpochId,
        to: u32,
        issuer: &'a str,
        at: u64,
        cut: &'a VClock,
        members: &'a [Vec<CardHash>],
        removed: &'a [MemberId],
        wraps: &'a BTreeMap<MemberId, String>,
    }
    canon("rekey", &B { lib, from, to, issuer, at, cut, members, removed, wraps })
}

/// A document id: SHA-384 of its signed text, first 32 bytes. The signature
/// is not part of it, so a re-signed copy names the same epoch.
fn doc_id(input: &str) -> String {
    hex(&sha384(input.as_bytes())[..32])
}

impl Rekey {
    /// A document to fill in: the caller makes the `wraps` (one per member,
    /// AAD [`Rekey::wrap_aad`]), then signs [`Rekey::signing_input`].
    pub fn draft(lib: &str, from: &EpochId, issuer: &str, at: u64, cut: &VClock, members: &BTreeMap<MemberId, Chain>, removed: &BTreeSet<MemberId>) -> Rekey {
        Rekey {
            lib: lib.into(),
            from: from.clone(),
            to: from.n + 1,
            issuer: issuer.into(),
            at,
            cut: cut.clone(),
            members: members.iter().filter(|(id, _)| !removed.contains(*id)).map(|(_, c)| c.clone()).collect(),
            removed: removed.iter().cloned().collect(),
            ..Default::default()
        }
    }
    pub fn signing_input(&self) -> String {
        let members: Vec<Vec<CardHash>> = self.members.iter().map(|c| hashes(c)).collect();
        rekey_input(&self.lib, &self.from, self.to, &self.issuer, self.at, &self.cut, &members, &self.removed, &self.wraps)
    }
    /// The document id (the id of the epoch it opens).
    pub fn id(&self) -> String {
        doc_id(&self.signing_input())
    }
    pub fn epoch(&self) -> EpochId {
        EpochId { n: self.to, id: self.id() }
    }
    pub fn wrap_aad(&self, member: &str) -> String {
        format!("gleanash:wrap:v4:{}:{}:{}:{}:{}:{}", self.lib, self.from.n, self.from.id, self.to, self.issuer, member)
    }
    pub fn member_ids(&self) -> BTreeSet<MemberId> {
        self.members.iter().filter_map(|c| c.last().map(Card::id)).collect()
    }
    pub fn chain_of(&self, m: &str) -> Option<&Chain> {
        self.members.iter().find(|c| c.last().is_some_and(|x| x.id() == m))
    }
    pub fn lists(&self, m: &str) -> bool {
        self.chain_of(m).is_some()
    }
    /// Every signature that [`Tree::build`] needs verified for this
    /// document, each once.
    pub fn checks(&self) -> Vec<SigCheck> {
        let mut out = chains_checks(&self.lib, &self.members);
        if let Some(c) = self.chain_of(&self.issuer).and_then(|c| c.last()) {
            out.push(SigCheck { key: c.sign.clone(), msg: self.signing_input(), sig: self.sig.clone() });
        }
        out
    }
    fn issuer_rank(&self) -> (usize, Vec<u64>, MemberId) {
        self.chain_of(&self.issuer).map(|c| seniority(c)).unwrap_or((usize::MAX, vec![], String::new()))
    }
    /// The wire form: cards by hash.
    pub fn to_ref(&self) -> RekeyRef {
        RekeyRef {
            v: FORMAT,
            lib: self.lib.clone(),
            from: self.from.clone(),
            to: self.to,
            issuer: self.issuer.clone(),
            at: self.at,
            cut: self.cut.clone(),
            members: self.members.iter().map(|c| hashes(c)).collect(),
            removed: self.removed.clone(),
            wraps: self.wraps.clone(),
            sig: self.sig.clone(),
        }
    }
}

/// Admission into an epoch (deviation, §13.7 extended): `member` (a chain
/// whose last card is certified for `epoch` by the card before it) gets the
/// library keys of every epoch on the path to `epoch` (`DK₀ ‖ … ‖ DK_E`, so
/// it can read the base it receives), in one recipient wrap with
/// [`Admit::wrap_aad`], signed by the introducer. Used when a rekey did not
/// list a device that was admitted to the old epoch after the issuer's cut
/// (the issuer did not know it yet), and for re-pairing a device that kept
/// its store. On the wire it is an [`AdmitRef`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admit {
    pub lib: String,
    pub epoch: EpochId,
    pub member: Chain,
    #[serde(default)]
    pub wrap: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sig: String,
}

fn admit_input(lib: &str, epoch: &EpochId, member: &[CardHash], wrap: &str) -> String {
    #[derive(Serialize)]
    struct B<'a> {
        lib: &'a str,
        epoch: &'a EpochId,
        member: &'a [CardHash],
        wrap: &'a str,
    }
    canon("admit", &B { lib, epoch, member, wrap })
}

impl Admit {
    pub fn signing_input(&self) -> String {
        admit_input(&self.lib, &self.epoch, &hashes(&self.member), &self.wrap)
    }
    pub fn member_id(&self) -> MemberId {
        self.member.last().map(Card::id).unwrap_or_default()
    }
    pub fn by(&self) -> MemberId {
        self.member.last().map(|c| c.cert.by.clone()).unwrap_or_default()
    }
    pub fn wrap_aad(&self) -> String {
        format!("gleanash:admit:v4:{}:{}:{}:{}:{}", self.lib, self.epoch.n, self.epoch.id, self.by(), self.member_id())
    }
    pub fn checks(&self) -> Vec<SigCheck> {
        let mut out = chain_checks(&self.lib, &self.member);
        if self.member.len() >= 2 {
            out.push(SigCheck { key: self.member[self.member.len() - 2].sign.clone(), msg: self.signing_input(), sig: self.sig.clone() });
        }
        out
    }
    pub fn to_ref(&self) -> AdmitRef {
        AdmitRef { v: FORMAT, lib: self.lib.clone(), epoch: self.epoch.clone(), member: hashes(&self.member), wrap: self.wrap.clone(), sig: self.sig.clone() }
    }
}

// ---------------------------------------------------------------- wire forms

/// A [`Rekey`] as it travels: every chain as the hashes of its cards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RekeyRef {
    pub v: u8,
    pub lib: String,
    pub from: EpochId,
    pub to: u32,
    pub issuer: MemberId,
    pub at: u64,
    pub cut: VClock,
    pub members: Vec<Vec<CardHash>>,
    #[serde(default)]
    pub removed: Vec<MemberId>,
    #[serde(default)]
    pub wraps: BTreeMap<MemberId, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sig: String,
}

/// An [`Admit`] as it travels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmitRef {
    pub v: u8,
    pub lib: String,
    pub epoch: EpochId,
    pub member: Vec<CardHash>,
    #[serde(default)]
    pub wrap: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sig: String,
}

fn resolve_chain(hs: &[CardHash], cards: &dyn Fn(&str) -> Option<Card>, missing: &mut Vec<CardHash>) -> Chain {
    let mut out = Vec::with_capacity(hs.len());
    for h in hs {
        match cards(h) {
            Some(c) => out.push(c),
            None => missing.push(h.clone()),
        }
    }
    out
}

impl RekeyRef {
    pub fn signing_input(&self) -> String {
        rekey_input(&self.lib, &self.from, self.to, &self.issuer, self.at, &self.cut, &self.members, &self.removed, &self.wraps)
    }
    /// The same id as the resolved document's.
    pub fn id(&self) -> String {
        doc_id(&self.signing_input())
    }
    pub fn card_hashes(&self) -> impl Iterator<Item = &CardHash> {
        self.members.iter().flatten()
    }
    /// The resolved document, or the hashes of the cards not found. `cards`
    /// must return only a card whose [`Card::hash`] is the asked hash (the
    /// indexes of [`card_index`] do).
    pub fn resolve(&self, cards: &dyn Fn(&str) -> Option<Card>) -> Result<Rekey, Vec<CardHash>> {
        if self.v != FORMAT {
            return Err(vec![]);
        }
        let mut missing = vec![];
        let members: Vec<Chain> = self.members.iter().map(|hs| resolve_chain(hs, cards, &mut missing)).collect();
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            return Err(missing);
        }
        Ok(Rekey {
            lib: self.lib.clone(),
            from: self.from.clone(),
            to: self.to,
            issuer: self.issuer.clone(),
            at: self.at,
            cut: self.cut.clone(),
            members,
            removed: self.removed.clone(),
            wraps: self.wraps.clone(),
            sig: self.sig.clone(),
        })
    }
}

impl AdmitRef {
    pub fn signing_input(&self) -> String {
        admit_input(&self.lib, &self.epoch, &self.member, &self.wrap)
    }
    pub fn card_hashes(&self) -> impl Iterator<Item = &CardHash> {
        self.member.iter()
    }
    pub fn resolve(&self, cards: &dyn Fn(&str) -> Option<Card>) -> Result<Admit, Vec<CardHash>> {
        if self.v != FORMAT {
            return Err(vec![]);
        }
        let mut missing = vec![];
        let member = resolve_chain(&self.member, cards, &mut missing);
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            return Err(missing);
        }
        Ok(Admit { lib: self.lib.clone(), epoch: self.epoch.clone(), member, wrap: self.wrap.clone(), sig: self.sig.clone() })
    }
}

/// Cards by their computed hash (a card that claims another hash is simply
/// not found under it).
pub fn card_index<'a>(cards: impl IntoIterator<Item = &'a Card>) -> BTreeMap<CardHash, Card> {
    cards.into_iter().map(|c| (c.hash(), c.clone())).collect()
}

/// Membership documents with every card they name, each card once: what
/// pairing bundles and the `docs` message carry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSet {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<Card>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rekeys: Vec<RekeyRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admits: Vec<AdmitRef>,
}

/// What [`DocSet::unpack`] could not resolve yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unresolved {
    pub rekeys: Vec<RekeyRef>,
    pub admits: Vec<AdmitRef>,
    pub missing: Vec<CardHash>,
}

impl DocSet {
    /// The documents in wire form and every card they name that is not in
    /// `skip` (cards the receiver already has), each once.
    pub fn pack(rekeys: &[Rekey], admits: &[Admit], skip: &BTreeSet<CardHash>) -> DocSet {
        let mut seen: BTreeSet<CardHash> = skip.clone();
        let mut cards = vec![];
        let chains = rekeys.iter().flat_map(|d| d.members.iter()).chain(admits.iter().map(|a| &a.member));
        for c in chains.flatten() {
            let h = c.hash();
            if seen.insert(h) {
                cards.push(c.clone());
            }
        }
        DocSet { cards, rekeys: rekeys.iter().map(Rekey::to_ref).collect(), admits: admits.iter().map(Admit::to_ref).collect() }
    }

    /// Resolve every document against this set's cards and `known` (cards
    /// the receiver already has, by hash).
    pub fn unpack(&self, known: &dyn Fn(&str) -> Option<Card>) -> (Vec<Rekey>, Vec<Admit>, Unresolved) {
        let mine = card_index(&self.cards);
        let look = |h: &str| mine.get(h).cloned().or_else(|| known(h));
        let mut out = (vec![], vec![], Unresolved::default());
        for d in &self.rekeys {
            match d.resolve(&look) {
                Ok(r) => out.0.push(r),
                Err(m) => {
                    out.2.missing.extend(m);
                    out.2.rekeys.push(d.clone());
                }
            }
        }
        for a in &self.admits {
            match a.resolve(&look) {
                Ok(r) => out.1.push(r),
                Err(m) => {
                    out.2.missing.extend(m);
                    out.2.admits.push(a.clone());
                }
            }
        }
        out.2.missing.sort();
        out.2.missing.dedup();
        out
    }
}

// ---------------------------------------------------------------- the tree of epochs

/// One key epoch: the rekey that opened it (None for epoch 0), and its
/// anchors, the members the rekey listed (each with its chain).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Node {
    pub epoch: EpochId,
    pub parent: Option<String>,
    pub doc: Option<Rekey>,
    pub members: BTreeMap<MemberId, Chain>,
    /// Ids of the valid rekeys from this epoch.
    pub children: Vec<String>,
}

/// Every valid rekey and admission known, as a tree of epochs from epoch 0.
///
/// A rekey from epoch `E` is valid when: it is for this library, `to =
/// E.n + 1`, the issuer is listed and signed it, every listed chain is
/// [`anchored`] in `E`, no member is listed twice or both listed and
/// removed, and there is exactly one wrap per listed member. Validation uses
/// only the documents themselves and `E`'s anchors (common knowledge on the
/// branch), never a replica, so every device decides the same.
///
/// Roots: in a bound library (see [`bound_lib_id`]) the one key the id
/// names. In a legacy library every self-signed epoch-0 card is a root and
/// ranks by its self-chosen time: a member that turns hostile before the
/// first removal could plant a root (a residual of §13.9). From the first
/// rekey on, the anchors of each epoch are the signed member list.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Tree {
    pub lib: String,
    /// By epoch id ("" = epoch 0).
    pub nodes: BTreeMap<String, Node>,
    /// Valid admissions: epoch id → member → the admission (smallest
    /// introducer id wins when several devices admitted it).
    pub admits: BTreeMap<String, BTreeMap<MemberId, Admit>>,
    /// Documents that failed validation (id → reason), or whose `from`
    /// epoch is unknown (`orphan`).
    pub rejected: BTreeMap<String, String>,
    /// Ids of the barred rekeys ([`Tree::barred`]).
    barred: BTreeSet<String>,
    /// Those of them that are no candidate to win ([`Tree::winner`]).
    beaten: BTreeSet<String>,
}

/// A user's answers at contested epochs: epoch id ("" = epoch 0) → the id of
/// the rekey from it to follow (a [`Side::doc`]). Kept by the device, never
/// sent: each device answers for itself (§13.6).
pub type Answers = BTreeMap<String, String>;

/// One rekey from a contested epoch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    /// The rekey's id: what [`Answers`] records.
    pub doc: String,
    pub issuer: MemberId,
    /// It lists (or its epoch admitted) the member: it can be chosen.
    pub open: bool,
}

/// A contested epoch ([`Tree::contested`]): the documents alone do not say who
/// is right.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contest {
    pub at: EpochId,
    /// Every rekey from it, by document id.
    pub sides: Vec<Side>,
    /// The rekey the walk took (the branch the member is on, or its user's
    /// answer); None: it stops at `at` until the user answers.
    pub on: Option<String>,
}

/// What [`choose`] decided for one member.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Choice {
    /// Epochs from epoch 0 to the one to be in (each listing the member,
    /// except epoch 0).
    pub path: Vec<EpochId>,
    /// Where it stops: `current` (no rekey from the last epoch lists me and
    /// none exists), `removed` (rekeys exist; one of them removes me, or none
    /// lists me and my introducer is not in the winning one), `waiting` (the
    /// rekeys did not know me yet: wait for an [`Admit`]), `contested` (the
    /// last epoch is contested and the user has to pick a side).
    pub stop: String,
    /// Rekeys from the last epoch of the path that remove me.
    pub removed_by: Vec<String>,
    /// The epoch where the winning rekey (by seniority) removed me while
    /// another one kept me (I stay on the losing branch).
    pub outvoted: Option<String>,
    /// The contested epochs the walk passed or stopped at, in path order
    /// (the last one has `on` = None when `stop` is `contested`).
    pub contested: Vec<Contest>,
}

impl Tree {
    /// Every signature [`Tree::build`] needs for these documents.
    pub fn checks(docs: &[Rekey], admits: &[Admit]) -> Vec<SigCheck> {
        let mut s: BTreeSet<SigCheck> = docs.iter().flat_map(Rekey::checks).collect();
        s.extend(admits.iter().flat_map(Admit::checks));
        s.into_iter().collect()
    }

    pub fn build(lib: &str, docs: &[Rekey], admits: &[Admit], ok: &dyn Verified) -> Tree {
        let mut t = Tree { lib: lib.into(), ..Default::default() };
        t.nodes.insert(String::new(), Node::default());
        let mut left: Vec<(String, &Rekey)> = docs.iter().map(|d| (d.id(), d)).collect();
        left.sort_by(|a, b| a.0.cmp(&b.0));
        left.dedup_by(|a, b| a.0 == b.0);
        loop {
            let mut progress = false;
            let mut rest = vec![];
            for (id, d) in left {
                if t.nodes.contains_key(&id) {
                    continue;
                }
                let Some(parent) = t.nodes.get(d.from.key()).filter(|p| p.epoch == d.from) else {
                    rest.push((id, d));
                    continue;
                };
                match t.validate(d, parent, ok) {
                    Ok(members) => {
                        let parent_key = d.from.key().to_string();
                        t.nodes.get_mut(&parent_key).unwrap().children.push(id.clone());
                        t.nodes.insert(id.clone(), Node { epoch: d.epoch(), parent: Some(parent_key), doc: Some(d.clone()), members, children: vec![] });
                    }
                    Err(e) => {
                        t.rejected.insert(id, e);
                    }
                }
                progress = true;
            }
            left = rest;
            if !progress || left.is_empty() {
                break;
            }
        }
        for (id, _) in left {
            t.rejected.insert(id, "orphan".into());
        }
        for n in t.nodes.values_mut() {
            n.children.sort();
        }
        (t.barred, t.beaten) = t.find_barred();
        for a in admits {
            let Some(node) = t.nodes.get(a.epoch.key()).filter(|n| n.epoch == a.epoch) else { continue };
            let last_new = a.member.last().is_some_and(|c| c.cert.epoch == a.epoch);
            let sig_ok = a.member.len() >= 2 && ok.ok(&a.checks().pop().unwrap());
            let anchors = (a.epoch.n > 0).then_some(&node.members);
            if a.lib == lib && last_new && sig_ok && !a.wrap.is_empty() && anchored(lib, &a.epoch, anchors, &a.member, ok) {
                let slot = t.admits.entry(a.epoch.id.clone()).or_default();
                let m = a.member_id();
                if slot.get(&m).map_or(true, |b| a.by() < b.by()) {
                    slot.insert(m, a.clone());
                }
            }
        }
        t
    }

    fn validate(&self, d: &Rekey, from: &Node, ok: &dyn Verified) -> Result<BTreeMap<MemberId, Chain>, String> {
        if d.lib != self.lib {
            return Err("library".into());
        }
        if d.to != d.from.n + 1 {
            return Err("epoch number".into());
        }
        let anchors = (d.from.n > 0).then_some(&from.members);
        let mut members = BTreeMap::new();
        let mut last = String::new();
        for c in &d.members {
            let id = c.last().map(Card::id).unwrap_or_default();
            if id <= last {
                return Err("members not sorted or twice".into());
            }
            last = id.clone();
            if !anchored(&self.lib, &d.from, anchors, c, ok) {
                return Err(format!("member {id} not anchored in epoch {}", d.from.n));
            }
            members.insert(id, c.clone());
        }
        if d.removed.iter().any(|r| members.contains_key(r)) {
            return Err("member both listed and removed".into());
        }
        let Some(ic) = members.get(&d.issuer).and_then(|c| c.last()) else { return Err("issuer not listed".into()) };
        if !ok.ok(&SigCheck { key: ic.sign.clone(), msg: d.signing_input(), sig: d.sig.clone() }) {
            return Err("signature".into());
        }
        // One wrap per listed member; each is its own recipient wrap.
        if d.wraps.len() != members.len() || !d.wraps.keys().all(|k| members.contains_key(k)) {
            return Err("wraps".into());
        }
        Ok(members)
    }

    /// The barred rekeys, and those among them that are no candidate to win
    /// (§13.6). A sibling `d'` **bars** `d` when a rekey in the subtree of
    /// `d'` (itself and everything below its epoch) removes the issuer of `d`
    /// (Lean `Dominance.Bar`). `d'` **taints** `d` when such a rekey removes
    /// the issuer of any rekey in the subtree of `d` (Lean `Dominance.Dom`).
    /// A rekey stays a candidate while it taints back every sibling that bars
    /// it: a mutual removal (Lean `Dominance.Cand`).
    ///
    /// Tainting alone bars nothing. Otherwise a removed device could unseat a
    /// branch by issuing any rekey below it.
    fn find_barred(&self) -> (BTreeSet<String>, BTreeSet<String>) {
        // Per rekey, the issuers and the removed of its subtree: deepest
        // epochs first, each added to its parent.
        let mut below: BTreeMap<&str, (BTreeSet<&str>, BTreeSet<&str>)> = BTreeMap::new();
        let mut deepest: Vec<(&String, &Node)> = self.nodes.iter().filter(|(_, n)| n.doc.is_some()).collect();
        deepest.sort_by_key(|(_, n)| std::cmp::Reverse(n.epoch.n));
        for (k, n) in deepest {
            let Some(d) = &n.doc else { continue };
            let mine = below.entry(k).or_default();
            mine.0.insert(&d.issuer);
            mine.1.extend(d.removed.iter().map(String::as_str));
            let (issuers, removed) = mine.clone();
            if let Some(p) = n.parent.as_deref() {
                let up = below.entry(p).or_default();
                up.0.extend(issuers);
                up.1.extend(removed);
            }
        }
        let (mut barred, mut beaten) = (BTreeSet::new(), BTreeSet::new());
        for n in self.nodes.values() {
            for k in &n.children {
                let Some(d) = &self.nodes[k].doc else { continue };
                for o in n.children.iter().filter(|o| *o != k && below[o.as_str()].1.contains(d.issuer.as_str())) {
                    barred.insert(k.clone());
                    if below[k.as_str()].1.is_disjoint(&below[o.as_str()].0) {
                        beaten.insert(k.clone());
                    }
                }
            }
        }
        (barred, beaten)
    }

    /// Is the rekey `id` barred (Lean `Dominance.Bar`): does a sibling's
    /// subtree remove its issuer?
    /// A barred rekey is never followed by rank and never wins (§13.6,
    /// "끊김이 서열보다 앞선다"). More documents never undo it
    /// (`Dominance.barred_forever`).
    pub fn barred(&self, id: &str) -> bool {
        self.barred.contains(id)
    }

    /// No walk leads to `e` as the documents stand: the path to it takes a
    /// barred rekey from an epoch that has a winner. Where that epoch is
    /// contested instead (a mutual removal bars both sides), a user's answer
    /// still leads there, so `e` is not closed off.
    pub fn closed_off(&self, e: &EpochId) -> bool {
        self.path_to(e).windows(2).any(|w| self.barred(&w[1].id) && !self.contested(&w[0]))
    }

    pub fn node(&self, e: &EpochId) -> Option<&Node> {
        self.nodes.get(e.key()).filter(|n| &n.epoch == e)
    }

    /// Is `m` a member of the epoch: listed by its rekey, or admitted to it.
    pub fn is_member(&self, e: &EpochId, m: &str) -> bool {
        self.node(e).is_some_and(|n| n.members.contains_key(m)) || self.admits.get(&e.id).is_some_and(|a| a.contains_key(m))
    }

    /// The winning rekey from an epoch: the most senior issuer (then the
    /// smallest document id) among the candidates (not barred, or in a mutual
    /// removal with every sibling that bars it), if that one is not barred
    /// (Lean `Dominance.Win`). None when there is no rekey from the epoch, or it is
    /// [`Tree::contested`].
    ///
    /// So a device removed below the winner cannot hand the win to another
    /// rekey, whatever it issues: the winner stays, or the epoch is contested
    /// (§13.6, Lean `Dominance.removed_cannot_switch`).
    pub fn winner(&self, e: &EpochId) -> Option<&Rekey> {
        self.winner_id(e).and_then(|k| self.nodes[k].doc.as_ref())
    }

    /// The id of [`Tree::winner`] (node keys are document ids, so no
    /// document is hashed again here).
    pub fn winner_id(&self, e: &EpochId) -> Option<&String> {
        let n = self.node(e)?;
        self.most_senior(n.children.iter().filter(|k| !self.beaten.contains(*k))).filter(|k| !self.barred(k))
    }

    fn most_senior<'a>(&'a self, ids: impl Iterator<Item = &'a String>) -> Option<&'a String> {
        ids.filter_map(|k| self.nodes[k].doc.as_ref().map(|d| (k, d.issuer_rank()))).min_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(b.0))).map(|x| x.0)
    }

    /// The rekey to take among these child epochs of an epoch that is not
    /// contested: the most senior one that is not barred (with nothing
    /// barred, seniority alone). Lean `Dominance.Pick`.
    fn pick<'a>(&'a self, ids: impl Iterator<Item = &'a String>) -> Option<&'a String> {
        self.most_senior(ids.filter(|k| !self.barred(k)))
    }

    /// The main line: from epoch 0, always the winning rekey. It ends at a
    /// contested epoch (Lean `Dominance.Main`).
    pub fn main_line(&self) -> Vec<EpochId> {
        let mut out = vec![EpochId::genesis()];
        while let Some(d) = self.winner(out.last().unwrap()) {
            out.push(d.epoch());
        }
        out
    }

    /// The chain of epochs from epoch 0 to `e` (empty if unknown).
    pub fn path_to(&self, e: &EpochId) -> Vec<EpochId> {
        let mut out = vec![];
        let mut cur = self.node(e);
        while let Some(n) = cur {
            out.push(n.epoch.clone());
            cur = n.parent.as_ref().and_then(|p| self.nodes.get(p));
        }
        out.reverse();
        out
    }

    /// The cuts that close each epoch on the path to `e`, for
    /// [`crate::Replica::set_epoch`]: `cuts[n]` = the cut of the rekey from
    /// epoch number `n` on that path.
    pub fn cuts_to(&self, e: &EpochId) -> BTreeMap<u32, VClock> {
        self.path_to(e).iter().filter_map(|x| self.node(x).and_then(|n| n.doc.as_ref())).map(|d| (d.from.n, d.cut.clone())).collect()
    }

    /// The fingerprints of the epochs on the path to `e`, for
    /// [`crate::Replica::set_epoch`] ([`path_fps`]).
    pub fn fps_to(&self, e: &EpochId) -> BTreeMap<u32, String> {
        path_fps(&self.path_to(e))
    }

    /// The members of an epoch, for issuing a rekey from it: its anchors,
    /// the admitted, and members admitted to it whose chains (from member
    /// records) are anchored there. One chain per member, the most senior.
    pub fn members_of(&self, e: &EpochId, chains: &[Chain], ok: &dyn Verified) -> BTreeMap<MemberId, Chain> {
        let mut out = BTreeMap::new();
        let Some(node) = self.node(e) else { return out };
        for c in node.members.values() {
            add_member(&mut out, c.clone());
        }
        for a in self.admits.get(&e.id).into_iter().flat_map(|a| a.values()) {
            add_member(&mut out, a.member.clone());
        }
        let anchors = (e.n > 0).then_some(&node.members);
        // New members can introduce further new members: repeat until stable.
        let mut known: BTreeMap<MemberId, Chain> = node.members.clone();
        known.extend(out.iter().map(|(k, v)| (k.clone(), v.clone())));
        loop {
            let before = out.len();
            for c in chains {
                let Some(id) = c.last().map(Card::id) else { continue };
                if out.contains_key(&id) {
                    continue;
                }
                let last_new = c.last().is_some_and(|x| &x.cert.epoch == e);
                let intro_ok = c.len() >= 2 && out.get(&c[c.len() - 2].id()).is_some_and(|p| p[..] == c[..c.len() - 1]);
                if last_new && (anchored(&self.lib, e, anchors, c, ok) || (intro_ok && chain_ok(&self.lib, c, ok))) {
                    add_member(&mut out, c.clone());
                }
            }
            if out.len() == before {
                break;
            }
        }
        let _ = known;
        out
    }
}

/// Which epoch member `me` belongs in (§13.6), from epoch 0: at each epoch,
/// among the rekeys that are not [`Tree::barred`] and list it (or into
/// whose epoch it was admitted), the one by the most senior issuer (then the
/// smallest document id). A device that every such rekey from its epoch leaves
/// out stops there. A device that learns a more senior rekey from an epoch it
/// has passed moves to that branch (carrying its edits).
///
/// A **contested** epoch ([`Tree::contested`]: the rekey that would win is in
/// a mutual removal, also through the subtrees, or there is no candidate, as in
/// a cycle of removals) is never decided by the documents. The device
/// takes its user's answer (`stay`), else the branch it is already on (`at`,
/// the epoch it lives in), else it stops there (`contested`). So a barred
/// rekey is on the path only by the device's own choice (Lean
/// `Dominance.route_taken`, `no_capture`), and the path depends only on the
/// known documents, `at` and `stay` (`route_det`).
///
/// Asking about another member from my own `at` judges it from my branch: at a
/// contested epoch on my path, my branch's rekey is the one that keeps or
/// removes it.
///
/// `my_chain` is the chain the device knows itself by: the walk starts at the
/// epoch its last certificate admitted it to (a device paired in epoch E is
/// not listed by the rekey that opened E), and its introducer decides
/// between `removed` and `waiting`. A device left out of every rekey from
/// its epoch but admitted ([`Admit`]) to a later epoch continues there.
///
/// The epochs the walk skips (before the entry, or jumped over to an
/// admission below) are judged too. Where the path to the entry goes on to a
/// barred rekey from an epoch that has a winner, the walk chooses again
/// from there. Where it goes on to a rekey that is not the winner from that
/// epoch and the winner removes me, I am `outvoted` there, as if I had walked
/// from it (VERIFY_FINDINGS Q6: an admission into a branch that lost must not
/// undo a removal by the winner, §13.6). A re-pairing on the winning line is
/// not affected: its path takes the winners.
///
/// A device is never left on a branch that lost without being told.
/// Where the path, not ending in `removed`, goes on from an epoch to another
/// rekey than its winner, the walk starts again from that epoch and takes no
/// other rekey there: the winner when it keeps me, an admission down the
/// winning ones, else `waiting` (a member admits me, [`may_readmit`], or the
/// user re-pairs).
pub fn choose(t: &Tree, me: &str, my_chain: &[Card], at: &EpochId, stay: &Answers) -> Choice {
    let mut c = walk(t, me, my_chain, at, stay, false);
    if c.stop != "removed" && lost_on_path(t, me, &c.path).is_none() && c.path.windows(2).any(|w| goes_past(t, me, &w[0], &w[1])) {
        c = walk(t, me, my_chain, at, stay, true);
    }
    c.contested = c.path.windows(2).filter(|w| t.contested(&w[0])).map(|w| t.contest(&w[0], me, Some(w[1].id.clone()))).collect();
    if c.stop == "contested" {
        c.contested.push(t.contest(c.path.last().unwrap(), me, None));
    }
    if let Some((i, e)) = lost_on_path(t, me, &c.path) {
        if c.outvoted.as_ref().and_then(|o| c.path.iter().position(|x| x.id == *o)).is_none_or(|j| i < j) {
            c.outvoted = Some(e);
        }
    }
    c
}

/// The first epoch on `path` from which it goes on to a rekey that is not
/// the winner, while the winner removes `me` (with its position).
fn lost_on_path(t: &Tree, me: &str, path: &[EpochId]) -> Option<(usize, String)> {
    path.windows(2).position(|w| t.winner_id(&w[0]).is_some_and(|k| k != w[1].key() && t.removes(k, me))).map(|i| (i, path[i].id.clone()))
}

/// The path the walk starts with: to the entry epoch, cut back to the first
/// epoch where the walk chooses again:
/// - it goes on to a barred rekey although a rekey from there wins (an
///   admission or a pairing below a barred branch does not count). It stays
///   whole when the winner removes me and no other free rekey keeps me: then
///   [`lost_on_path`] reports me `outvoted`, on my branch;
/// - the epoch is contested and the user answered with another side, or `at`
///   (`held`: the path to it) is on another side;
/// - `strict` ([`choose`]): it goes past a winner that does not remove me.
fn start_path(t: &Tree, me: &str, entry: &EpochId, held: &[EpochId], stay: &Answers, strict: bool) -> Vec<EpochId> {
    let mut path = t.path_to(entry);
    let again = path.windows(2).position(|w| match t.winner_id(&w[0]) {
        Some(winner) => (strict && goes_past(t, me, &w[0], &w[1])) || (t.barred(&w[1].id) && (!t.removes(winner, me) || t.node(&w[0]).is_some_and(|n| t.pick(n.children.iter().filter(|k| t.is_member(&t.nodes[*k].epoch, me))).is_some()))),
        None => t.answer(&w[0], me, stay).or_else(|| next_on(held, &w[0])).is_some_and(|a| *a != w[1].id),
    });
    if let Some(i) = again {
        path.truncate(i + 1);
    }
    path
}

/// The rekey `path` goes on with from `e`.
fn next_on<'a>(path: &'a [EpochId], e: &EpochId) -> Option<&'a String> {
    path.iter().position(|x| x == e).and_then(|i| path.get(i + 1)).map(|x| &x.id)
}

/// Does going from `from` to its child `to` pass over a winner that does not
/// remove `me`?
fn goes_past(t: &Tree, me: &str, from: &EpochId, to: &EpochId) -> bool {
    t.winner_id(from).is_some_and(|k| k != to.key() && !t.removes(k, me))
}

/// May a member living in `at` admit the device of `chain` by itself (§13.7)?
/// The rekeys there did not know it ([`choose`] says `waiting` on `at`'s
/// path, and the path passes over no winner), none of them names it, and where
/// it was connected off that path (on a branch that lost), nobody on the path
/// removed whoever added it there.
pub fn may_readmit(t: &Tree, at: &EpochId, chain: &[Card]) -> bool {
    let Some(m) = chain.last().map(Card::id) else { return false };
    let path = t.path_to(at);
    let ch = choose(t, &m, chain, at, &Answers::new());
    if ch.stop != "waiting" || !ch.path.last().is_some_and(|e| path.contains(e)) || path.windows(2).any(|w| goes_past(t, &m, &w[0], &w[1])) {
        return false;
    }
    let removed = |m: &str| path.iter().filter_map(|e| t.node(e).and_then(|n| n.doc.as_ref())).any(|d| d.removed.iter().any(|r| r == m));
    !removed(&m) && chain.windows(2).rev().take_while(|w| !path.contains(&w[1].cert.epoch)).all(|w| !removed(&w[0].id()))
}

fn walk(t: &Tree, me: &str, my_chain: &[Card], at: &EpochId, stay: &Answers, strict: bool) -> Choice {
    let entry = my_chain.last().map(|c| c.cert.epoch.clone()).filter(|e| t.node(e).is_some()).unwrap_or_default();
    // Connected in an epoch these documents do not have: on another branch.
    let elsewhere = my_chain.last().is_some_and(|c| t.node(&c.cert.epoch).is_none());
    // The branches I am on.
    let held = t.path_to(at);
    let mut c = Choice { path: start_path(t, me, &entry, &held, stay, strict), ..Default::default() };
    loop {
        let cur = c.path.last().unwrap().clone();
        let node = t.node(&cur).expect("path nodes exist");
        // Child epochs by id (node keys are document ids).
        let docs: Vec<(&String, &Rekey)> = node.children.iter().filter_map(|k| t.nodes[k].doc.as_ref().map(|d| (k, d))).collect();
        let contested = t.contested(&cur);
        // At a contested epoch, the rekey of the branch `at` is on.
        let branch = next_on(&held, &cur).filter(|_| contested);
        if contested {
            // My user's answer, else the branch I am already on, else ask.
            // With a branch that does not keep me (I am asked about from it),
            // or no side open to me, there is nothing to ask: removed or
            // waiting, below.
            let kept = branch.filter(|k| t.is_member(&t.nodes[*k].epoch, me) || t.is_member(at, me));
            if let Some(k) = t.answer(&cur, me, stay).or(kept) {
                c.path.push(t.nodes[k].epoch.clone());
                continue;
            }
            if branch.is_none() && docs.iter().any(|(k, _)| t.is_member(&t.nodes[*k].epoch, me)) {
                c.stop = "contested".into();
                return c;
            }
        }
        // At a contested epoch the walk takes no rekey by rank, also not one
        // that nobody bars, nor an admission below one. `strict`: the winner
        // neither keeps nor removes me, so no other rekey from here does
        // either.
        let passed = strict && t.winner_id(&cur).is_some_and(|w| !t.removes(w, me) && !t.is_member(&t.nodes[w].epoch, me));
        let mine = docs.iter().filter(|(k, _)| !contested && !passed && t.is_member(&t.nodes[*k].epoch, me)).map(|(k, _)| *k);
        let below = (!contested).then(|| t.deepest_admission(&cur, me, strict)).flatten();
        match t.pick(mine) {
            Some(k) => {
                if t.winner_id(&cur).is_some_and(|w| w != k) && c.outvoted.is_none() {
                    c.outvoted = Some(cur.id.clone());
                }
                c.path.push(t.nodes[k].epoch.clone());
            }
            None if docs.is_empty() => {
                c.stop = "current".into();
                return c;
            }
            None if below.is_some() => {
                c.path = t.path_to(&below.unwrap());
            }
            None => {
                // The removals that count: by a rekey that is not barred.
                // At a contested epoch: by the branch's, or without a branch
                // by any.
                let counts = |k: &String| if contested { branch.is_none_or(|b| b == k) } else { !t.barred(k) };
                c.removed_by = docs.iter().filter(|(k, d)| counts(k) && d.removed.iter().any(|r| r == me)).map(|(k, _)| (*k).clone()).collect();
                // Not listed and not removed: the issuer did not know me yet,
                // unless the winner removed (or does not list) my introducer.
                // Passed over (or connected in an epoch unknown here), my
                // introducer may have been added on the other branch too: the
                // nearest one the winner knows decides.
                let my_chain = t.members_chain(&cur, me).or_else(|| (!my_chain.is_empty()).then(|| my_chain.to_vec()));
                let intro = my_chain.as_ref().and_then(|ch| ch.len().checked_sub(2).map(|i| ch[i].id()));
                let ruling = t.winner(&cur).or_else(|| branch.and_then(|b| t.nodes[b].doc.as_ref()));
                // At a contested epoch the rekey of the branch I am asked about
                // from (`branch`) rules, and the nearest introducer it knows
                // decides there too: the other side of the contest may have
                // added my introducer, and its introducer in turn.
                let nearest = t.winner_id(&cur).filter(|_| passed || elsewhere).or(branch);
                let intro_stays = match nearest {
                    Some(w) => my_chain.iter().flatten().rev().skip(1).map(Card::id).find_map(|i| if t.removes(w, &i) { Some(false) } else { t.is_member(&t.nodes[w].epoch, &i).then_some(true) }).unwrap_or(false),
                    None => intro.is_some_and(|i| match ruling {
                        Some(w) => w.lists(&i),
                        None => docs.iter().any(|(_, d)| d.lists(&i)),
                    }),
                };
                c.stop = if c.removed_by.is_empty() && intro_stays { "waiting" } else { "removed" }.into();
                return c;
            }
        }
    }
}

impl Tree {
    /// The deepest epoch below `e` that admitted `m` (largest number, then
    /// on the main line, then the smallest id). An admission whose path from
    /// `e` goes through a barred rekey or a contested epoch does not count:
    /// a removed device cannot pull members down a branch.
    pub fn admitted_below(&self, e: &EpochId, m: &str) -> Option<EpochId> {
        self.deepest_admission(e, m, false)
    }

    /// `strict` ([`choose`]): also not an admission whose path passes over a
    /// winner that does not remove `m`.
    fn deepest_admission(&self, e: &EpochId, m: &str, strict: bool) -> Option<EpochId> {
        let main: BTreeSet<EpochId> = self.main_line().into_iter().collect();
        self.admits
            .iter()
            .filter(|(_, a)| a.contains_key(m))
            .filter_map(|(k, _)| self.nodes.get(k).map(|n| n.epoch.clone()))
            .filter(|x| {
                let path = self.path_to(x);
                path.iter().position(|p| p == e).is_some_and(|i| i + 1 < path.len() && !path[i + 1..].iter().any(|p| self.barred(&p.id)) && !path[i..path.len() - 1].iter().any(|p| self.contested(p)) && !(strict && path[i..].windows(2).any(|w| goes_past(self, m, &w[0], &w[1]))))
            })
            .max_by(|a, b| a.n.cmp(&b.n).then(main.contains(a).cmp(&main.contains(b))).then(b.id.cmp(&a.id)))
    }

    /// There are rekeys from `e` and none wins ([`Tree::winner`]; Lean
    /// `Dominance.Contested`).
    pub fn contested(&self, e: &EpochId) -> bool {
        self.node(e).is_some_and(|n| !n.children.is_empty()) && self.winner_id(e).is_none()
    }

    /// The user's answer at `e`, if it names a rekey from `e` that keeps `m`
    /// (Lean `Dominance.Keeps`).
    fn answer<'a>(&self, e: &EpochId, m: &str, stay: &'a Answers) -> Option<&'a String> {
        let n = self.node(e)?;
        stay.get(&e.id).filter(|a| n.children.contains(a) && self.is_member(&self.nodes[*a].epoch, m))
    }

    /// The contested epoch `e` as `m` sees it, with the rekey it is `on`.
    fn contest(&self, e: &EpochId, m: &str, on: Option<String>) -> Contest {
        let sides = self.node(e).into_iter().flat_map(|n| &n.children).filter_map(|k| {
            let n = &self.nodes[k];
            n.doc.as_ref().map(|d| Side { doc: k.clone(), issuer: d.issuer.clone(), open: self.is_member(&n.epoch, m) })
        });
        Contest { at: e.clone(), sides: sides.collect(), on }
    }

    /// Does the rekey `id` remove `m`?
    fn removes(&self, id: &str, m: &str) -> bool {
        self.nodes.get(id).and_then(|n| n.doc.as_ref()).is_some_and(|d| d.removed.iter().any(|r| r == m))
    }

    /// My chain as known in an epoch (anchor or admitted); None otherwise.
    fn members_chain(&self, e: &EpochId, m: &str) -> Option<Chain> {
        self.node(e).and_then(|n| n.members.get(m).cloned()).or_else(|| self.admits.get(&e.id).and_then(|a| a.get(m)).map(|a| a.member.clone()))
    }
}

/// What is left of a removal intent (§13.6: kept until applied, re-issued
/// after moving to the winning branch): its targets still members of the
/// epoch the device is in. Empty: done (applied by me or by someone else,
/// or void because the target was never or is no longer a member).
pub fn intent_left(targets: &BTreeSet<MemberId>, members: &BTreeMap<MemberId, Chain>) -> BTreeSet<MemberId> {
    targets.iter().filter(|t| members.contains_key(*t)).cloned().collect()
}

/// How many frozen replicas a device keeps, as many as old rooms (§13.5).
pub const FROZEN_MAX: usize = 3;

/// A frozen replica a device keeps ([`kept_frozen`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeptFrozen {
    pub epoch: EpochId,
    pub until: u64,
    /// Hand its base out in that epoch's room: no rekey from it wins, so a
    /// walk can end there.
    pub serve: bool,
}

/// Which of the replicas a device froze when it left their epochs it keeps
/// (§13.4), and which it serves. `frozen`: `(epoch, until ms)`; `at`: the
/// epoch the device is in. Kept: until its time, not [`Tree::closed_off`],
/// not the epoch the device is back in, the [`FROZEN_MAX`] latest. The rest
/// is to be deleted. An epoch whose rekey is not known yet is kept unserved.
pub fn kept_frozen(t: &Tree, at: &EpochId, now: u64, frozen: &[(EpochId, u64)]) -> Vec<KeptFrozen> {
    let mut out: Vec<KeptFrozen> = frozen
        .iter()
        .filter(|(e, until)| *until > now && e != at && !t.closed_off(e))
        .map(|(e, until)| KeptFrozen { epoch: e.clone(), until: *until, serve: t.node(e).is_some() && t.winner_id(e).is_none() })
        .collect();
    out.sort_by(|a, b| b.until.cmp(&a.until).then_with(|| a.epoch.id.cmp(&b.epoch.id)));
    out.truncate(FROZEN_MAX);
    out
}

/// What a device does about the documents it knows (§13.4–13.6): the one
/// rule of the desktop and the web app, from [`choose`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Decision {
    /// No rekey moves me: stay in my epoch.
    Stay,
    /// Follow to `to` (§13.4): `path` from epoch 0, `cut` of its rekey (the
    /// fresh replica holds the base once its vector covers it), `cuts` for
    /// [`crate::Replica::set_epoch`] with `fps`, the fingerprints of the
    /// path. `moved`: `to` is not below my epoch (a more senior branch,
    /// §13.6: carry my edits across).
    Follow { path: Vec<EpochId>, to: EpochId, cut: VClock, cuts: BTreeMap<u32, VClock>, #[serde(default)] fps: BTreeMap<u32, String>, moved: bool },
    /// Out of the library (§13.6's screen): removed by `by` (issuer member
    /// ids, with the documents `docs`), or `outvoted` (I am on a branch that
    /// lost to a rekey removing me: I may keep it as my own copy).
    Removed { by: Vec<MemberId>, docs: Vec<String>, outvoted: bool },
    /// Rekeys from my epoch did not know me yet: wait for a member to admit me.
    Waiting { epoch: EpochId },
    /// The library has disconnected a device and no document names this one:
    /// the new identity of a backup's restored copy. Not removed (nobody
    /// could have), and no member admits it by itself ([`may_readmit`]): the
    /// user re-pairs with a code that takes an unknown device (§13.7).
    Unknown,
    /// My epoch is contested and I am on none of its branches: ask the user
    /// which side to follow (an open [`Side`]), and put the answer in
    /// `stay`. Until then no replica sync in this epoch (§13.6): both sides
    /// hold its key. A device already on a branch gets `Stay` / `Follow`
    /// instead; [`Choice::contested`] tells it what to show.
    Contested(Contest),
}

/// Decide for member `me` (known by `chain`) living in epoch `at`, with its
/// user's answers at contested epochs (`stay`).
pub fn decide(t: &Tree, me: &str, chain: &[Card], at: &EpochId, stay: &Answers) -> Decision {
    let mut ch = choose(t, me, chain, at, stay);
    let to = ch.path.last().cloned().unwrap_or_default();
    // The walk can end above my epoch: the branch I am on is barred now and
    // nothing from there keeps me. Never follow backwards.
    if to != *at && !t.path_to(at).contains(&to) {
        let Some(doc) = t.node(&to).and_then(|n| n.doc.clone()) else { return Decision::Stay };
        return Decision::Follow { moved: !ch.path.contains(at), cuts: t.cuts_to(&to), fps: path_fps(&ch.path), cut: doc.cut, to, path: ch.path };
    }
    let issuers = |ids: &[String]| ids.iter().filter_map(|d| t.nodes.get(d).and_then(|n| n.doc.as_ref()).map(|d| d.issuer.clone())).collect::<Vec<_>>();
    match ch.stop.as_str() {
        "removed" if unnamed(t, me, chain) => Decision::Unknown,
        "removed" => {
            let docs = if ch.removed_by.is_empty() { t.winner_id(&to).map(|w| vec![w.clone()]).unwrap_or_default() } else { ch.removed_by.clone() };
            Decision::Removed { by: issuers(&docs), docs, outvoted: false }
        }
        "waiting" => Decision::Waiting { epoch: to },
        "contested" => ch.contested.pop().map_or(Decision::Stay, Decision::Contested),
        _ => match ch.outvoted.as_ref().and_then(|e| t.nodes.get(e)).and_then(|n| t.winner_id(&n.epoch)) {
            Some(w) => Decision::Removed { by: issuers(std::slice::from_ref(w)), docs: vec![w.clone()], outvoted: true },
            None => Decision::Stay,
        },
    }
}

/// One card of its own, and no rekey lists or removes `me`, no admission
/// is of it: nothing a member issued is about this device. (A chain of one
/// card is also the library's creator's, which the documents do name.)
fn unnamed(t: &Tree, me: &str, chain: &[Card]) -> bool {
    chain.len() == 1
        && !t.admits.values().any(|a| a.contains_key(me))
        && !t.nodes.values().any(|n| n.members.contains_key(me) || n.doc.as_ref().is_some_and(|d| d.removed.iter().any(|r| r == me)))
}

#[cfg(test)]
mod tests;
