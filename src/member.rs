//! 연결 끊기 on the desktop (docs/PROTOCOL.md §12.6):
//! this device's identity and member record, the documents it holds, the
//! key ring of its path, removing devices (issuing a rekey), following one,
//! admitting devices the rekeys did not know, and the "removed" state.
//!
//! Where things live:
//! - app data `sync/<path hash>-member.json` ([`MemberFile`]): identity
//!   private keys (sealed with the epoch-0 library key), my chain, every
//!   rekey and admission known, pending removal intents, a follow in
//!   progress (with the replay still to do), the rooms to linger in, and the
//!   keys of the replicas frozen in epochs left ([`FrozenEpoch`]).
//! - library folder `frozen/<epoch id>.json`: those replicas (§13.4).
//! - library folder `keyring.json` ([`KeyRing`]): the path of epochs and the
//!   forward links, so the password (whose bundle stays at its base epoch)
//!   opens the current key before the replica is read.
//! - DPAPI remembers the whole ring (`dpapi::remember`).
//!
//! Crash safety. Issuing: the rekey is saved (with `issuing`) before the
//! store moves; on restart an unfinished issue resumes (the new key is in the
//! rekey's wrap for me). Following: the target and the log are saved
//! before the store is reset ([`Store::reset_replica`] is atomic and keeps
//! the files); the replay runs once the base is in and is retried until
//! nothing is left. The own-edit log itself is journaled with the commits.
//! A replica that holds its epoch's base is kept frozen when a follow leaves
//! that epoch (written by the store before it switches), handed out in that
//! room while a walk can still end there, and taken back on a return.

use crate::crypto::{self, Key, Keys};
use crate::i18n::tr;
use crate::session::{Res, Session};
use gleanash_core::member::carry::{self, Ctx, Edit, Write};
use gleanash_core::member::keychain::{self, Bundle};
use gleanash_core::member::*;
use gleanash_core::merge::{kind, LIBRARY};
use gleanash_core::{Op, Record, VClock, Version};
use gleanash_ident::Identity;
use gleanash_net::keys::{repair_proof, repair_proof_ok, RoomSecrets};
use gleanash_net::pairing::{PairError, PairSession};
use gleanash_store::{KeyBundle, Start, Store};
use gleanash_sync::{decide_here, overruled, repaired};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// The library keys of every epoch on my path, oldest first (index = epoch number).
pub type Ring = Vec<Key>;

/// Why a re-pair is refused.
pub(crate) fn text_repair_refused() -> &'static str {
    tr("다시 연결을 거절당했습니다. 코드를 보여 주는 기기의 '기기 추가'에서 '처음 보는 기기 연결'을 켜고 새 코드를 넣어 주세요. 그래도 거절되면 두 기기를 모두 최신판으로 업데이트해 주세요")
}
/// A code shown after a 연결 끊기 needs the library password (§13.7).
pub(crate) fn text_pair_password() -> &'static str {
    tr("연결을 끊은 뒤에는 기기를 추가할 때 스크랩북 비밀번호가 필요합니다. '기기 추가'를 다시 눌러 주세요")
}
/// Stopped at a contested epoch (§13.6): it takes no device and issues
/// nothing until its user picks a side.
fn text_contested() -> &'static str {
    tr("두 기기가 서로의 연결을 끊었습니다. 어느 쪽을 따를지 먼저 골라 주세요")
}
/// Not a member known here, in a library that has disconnected a device.
pub(crate) fn text_repair_unknown() -> &'static str {
    tr("처음 보는 기기라 다시 연결을 거절했습니다. 백업에서 복원한 PC처럼 직접 다시 연결하려는 기기가 맞으면 '처음 보는 기기 연결'을 켜고 새 코드를 보여 주세요")
}
pub(crate) fn text_repair_removed() -> &'static str {
    tr("연결을 끊은 기기는 다시 연결할 수 없습니다. 그 기기의 데이터를 지운 뒤 '기기 추가'로 새로 연결해 주세요")
}

/// What the person showing a pairing code chose for it (§13.7).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PairOpts {
    /// Take the re-pair of a device that is no member known here (a PC
    /// restored from a backup). It matters once a device was disconnected:
    /// the disconnected one could ask the same way.
    pub restored: bool,
    /// The ring of my epoch under the library password, made for this code
    /// ([`Session::pair_opts`]); not kept anywhere else.
    pub ring: Option<KeyBundle>,
}

/// Old rooms are kept for this long after leaving them (§13.5), at most 3.
pub const LINGER_MS: u64 = 180 * 24 * 3600 * 1000;
pub const LINGER_ROOMS: usize = 3;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A follow in progress (§13.4).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Follow {
    pub to: EpochId,
    pub path: Vec<EpochId>,
    pub cut: VClock,
    pub cuts: BTreeMap<u32, VClock>,
    /// Log entries still to replay (pending ones wait for their record).
    pub todo: Vec<Edit>,
    /// The store was reset into `to`.
    pub reset: bool,
    /// The base is in (the vector covers the cut).
    pub based: bool,
    /// This device's id before the follow: its device entry moves to the new
    /// id when the follow ends (`Session::move_device_entry`).
    pub prev: String,
}

/// `todo` for a follow or an issue that starts now: the entries that wait from
/// an earlier one (a follow whose base has not come, or the held ones) and are
/// not in `todo` already go first. The log has what my commits wrote, but the
/// entries a follow carried ([`carry::adopt`]) are only in the follow's `todo`
/// or in `held` until a replay commits them: starting from the log alone lost
/// a photo a second rekey overtook the first follow with.
fn with_waiting(mf: &MemberFile, todo: Vec<Edit>) -> Vec<Edit> {
    let waiting = mf.follow.as_ref().map(|f| &f.todo).or(mf.held.as_ref().map(|h| &h.todo));
    let mut out: Vec<Edit> = vec![];
    for e in waiting.into_iter().flatten() {
        if !todo.contains(e) && !out.contains(e) {
            out.push(e.clone());
        }
    }
    out.extend(todo);
    out
}

/// Own-edit log entries a finished follow could not replay yet (VERIFY_FINDINGS
/// G8): their record is not here yet, or it is in a locked folder whose key is
/// not open on this device. The follow itself is over (store reset, base in,
/// one replay round done), so this device is not "following" any more: it can
/// disconnect devices, its removal intents are issued again, the screen does
/// not say "키를 바꾸는 중". The entries are retried after every remote change
/// and when a folder is opened; they stay in the store's own-edit log too, so
/// a later follow or issue carries them (R3). They count in `local_writes` (G6).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Held {
    /// The epoch path they wait in (the replay's context).
    pub path: Vec<EpochId>,
    pub todo: Vec<Edit>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Removed {
    /// Who removed me (member ids), and whether a mutual removal was lost.
    pub by: Vec<MemberId>,
    pub outvoted: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MemberFile {
    pub lib: String,
    /// Identity private keys (sign ‖ rk), sealed with the epoch-0 key.
    pub ident: String,
    pub chain: Chain,
    pub rekeys: Vec<Rekey>,
    pub admits: Vec<Admit>,
    /// Removal intents (§13.6): kept with the rekey that applied them, so a
    /// move to a more senior branch (where that rekey is not on the path)
    /// issues them again. Dropped when someone else's rekey on my path did
    /// it, and after the linger window.
    pub intents: Vec<Intent>,
    /// A rekey I issued whose store move may not have finished.
    pub issuing: Option<String>,
    pub follow: Option<Follow>,
    /// Entries left after a follow (or an issue), waiting for their record or key.
    pub held: Option<Held>,
    /// Older rooms to linger in: (epoch, until ms).
    pub lingers: Vec<(EpochId, u64)>,
    /// Replicas frozen in epochs left (§13.4), while kept (`kept_frozen`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub frozen: Vec<FrozenEpoch>,
    pub removed: Option<Removed>,
    pub waiting: bool,
    /// Waiting at an epoch above mine: my branch lost and the winner does not
    /// know this device. That epoch's room is lingered in, to hear
    /// the admission there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_at: Option<EpochId>,
    /// Waiting as a device no document names (a restored backup's new
    /// identity): only a re-pair brings it in.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unknown: bool,
    /// Devices this one connected (admitted, or paired and seen to have
    /// opened the library), admitted again where a move to another branch
    /// leaves them unknown (§13.7).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub connected: Vec<Connected>,
    /// "내가 한 일이 아닙니다 · 이 기기의 사본으로 계속 쓰기": stay on my branch.
    pub keep_branch: bool,
    /// My user's answers at contested epochs (§13.6): epoch id → the rekey to
    /// follow. This device's own; a re-pair replaces them.
    pub answers: Answers,
    /// Checkpoints of the replica's vector by local time: what a
    /// follow may carry besides my own edits ([`carry::adopt`]).
    #[serde(skip_serializing_if = "carry_seen_empty")]
    pub seen: carry::Seen,
    /// Versions the checksum repair took back, by local time: a
    /// follow does not carry one that came back after the checkpoint it
    /// goes by ([`carry::adopt`]). The store keeps the live log
    /// ([`Store::revived`]); this is its saved copy.
    #[serde(skip_serializing_if = "carry::Revived::is_empty")]
    pub revived: carry::Revived,
    /// When this device first received each rekey document (document id →
    /// local time): a follow counts a rekey at the earlier of that
    /// and its issuer's `at` ([`carry::carry_time`]).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub heard: BTreeMap<String, u64>,
}

fn carry_seen_empty(s: &carry::Seen) -> bool {
    s.0.is_empty()
}

/// A device connected here: the chain this one gave it, and when. Kept for
/// the linger window.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connected {
    pub chain: Chain,
    pub at: u64,
}

const CONNECTED_MAX: usize = 256;

/// The replica of an epoch left (the store's `frozen/<epoch id>.json`) with
/// what it takes to go back to that room: the key ring up to it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrozenEpoch {
    pub epoch: EpochId,
    pub until: u64,
    /// Epochs from epoch 0 to it.
    pub path: Vec<EpochId>,
    /// Their library keys one after another, sealed with the epoch-0 key.
    pub keys: String,
}

fn frozen_aad(lib: &str, e: &EpochId) -> String {
    format!("gleanash:frozen:{lib}:{}", e.id)
}

impl FrozenEpoch {
    fn new(lib: &str, until: u64, path: &[EpochId], ring: &[Key]) -> Option<FrozenEpoch> {
        let epoch = path.last()?.clone();
        let ring = ring.get(..=epoch.n as usize)?;
        let keys = crypto::seal_b64(ring.first()?, &frozen_aad(lib, &epoch), &zeroize::Zeroizing::new(ring.concat()));
        Some(FrozenEpoch { epoch, until, path: path.to_vec(), keys })
    }
    /// The key of epoch `e`, if `e` is on this one's path.
    fn key_of(&self, lib: &str, dk0: &Key, e: &EpochId) -> Option<Key> {
        if self.path.get(e.n as usize) != Some(e) {
            return None;
        }
        let raw = zeroize::Zeroizing::new(crypto::open_b64(dk0, &frozen_aad(lib, &self.epoch), &self.keys)?);
        raw.chunks_exact(32).nth(e.n as usize)?.try_into().ok()
    }
}

/// One side of a contest, for the window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SideView {
    /// What an answer names.
    pub doc: String,
    /// Who issued it, and the device's name.
    pub member: MemberId,
    pub name: String,
    /// It keeps this device: it can be chosen.
    pub open: bool,
    /// Issued by this device.
    pub this: bool,
}

/// A contested epoch this device is stopped at (`on` None: ask) or went past
/// (`on`: the side it is on; not `answered`: tell the user).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ContestView {
    pub at: EpochId,
    pub sides: Vec<SideView>,
    pub on: Option<String>,
    pub answered: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Intent {
    pub targets: BTreeSet<MemberId>,
    /// My rekey that applied it (None: not yet).
    pub by: Option<String>,
    pub at: u64,
}

/// `keyring.json` in the library folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyRing {
    /// Epochs from epoch 0 to the current one.
    pub path: Vec<EpochId>,
    /// Forward links by epoch id: `seal(DK_prev, link_aad, DK)`.
    pub links: BTreeMap<String, String>,
    /// The path before a move of the store into another epoch (a follow, an
    /// issue) that may not have happened yet: [`KeyRing::settle`] keeps the
    /// one of the two that ends at the store's epoch label.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prev: Vec<EpochId>,
}

/// The path ends at the store's epoch label (number, fingerprint; a store
/// without fingerprints compares by number).
pub(crate) fn ends_at(path: &[EpochId], label: &(u32, String)) -> bool {
    path.last().is_some_and(|e| e.n == label.0 && (e.n == 0 || label.1.is_empty() || e.fp() == label.1))
}

impl KeyRing {
    pub fn load(dir: &Path) -> KeyRing {
        std::fs::read(dir.join("keyring.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    /// `keyring.json` as the store says (VERIFY_FINDINGS K1): a move into
    /// another epoch writes the new path with the old one in `prev`, then
    /// moves the store (the commit point), then drops `prev`. After a crash
    /// in between, the path that ends at the store's label is in effect; the
    /// links of both stay.
    pub fn settle(dir: &Path, label: &(u32, String)) -> KeyRing {
        let mut kr = KeyRing::load(dir);
        if kr.prev.is_empty() {
            return kr;
        }
        if !ends_at(&kr.path, label) && ends_at(&kr.prev, label) {
            kr.path = std::mem::take(&mut kr.prev);
        } else {
            kr.prev.clear();
        }
        if let Err(e) = kr.save(dir) {
            eprintln!("member: settling keyring.json: {e}");
        }
        kr
    }
    /// The first half of a move: the new path, the old one kept in `prev`.
    fn moving_to(&mut self, path: &[EpochId]) {
        if self.path != path {
            self.prev = std::mem::replace(&mut self.path, path.to_vec());
        }
    }
    pub fn save(&self, dir: &Path) -> Res<()> {
        write_atomic(&dir.join("keyring.json"), &serde_json::to_vec_pretty(self).unwrap_or_default())
    }
    /// What a pairing bundle brought (`path`, `links`).
    pub fn from_offer(extra: &serde_json::Map<String, serde_json::Value>) -> KeyRing {
        KeyRing {
            path: extra.get("path").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default(),
            links: extra.get("links").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default(),
            prev: vec![],
        }
    }
}

fn write_atomic(p: &Path, bytes: &[u8]) -> Res<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("tmp");
    let r = (|| -> std::io::Result<()> {
        use std::io::Write as _;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, p)
    })();
    r.map_err(|e| e.to_string())
}

fn member_path(app: &Path, dir: &Path) -> PathBuf {
    app.join("sync").join(format!("{}-member.json", crate::dpapi::path_hash(dir)))
}

impl MemberFile {
    pub fn load(app: &Path, dir: &Path) -> MemberFile {
        std::fs::read(member_path(app, dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self, app: &Path, dir: &Path) -> Res<()> {
        write_atomic(&member_path(app, dir), &serde_json::to_vec(self).unwrap_or_default())
    }
    pub fn tree(&self) -> Tree {
        let ok = gleanash_ident::verify_all(&Tree::checks(&self.rekeys, &self.admits));
        Tree::build(&self.lib, &self.rekeys, &self.admits, &ok)
    }
    pub fn me(&self) -> MemberId {
        self.chain.last().map(Card::id).unwrap_or_default()
    }
    fn add_docs(&mut self, rekeys: Vec<Rekey>, admits: Vec<Admit>) -> bool {
        let mut changed = false;
        for r in rekeys {
            if r.lib == self.lib && !self.rekeys.iter().any(|x| x.id() == r.id()) && self.rekeys.len() < 1024 {
                self.heard.entry(r.id()).or_insert_with(gleanash_store::now_ms);
                self.rekeys.push(r);
                changed = true;
            }
        }
        for a in admits {
            if a.lib == self.lib && !self.admits.contains(&a) && self.admits.len() < 4096 {
                self.admits.push(a);
                changed = true;
            }
        }
        changed
    }
    /// Remember the device `chain` ends at: one entry each, the latest chain.
    fn remember_connected(&mut self, chain: &Chain, at: u64) {
        let Some(id) = chain.last().map(Card::id) else { return };
        self.connected.retain(|c| c.chain.last().is_some_and(|x| x.id() != id));
        self.connected.push(Connected { chain: chain.clone(), at });
        let over = self.connected.len().saturating_sub(CONNECTED_MAX);
        self.connected.drain(..over);
    }
    fn not_waiting(&mut self) {
        self.waiting = false;
        self.waiting_at = None;
        self.unknown = false;
    }
}

fn ident_aad(lib: &str) -> String {
    format!("gleanash:ident:{lib}")
}

/// This device's identity (format v4: ML-DSA-87 signing key and ML-KEM-1024
/// recipient key, `gleanash_ident::Identity`). Stored sealed as a version
/// byte `4` and the 96 private bytes; identities of earlier formats are not
/// read (their libraries are refused on open).
#[derive(Clone)]
pub(crate) struct Ident(Identity);

const IDENT_FORMAT: u8 = 4;

impl Ident {
    pub(crate) fn generate() -> Ident {
        Ident(Identity::generate())
    }

    pub(crate) fn from_stored(raw: &[u8]) -> Option<Ident> {
        match raw.split_first() {
            Some((&IDENT_FORMAT, rest)) => Identity::from_bytes(rest).map(Ident),
            _ => None,
        }
    }

    pub(crate) fn stored(&self) -> zeroize::Zeroizing<Vec<u8>> {
        let mut out = zeroize::Zeroizing::new(vec![IDENT_FORMAT]);
        out.extend_from_slice(&self.0.to_bytes());
        out
    }

    pub(crate) fn sign_public(&self) -> String {
        self.0.sign_public()
    }

    pub(crate) fn rk_public(&self) -> String {
        self.0.rk_public()
    }

    pub(crate) fn member_id(&self) -> String {
        self.0.member_id()
    }

    pub(crate) fn sign(&self, msg: &str) -> String {
        self.0.sign(msg)
    }

    pub(crate) fn unwrap_rekey(&self, doc: &Rekey) -> Option<Key> {
        self.0.unwrap_rekey(doc)
    }

    pub(crate) fn unwrap_admit(&self, a: &Admit) -> Option<Vec<Key>> {
        self.0.unwrap_admit(a)
    }

    pub(crate) fn finish_rekey(&self, doc: &mut Rekey, dk: &Key) -> Option<()> {
        gleanash_ident::finish_rekey(doc, dk, &self.0)
    }

    pub(crate) fn finish_admit(&self, a: &mut Admit, ring: &[Key]) -> Option<()> {
        gleanash_ident::finish_admit(a, ring, &self.0)
    }
}

fn seal_ident(lib: &str, dk0: &Key, id: &Ident) -> String {
    crypto::seal_b64(dk0, &ident_aad(lib), &id.stored())
}

fn open_ident(lib: &str, dk0: &Key, sealed: &str) -> Option<Ident> {
    let raw = crypto::open_b64(dk0, &ident_aad(lib), sealed)?;
    Ident::from_stored(&raw)
}

/// A self-signed epoch-0 card: the root of a new (bound) library, or of a
/// device of a library made before §13 (§13.9: every such card is a root).
fn root_card(lib: &str, id: &Ident, at: u64) -> Card {
    let (s, e) = (id.sign_public(), id.rk_public());
    let me = id.member_id();
    let g = EpochId::genesis();
    let sig = id.sign(&cert_input(lib, &s, &e, &me, &g, at));
    Card { sign: s, rk: e, cert: Cert { by: me, epoch: g, at, sig } }
}

/// A new library: this device is its root.
pub(crate) fn new_root(app: &Path, dir: &Path, lib: &str, dk: &Key, id: &Ident) -> Res<()> {
    let mf = MemberFile { lib: lib.into(), ident: seal_ident(lib, dk, id), chain: vec![root_card(lib, id, gleanash_store::now_ms())], ..Default::default() };
    mf.save(app, dir)?;
    KeyRing { path: vec![EpochId::genesis()], ..Default::default() }.save(dir)
}

/// The documents a pairing bundle or a repair answer carries: `docs`, a
/// [`DocSet`] with every card once (docs/PQC_DESIGN.md §3).
pub(crate) fn bundle_docs(extra: &serde_json::Map<String, serde_json::Value>) -> (Vec<Rekey>, Vec<Admit>) {
    let set: DocSet = extra.get("docs").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    let (r, a, un) = set.unpack(&|_| None);
    if !un.missing.is_empty() {
        eprintln!("member: {} documents of the bundle name cards it does not carry", un.rekeys.len() + un.admits.len());
    }
    (r, a)
}

/// The hello fields a device sends when it pairs or re-pairs: its format,
/// its keys.
pub(crate) fn hello_keys(id: &Ident) -> serde_json::Map<String, serde_json::Value> {
    let mut h = serde_json::Map::new();
    h.insert("v".into(), FORMAT.into());
    h.insert("sign".into(), id.sign_public().into());
    h.insert("rk".into(), id.rk_public().into());
    h
}

/// The epoch a pairing bundle puts the new device in, and its cuts.
pub fn joined_epoch(extra: &serde_json::Map<String, serde_json::Value>) -> (u32, BTreeMap<u32, VClock>, BTreeMap<u32, String>) {
    let kr = KeyRing::from_offer(extra);
    let (rekeys, _) = bundle_docs(extra);
    let at = kr.path.last().cloned().unwrap_or_default();
    let lib = rekeys.first().map(|r| r.lib.clone()).unwrap_or_default();
    let ok = gleanash_ident::verify_all(&Tree::checks(&rekeys, &[]));
    let t = Tree::build(&lib, &rekeys, &[], &ok);
    (at.n, t.cuts_to(&at), path_fps(&kr.path))
}

/// A device that joined by pairing: its identity (made before it said
/// hello), the certificate the offering device signed, the documents.
pub fn joined(app: &Path, dir: &Path, lib: &str, ring: &Ring, offer: &crate::pairing::JoinOffer) -> Res<()> {
    let x = &offer.extra;
    let get = |k: &str| x.get(k).cloned().unwrap_or_default();
    let mut mf = MemberFile { lib: lib.into(), ..Default::default() };
    let id = match &offer.ident {
        Some(raw) => Ident::from_stored(raw).ok_or("identity")?,
        None => Ident::generate(),
    };
    mf.ident = seal_ident(lib, &ring[0], &id);
    let chain: Chain = serde_json::from_value(get("chain")).unwrap_or_default();
    mf.chain = if chain.last().is_some_and(|c| c.sign == id.sign_public()) { chain } else { vec![root_card(lib, &id, gleanash_store::now_ms())] };
    let (rekeys, admits) = bundle_docs(x);
    mf.add_docs(rekeys, admits);
    mf.save(app, dir)?;
    let mut kr = KeyRing::from_offer(x);
    if kr.path.is_empty() {
        kr.path = vec![EpochId::genesis()];
    }
    // The forward links of my path, from the ring: the library's password
    // bundle may stop short of it, and a code brings none.
    for (i, ep) in kr.path.iter().enumerate().skip(1) {
        if let (Some(prev), Some(dk)) = (ring.get(i - 1), ring.get(i)) {
            kr.links.entry(ep.id.clone()).or_insert_with(|| gleanash_ident::seal_link(prev, lib, ep, dk));
        }
    }
    kr.save(dir)
}

/// The ring from the password: the bundle's ring up to where it meets the
/// path (its base, or epoch 0 for a base on a branch this device has left:
/// VERIFY_FINDINGS K1), then the forward links of the path.
pub fn open_with_password(password: &str, lib: &str, b: &KeyBundle, kr: &KeyRing) -> Res<Ring> {
    let wrong = || tr("비밀번호가 틀렸습니다").to_string();
    let mut ring: Ring = if b.e == 0 {
        vec![crypto::open_bundle(password, b).ok_or_else(wrong)?]
    } else {
        if !crypto::iter_ok(b.iter) {
            return Err(wrong());
        }
        let cb = Bundle { e: b.e, eid: b.eid.clone(), salt: b.salt.clone(), iter: b.iter, wrapped_dk: b.wrapped_dk.clone(), ..Default::default() };
        gleanash_ident::open_ring(password, lib, &cb).ok_or_else(wrong)?
    };
    if kr.path.len() <= 1 {
        return Ok(ring);
    }
    let cb = Bundle { e: b.e, eid: b.eid.clone(), ..Default::default() };
    let plan = keychain::unlock_plan(&cb, &kr.path, &kr.links).map_err(|_| tr("이 기기의 열쇠가 이어지지 않습니다. 다른 기기에서 스크랩북 비밀번호를 다시 정해 주세요").to_string())?;
    ring.truncate(plan.start + 1);
    for (to, sealed) in plan.links {
        let k = gleanash_ident::open_link(ring.last().unwrap(), lib, &to, &sealed).ok_or_else(wrong)?;
        ring.push(k);
    }
    Ok(ring)
}

/// Extend a ring (remembered or from the password) to the store's epoch
/// from the documents this device holds: its wraps, its admissions.
pub fn complete_ring(app: &Path, store: &Store, mut ring: Ring) -> Ring {
    let dir = store.dir().to_path_buf();
    let mf = MemberFile::load(app, &dir);
    let (e, _) = store.epoch();
    if ring.len() > e as usize || mf.ident.is_empty() {
        return ring;
    }
    let Some(id) = open_ident(&mf.lib, &ring[0], &mf.ident) else { return ring };
    let t = mf.tree();
    let kr = KeyRing::load(&dir);
    let at = kr.path.last().cloned().unwrap_or_default();
    for ep in t.path_to(&at).iter().skip(ring.len()) {
        let from_doc = t.node(ep).and_then(|n| n.doc.as_ref()).and_then(|d| id.unwrap_rekey(d));
        let from_admit = t.admits.get(&ep.id).and_then(|a| a.get(&id.member_id())).and_then(|a| id.unwrap_admit(a)).and_then(|r| r.get(ep.n as usize).copied());
        match from_doc.or(from_admit) {
            Some(k) => ring.push(k),
            None => break,
        }
    }
    ring
}

/// The one-time upgrade of a store past epoch 0 from before epoch labels
/// carried fingerprints (VERIFY_FINDINGS G4): its path from `keyring.json`
/// gives them; `Store::set_epoch` with the store's own epoch and cuts
/// relabels its versions from that path, drops deletes under ids without a
/// fingerprint, and takes an id with one. Peers not upgraded yet are refused
/// (`Screened`) until they are. A key ring whose path does not end at the
/// store's epoch cannot say which epochs they were: left as it is (labels by
/// number, as before), with a message.
pub fn upgrade_labels(store: &Store, kr: &KeyRing) {
    if !store.needs_fps() {
        return;
    }
    let (n, cuts) = store.epoch();
    match kr.path.last() {
        Some(at) if at.n == n && kr.path.len() == n as usize + 1 => match store.set_epoch(n, path_fps(&kr.path), cuts) {
            Ok(dev) => eprintln!("member: epoch labels now carry fingerprints (VERIFY_FINDINGS G4); continuing as {dev}"),
            Err(e) => eprintln!("member: upgrading epoch labels: {e:?}"),
        },
        _ => eprintln!("member: the store is in epoch {n} but keyring.json has no path to it; epoch labels stay without fingerprints"),
    }
}

// ---------------------------------------------------------------- the session's share

/// Membership state of an open library (in the session).
#[derive(Default)]
pub struct MemberState {
    pub file: Mutex<MemberFile>,
    /// What the engine decided last (for the window and the control hook).
    pub decision: Mutex<Option<Decision>>,
    /// "키를 바꾸는 중 · 다시 받는 중": (done, total) dots of the base.
    pub progress: Mutex<Option<(u64, u64)>>,
    /// The contested epochs on this device's way ([`Session::refresh_contests`]).
    contests: Mutex<Vec<Contest>>,
    busy: Mutex<()>,
    /// When [`MemberFile::seen`] was last saved (ms).
    seen_saved: Mutex<u64>,
    /// Tests: stop a follow after this durable step, as a crash there would.
    #[cfg(test)]
    pub(crate) crash_at: Mutex<Option<usize>>,
    /// Tests: run between taking an issue's cut and moving the store to the
    /// new epoch (what the engine or another thread could do there).
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    pub(crate) issue_hook: Mutex<Option<Box<dyn Fn() + Send>>>,
}

/// Run once a session exists: identity, member record, documents to the
/// engine on start, an unfinished issue or follow resumed.
pub fn attach(s: &Arc<Session>) {
    let dir = s.dir();
    let mut mf = MemberFile::load(&s.app, &dir);
    let keys = s.keys();
    let dk0 = keys.ring.first().copied().unwrap_or(keys.dk);
    if mf.lib.is_empty() {
        mf.lib = s.lib_id();
    }
    if mf.ident.is_empty() || open_ident(&mf.lib, &dk0, &mf.ident).is_none() {
        // A library made before §13 (§13.9), or one joined through an
        // older pairing: a self-signed epoch-0 card (a root in a legacy library).
        let id = Ident::generate();
        mf.ident = seal_ident(&mf.lib, &dk0, &id);
        mf.chain = vec![root_card(&mf.lib, &id, gleanash_store::now_ms())];
    }
    let _ = mf.save(&s.app, &dir);
    KeyRing::settle(&dir, &s.store.label());
    if KeyRing::load(&dir).path.is_empty() {
        let _ = KeyRing { path: vec![EpochId::genesis()], ..Default::default() }.save(&dir);
    }
    upgrade_labels(&s.store, &KeyRing::load(&dir));
    *lock(&s.member.file) = mf;
    s.refresh_contests();
    // (the member record is written with the device record: Session::ensure_device)
    resume(s);
    s.prune_frozen();
}

impl Session {
    /// No issue or follow is running (tests).
    #[allow(dead_code)]
    pub(crate) fn member_idle(&self) -> bool {
        self.member.busy.try_lock().is_ok()
    }

    /// An issue or a follow is under way: it moves this device's entry to
    /// the new device id itself (with the new keys, the old entry once the
    /// base is in), so the store watcher leaves it alone.
    pub(crate) fn member_moves_device(&self) -> bool {
        let mf = self.member_file();
        mf.issuing.is_some() || mf.follow.is_some()
    }

    pub(crate) fn identity(&self) -> Option<Ident> {
        let mf = lock(&self.member.file);
        let k = self.keys();
        open_ident(&mf.lib, k.ring.first().unwrap_or(&k.dk), &mf.ident)
    }

    /// The epoch the store lives in (its id from `keyring.json`).
    pub fn epoch_id(&self) -> EpochId {
        KeyRing::load(&self.dir()).path.last().cloned().unwrap_or_default()
    }

    pub fn member_file(&self) -> MemberFile {
        lock(&self.member.file).clone()
    }

    /// After remote changes: a checkpoint of the replica's vector
    /// ([`carry::Seen`]), saved at most every 10 s (a lost one only
    /// makes a later follow carry less).
    pub(crate) fn note_seen(&self) {
        let v = self.store.with(|r| r.vector().clone());
        let revived = self.store.revived();
        let now = gleanash_store::now_ms();
        let mut mf = lock(&self.member.file);
        if mf.ident.is_empty() {
            return; // no membership yet
        }
        mf.seen.record(now, &v);
        // A repair is rare, and a follow must not lose it to a crash: saved at once.
        let revived_new = mf.revived.absorb(revived.dots.iter().cloned()) | (mf.revived.floor < revived.floor && {
            mf.revived.floor = revived.floor;
            true
        });
        let mut last = lock(&self.member.seen_saved);
        if revived_new || now.saturating_sub(*last) >= 10_000 {
            *last = now;
            if let Err(e) = mf.save(&self.app, &self.dir()) {
                eprintln!("member: saving the membership file: {e}");
            }
        }
    }

    fn save_member(&self, f: impl FnOnce(&mut MemberFile)) {
        let mut mf = lock(&self.member.file);
        f(&mut mf);
        if let Err(e) = mf.save(&self.app, &self.dir()) {
            eprintln!("member: saving the membership file: {e}");
        }
    }

    /// Chains from the member records (kind `m`) of the replica.
    pub fn chains(&self) -> Vec<Chain> {
        let keys = self.keys();
        self.store.with(|rep| rep.records().filter(|r| r.kind == gleanash_core::MEMBER).flat_map(|r| r.vers.iter().map(move |v| (r, v))).filter_map(|(r, v)| self.open_ver(&keys, r, v)).filter_map(|p| serde_json::from_str(&p).ok()).collect())
    }

    /// The members of my epoch (anchors, admitted, and members admitted
    /// since whose records are here), with their chains.
    pub fn members(&self) -> BTreeMap<MemberId, Chain> {
        let chains = self.chains();
        let ok = gleanash_ident::verify_all(&chains.iter().flat_map(|c| chain_checks(&self.lib_id(), c)).collect::<Vec<_>>());
        let mf = self.member_file();
        mf.tree().members_of(&self.epoch_id(), &chains, &ok)
    }

    /// Hand the engine everything (documents, verified; identity; rooms).
    pub(crate) fn sync_membership(&self) -> (Option<(MemberId, Chain, EpochId)>, (Vec<Rekey>, Vec<Admit>, Vec<SigCheck>)) {
        let mf = self.member_file();
        let ok: Vec<SigCheck> = gleanash_ident::verify_all(&Tree::checks(&mf.rekeys, &mf.admits)).into_iter().collect();
        (Some((mf.me(), mf.chain.clone(), self.epoch_id())), (mf.rekeys.clone(), mf.admits.clone(), ok))
    }

    /// Older rooms to be in now, the last left first: (epoch, its key, hand
    /// out the replica frozen there).
    pub(crate) fn linger_rooms(&self) -> Vec<(EpochId, Key, bool)> {
        let mf = self.member_file();
        let keys = self.keys();
        let now = gleanash_store::now_ms();
        // Only epochs of the path: after a move to a sibling branch the ring
        // holds that branch's key under the same number, and a room made with
        // it would be the main one again (as the web checks the key's id).
        let path = KeyRing::load(&self.dir()).path;
        let mut v: Vec<(u64, EpochId, Key, bool)> = mf.lingers.iter().filter(|(e, until)| *until > now && path.get(e.n as usize) == Some(e)).filter_map(|(e, until)| keys.ring.get(e.n as usize).map(|k| (*until, e.clone(), *k, false))).collect();
        // A frozen replica served also takes this device into a room off its
        // path (with the key kept with it).
        let dk0 = keys.ring.first().copied().unwrap_or(keys.dk);
        for k in self.kept_frozen(&mf).into_iter().filter(|k| k.serve) {
            let Some(key) = mf.frozen.iter().find(|f| f.epoch == k.epoch).and_then(|f| f.key_of(&mf.lib, &dk0, &k.epoch)) else { continue };
            v.retain(|x| x.1 != k.epoch);
            v.push((k.until, k.epoch, key, true));
        }
        v.sort_by_key(|x| std::cmp::Reverse(x.0));
        v.truncate(LINGER_ROOMS);
        v.into_iter().map(|(_, e, k, serve)| (e, k, serve)).collect()
    }

    /// Which of the frozen replicas are kept now, and which served (§13.4).
    fn kept_frozen(&self, mf: &MemberFile) -> Vec<KeptFrozen> {
        if mf.frozen.is_empty() {
            return vec![];
        }
        let list: Vec<(EpochId, u64)> = mf.frozen.iter().map(|f| (f.epoch.clone(), f.until)).collect();
        gleanash_core::member::kept_frozen(&mf.tree(), &self.epoch_id(), gleanash_store::now_ms(), &list)
    }

    /// Delete the frozen replicas no longer kept: closed off, past their time,
    /// or back in their epoch. Not while an issue or a follow runs.
    pub(crate) fn prune_frozen(&self) {
        if let Ok(_g) = self.member.busy.try_lock() {
            self.prune_frozen_locked();
        }
    }

    fn prune_frozen_locked(&self) {
        let mf = self.member_file();
        let keep: BTreeSet<String> = self.kept_frozen(&mf).into_iter().map(|k| k.epoch.id).collect();
        if mf.frozen.iter().any(|f| !keep.contains(&f.epoch.id)) {
            self.save_member(|f| f.frozen.retain(|x| keep.contains(&x.epoch.id)));
        }
        if self.store.is_read_only() {
            return;
        }
        if let Err(e) = self.store.keep_frozen(&keep) {
            eprintln!("member: deleting frozen replicas: {e}");
        }
    }

    fn push_docs(&self) {
        let (_, (r, a, ok)) = self.sync_membership();
        self.with_node(|n| n.set_docs(r.clone(), a.clone(), ok.clone()));
    }

    // ------------------------------------------------------------ engine notes

    /// Documents from a peer (`Note::DocsArrived`).
    pub(crate) fn docs_arrived(&self, rekeys: Vec<Rekey>, admits: Vec<Admit>) {
        let mut changed = false;
        self.save_member(|mf| changed = mf.add_docs(rekeys, admits));
        if changed {
            self.push_docs();
            // A contest can appear without the decision changing (this
            // device is on one of its sides).
            self.refresh_contests();
            self.prune_frozen(); // an epoch can be closed off now
            self.publish_status(false);
        }
    }

    /// The engine's decision (`Note::Membership`).
    pub(crate) fn decided(self: &Arc<Self>, d: Decision) {
        *lock(&self.member.decision) = Some(d.clone());
        self.refresh_contests();
        match d {
            Decision::Follow { .. } if self.member_file().keep_branch => {}
            Decision::Follow { path, to, cut, cuts, .. } => {
                let me = self.clone();
                std::thread::spawn(move || {
                    if let Err(e) = me.follow(path, to, cut, cuts) {
                        eprintln!("member: follow failed: {e}");
                        me.emit(crate::backend::Reply::Notice(e));
                    }
                });
            }
            Decision::Removed { by, outvoted, .. } => {
                self.save_member(|mf| {
                    mf.removed = Some(Removed { by, outvoted });
                    mf.not_waiting();
                });
                self.publish_status(true);
            }
            Decision::Waiting { epoch } => self.wait_at(epoch),
            // A restored backup's new identity: waits too, but only a code
            // brings it in (the screen says so).
            Decision::Unknown => {
                self.save_member(|mf| {
                    mf.not_waiting();
                    mf.waiting = true;
                    mf.unknown = true;
                    if !mf.keep_branch {
                        mf.removed = None;
                    }
                });
                self.publish_status(true);
            }
            // Ask the user (the status carries the contest). Until then the
            // device stays in its epoch: the engine syncs no replica there
            // (the room is closed), takes no device and issues nothing. A
            // removal decided before the counter-rekey arrived is not final.
            Decision::Contested(_) => {
                self.save_member(|mf| {
                    mf.not_waiting();
                    if !mf.keep_branch {
                        mf.removed = None;
                    }
                });
                self.publish_status(true);
            }
            Decision::Stay => {
                self.save_member(|mf| {
                    mf.not_waiting();
                    if !mf.keep_branch {
                        mf.removed = None;
                    }
                });
                let me = self.clone();
                std::thread::spawn(move || me.after_settle());
            }
        }
    }

    /// `Decision::Waiting` at `epoch`. Above my own epoch my branch lost and
    /// the winner does not know this device: it also goes into the
    /// room of `epoch`, where members of the winner linger.
    fn wait_at(self: &Arc<Self>, epoch: EpochId) {
        let lost = epoch != self.epoch_id();
        let now = gleanash_store::now_ms();
        let mut join = false;
        self.save_member(|mf| {
            mf.waiting = true;
            mf.waiting_at = lost.then(|| epoch.clone());
            mf.unknown = false;
            // Said before the winner was known: not final.
            if !mf.keep_branch {
                mf.removed = None;
            }
            if lost && !mf.lingers.iter().any(|(e, until)| *e == epoch && *until > now) {
                mf.lingers.retain(|(e, _)| *e != epoch);
                mf.lingers.push((epoch.clone(), now + LINGER_MS));
                join = true;
            }
        });
        self.publish_status(true);
        if join {
            let me = self.clone();
            // Not on the engine's own notes thread, which a restart ends.
            std::thread::spawn(move || {
                let _g = lock(&me.member.busy);
                if let Some(o) = me.sync_opts() {
                    let _ = me.start_sync(o);
                }
            });
        }
    }

    // ------------------------------------------------------------ 다툼 (§13.6)

    /// Work out the contested epochs again (after documents, answers or the
    /// epoch changed).
    pub(crate) fn refresh_contests(&self) {
        let mf = self.member_file();
        // A contest takes two rekeys: no tree (and no signature checks) before.
        let list = if mf.rekeys.len() < 2 { vec![] } else { choose(&mf.tree(), &mf.me(), &mf.chain, &self.epoch_id(), &mf.answers).contested };
        *lock(&self.member.contests) = list;
    }

    /// The contests for the window, with `names` of members (device records).
    pub(crate) fn contest_views(&self, names: &BTreeMap<MemberId, String>) -> Vec<ContestView> {
        let list = lock(&self.member.contests).clone();
        if list.is_empty() {
            return vec![];
        }
        let mf = self.member_file();
        let me = mf.me();
        list.into_iter()
            .map(|c| ContestView {
                answered: c.on.is_some() && mf.answers.get(&c.at.id) == c.on.as_ref(),
                sides: c.sides.into_iter().map(|s| SideView { name: names.get(&s.issuer).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| tr("다른 기기").to_string()), this: s.issuer == me, doc: s.doc, member: s.issuer, open: s.open }).collect(),
                at: c.at,
                on: c.on,
            })
            .collect()
    }

    /// Stopped at a contest until the user answers.
    pub fn stopped_on_contest(&self) -> bool {
        let mf = self.member_file();
        mf.rekeys.len() >= 2 && matches!(decide_here(&mf.tree(), &mf.me(), &mf.chain, &self.epoch_id(), &mf.answers), Decision::Contested(_))
    }

    /// The user's answer at the contested epoch `at` (its id): follow the side
    /// `doc` from now on, also the one it is on already ("이대로"). Stored, then
    /// decided again.
    pub fn answer_contest(self: &Arc<Self>, at: &str, doc: &str) -> Res<()> {
        self.refresh_contests();
        if !lock(&self.member.contests).iter().any(|c| c.at.id == at && c.sides.iter().any(|s| s.doc == doc && s.open)) {
            return Err("no such side to choose".into());
        }
        self.save_member(|f| {
            f.answers.insert(at.into(), doc.into());
            f.keep_branch = false;
            f.removed = None;
        });
        let mf = self.member_file();
        let d = decide_here(&mf.tree(), &mf.me(), &mf.chain, &self.epoch_id(), &mf.answers);
        self.drop_overruled(&d);
        self.with_node(|n| n.set_answers(mf.answers.clone()));
        self.decided(d);
        self.publish_status(true);
        Ok(())
    }

    /// A side of a contest was taken, `d` says what follows (§13.6): removal
    /// intents against devices that side keeps are not issued again there,
    /// and the window is told.
    fn drop_overruled(&self, d: &Decision) {
        let to = match d {
            Decision::Follow { to, .. } => to.clone(),
            _ => self.epoch_id(),
        };
        let mf = self.member_file();
        if mf.intents.is_empty() {
            return;
        }
        let t = mf.tree();
        let against = |i: &Intent| overruled(&t, &to, &i.targets, i.by.as_deref());
        let lost: BTreeSet<MemberId> = mf.intents.iter().flat_map(&against).collect();
        if lost.is_empty() {
            return;
        }
        self.save_member(|f| f.intents.retain(|i| against(i).is_empty()));
        let devices = self.devices();
        let name = |m: &MemberId| devices.iter().find(|d| d.member.as_deref() == Some(m.as_str())).map(|d| d.doc.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| tr("다른 기기").to_string());
        let names = lost.iter().map(name).collect::<Vec<_>>().join(", ");
        self.emit(crate::backend::Reply::Notice(trf!("고른 쪽에는 {0}이(가) 남아 있어 연결 끊기를 다시 하지 않습니다. 필요하면 기기 목록에서 다시 끊으세요", names)));
    }

    /// A device the rekeys did not know is here (`Note::AdmitWanted`).
    pub(crate) fn admit_wanted(&self, chain: Chain) {
        let lib = self.lib_id();
        let ok = gleanash_ident::verify_all(&chain_checks(&lib, &chain));
        if !chain_ok(&lib, &chain, &ok) {
            return;
        }
        if let Err(e) = self.admit(&chain) {
            eprintln!("member: admitting a device: {e}");
        }
    }

    /// Admit `chain`'s device into my epoch (§13.7): my chain as the epoch
    /// records it, a card for the device signed now, the ring of my path.
    pub fn admit(&self, chain: &Chain) -> Res<Admit> {
        let id = self.identity().ok_or("no identity")?;
        let at = self.epoch_id();
        let last = chain.last().ok_or("empty chain")?;
        let mine = self.members().get(&id.member_id()).cloned().unwrap_or_else(|| self.member_file().chain);
        let now = gleanash_store::now_ms();
        let mut c = mine;
        c.push(Card { sign: last.sign.clone(), rk: last.rk.clone(), cert: Cert { by: id.member_id(), epoch: at.clone(), at: now, sig: id.sign(&cert_input(&self.lib_id(), &last.sign, &last.rk, &id.member_id(), &at, now)) } });
        let mut a = Admit { lib: self.lib_id(), epoch: at, member: c.clone(), ..Default::default() };
        let ring = self.data_key();
        id.finish_admit(&mut a, &ring).ok_or("wrap")?;
        self.save_member(|mf| {
            mf.add_docs(vec![], vec![a.clone()]);
            mf.remember_connected(&c, now);
        });
        self.put_member_record(&c);
        self.push_docs();
        Ok(a)
    }

    /// Admit again the devices connected here that the rekeys of my branch do
    /// not know (§13.7): after a move to the winning branch, those
    /// connected on the one left. Under the issue / follow lock.
    fn admit_again(&self) {
        let now = gleanash_store::now_ms();
        if self.member_file().connected.iter().any(|c| now >= c.at + LINGER_MS) {
            self.save_member(|f| f.connected.retain(|c| now < c.at + LINGER_MS));
        }
        let mf = self.member_file();
        let at = self.epoch_id();
        // In epoch 0 no rekey is behind me: nobody is unknown to one.
        if mf.connected.is_empty() || at.n == 0 || mf.removed.is_some() || mf.waiting {
            return;
        }
        let t = mf.tree();
        if decide_here(&t, &mf.me(), &mf.chain, &at, &mf.answers) != Decision::Stay {
            return;
        }
        let members = self.members();
        for c in mf.connected.iter().filter(|c| c.chain.last().is_some_and(|x| !members.contains_key(&x.id()))) {
            if may_readmit(&t, &at, &c.chain) {
                if let Err(e) = self.admit(&c.chain) {
                    eprintln!("member: admitting a device again: {e}");
                }
            }
        }
    }

    /// Once in my epoch with the base here: re-issue intents left (§13.6),
    /// and admit again whom I connected.
    fn after_settle(self: &Arc<Self>) {
        // Under the issue / follow lock: members, path and intents of one epoch.
        let guard = lock(&self.member.busy);
        let mf = self.member_file();
        if mf.follow.is_some() {
            return;
        }
        if mf.intents.is_empty() {
            self.admit_again();
            return;
        }
        let members = self.members();
        let path: BTreeSet<String> = mf.tree().path_to(&self.epoch_id()).into_iter().map(|e| e.id).collect();
        let now = gleanash_store::now_ms();
        let mut left = None;
        let mut keep = vec![];
        for t in &mf.intents {
            let mine_on_path = t.by.as_ref().is_some_and(|r| path.contains(r));
            let l = intent_left(&t.targets, &members);
            if mine_on_path {
                // Applied by me on this branch (a target back later was re-admitted).
                if now < t.at + LINGER_MS {
                    keep.push(t.clone());
                }
            } else if !l.is_empty() {
                left.get_or_insert(l);
                keep.push(t.clone());
            }
            // else: someone else's rekey on my path did it, or it is void.
        }
        self.save_member(|f| f.intents = keep);
        // A removal to issue leaves this epoch: admissions wait for the next.
        if left.is_none() {
            self.admit_again();
        }
        drop(guard);
        if let Some(l) = left {
            if let Err(e) = self.issue_now(&l) {
                eprintln!("member: re-issuing a removal: {e}");
            }
        }
    }

    // ------------------------------------------------------------ 연결 끊기

    /// Who introduced whom (§13.8): every member of my epoch with its chain.
    /// `cascade`: the default targets when removing `target`.
    pub fn removal_targets(&self, target: &str, with_cascade: bool) -> BTreeSet<MemberId> {
        let t: BTreeSet<MemberId> = [target.to_string()].into_iter().collect();
        let mut out = if with_cascade { cascade(&self.members(), &t) } else { t };
        out.remove(&self.member_file().me());
        out
    }

    /// Remove `targets` (the user confirmed): the intent is kept until it is
    /// applied (§13.6), the rekey issued now.
    pub fn disconnect(self: &Arc<Self>, targets: BTreeSet<MemberId>) -> Res<String> {
        if targets.is_empty() {
            return Err(tr("연결을 끊을 기기를 골라 주세요").into());
        }
        if self.stopped_on_contest() {
            return Err(text_contested().into());
        }
        self.save_member(|mf| {
            mf.intents.push(Intent { targets: targets.clone(), by: None, at: gleanash_store::now_ms() });
            mf.connected.retain(|c| c.chain.last().is_some_and(|x| !targets.contains(&x.id())));
        });
        self.issue_now(&targets)
    }

    fn issue_now(self: &Arc<Self>, targets: &BTreeSet<MemberId>) -> Res<String> {
        let _g = lock(&self.member.busy);
        if self.stopped_on_contest() {
            return Err(text_contested().into());
        }
        let id = self.identity().ok_or("no identity")?;
        let me = id.member_id();
        let members = self.members();
        let left = intent_left(targets, &members);
        if left.is_empty() || left.contains(&me) || !members.contains_key(&me) {
            return Err(tr("그 기기는 이미 연결이 끊겼습니다").into());
        }
        let at = self.epoch_id();
        // The cut is what this device has made durable, and my replica moves
        // to the new epoch exactly as the cut describes it: the
        // engine stops first, and no commit or remote write enters until the
        // store is in the new epoch. A write let in between would be a
        // closed-epoch write beyond the cut in the new epoch's base, and
        // every follower's guard would refuse this device whole.
        let o = self.sync_opts();
        self.stop_sync();
        let hold = self.store.hold_writes();
        let drafted = (|| -> Res<(Rekey, Key)> {
            self.store.flush_now().map_err(|e| e.to_string())?;
            let cut = self.store.with(|r| r.vector().clone());
            #[cfg(test)]
            if let Some(f) = lock(&self.member.issue_hook).as_ref() {
                f();
            }
            let mut doc = Rekey::draft(&self.lib_id(), &at, &me, gleanash_store::now_ms(), &cut, &members, &left);
            let dk: Key = crypto::random();
            id.finish_rekey(&mut doc, &dk).ok_or("wrap")?;
            Ok((doc, dk))
        })();
        let (doc, dk) = match drafted {
            Ok(x) => x,
            Err(e) => {
                drop(hold);
                if let Some(o) = o {
                    let _ = self.start_sync(o);
                }
                return Err(e);
            }
        };
        let rid = doc.id();
        // Saved first: everything after can be redone from it.
        self.save_member(|mf| {
            mf.add_docs(vec![doc.clone()], vec![]);
            mf.issuing = Some(rid.clone());
            for i in mf.intents.iter_mut().filter(|i| i.targets.iter().any(|t| left.contains(t))) {
                i.by = Some(rid.clone());
            }
        });
        self.finish_issue(&doc, dk, Some((o, hold)))?;
        Ok(rid)
    }

    /// Move my replica into the new epoch (it is the base): store epoch and
    /// a tagged id, key ring, the forward link as my first commit, my log
    /// replayed, the old room kept for lingering, the engine restarted.
    /// `held`: the engine's options and the hold on the store's writes when
    /// the issue was just drafted ([`Session::issue_now`]); None when resuming
    /// (both are taken here then).
    fn finish_issue(self: &Arc<Self>, doc: &Rekey, dk: Key, held: Option<(Option<crate::sync::SyncOpts>, gleanash_store::WriteHold<'_>)>) -> Res<()> {
        let ne = doc.epoch();
        let at = doc.from.clone();
        let t = self.member_file().tree();
        let cuts = t.cuts_to(&ne);
        // The key of the epoch issued from (also when resuming with the ring
        // of either path: index = epoch number).
        let prev = self.data_key().get(at.n as usize).copied().ok_or("no key of the epoch issued from")?;
        let (o, hold) = match held {
            Some(h) => h,
            None => {
                let o = self.sync_opts();
                self.stop_sync();
                (o, self.store.hold_writes())
            }
        };
        let prev_dev = self.store.device();
        // keyring.json (new path and its link, old path in `prev`), then the
        // store (the commit point), then `prev` goes (KeyRing::settle).
        let mut kr = KeyRing::load(&self.dir());
        kr.moving_to(&t.path_to(&ne));
        let link = gleanash_ident::seal_link(&prev, &self.lib_id(), &ne, &dk);
        kr.links.insert(ne.id.clone(), link.clone());
        kr.save(&self.dir())?;
        if self.store.label() != (ne.n, ne.fp()) {
            self.store.set_epoch(ne.n, t.fps_to(&ne), cuts.clone()).map_err(|e| e.to_string())?;
        }
        // In the new epoch: writes may come again (they are labelled with it).
        drop(hold);
        kr.prev.clear();
        kr.save(&self.dir())?;
        let mut ring = self.data_key();
        ring.truncate(ne.n as usize);
        ring.push(dk);
        self.set_ring(ring);
        // The device id of the new epoch, with the new keys: stamps and the
        // device entry now, not later from the store watcher (it would race).
        lock(&self.clock).set_device(self.store.device());
        self.ensure_device();
        // A new generation has a new backup key: the disconnected
        // device knows the old one. Sealed under the new library key, in the same commit as the link; the
        // password wraps it at the next password change or when the person gives the password to a backup.
        let bk_sealed = crypto::seal_bk(&dk, &crypto::random::<32>());
        let _ = self.edit_meta_pub(LIBRARY, kind::META, &mut |m, c, now| {
            m.set(&keychain::link_field(&ne), link.clone().into(), c, now);
            m.set(&crypto::bk_field(&ne.id), bk_sealed.clone().into(), c, now);
            Ok(())
        });
        let base = self.store.with(|r| r.vector().clone());
        self.save_member(|mf| {
            mf.issuing = None;
            mf.lingers.retain(|(e, _)| *e != at);
            mf.lingers.push((at.clone(), gleanash_store::now_ms() + LINGER_MS));
            // The whole log (held entries are in it too).
            // The issuer's replica is the base, so what it holds now is the
            // cut: a record it erased (before the rekey, or the old device
            // entry the lines above moved) has its tomb under it, and its
            // entries are dropped, not held for a concurrent edit that cannot
            // come. Empty, every tomb was "after the cut".
            let todo = with_waiting(mf, self.store.log());
            mf.follow = Some(Follow { to: ne.clone(), path: kr.path.clone(), cut: base, cuts: cuts.clone(), todo, reset: true, based: true, prev: prev_dev.clone() });
            mf.held = None;
        });
        self.remember_ring();
        self.refresh_full();
        self.refresh_contests();
        self.prune_frozen_locked();
        ensure_member_record(self);
        self.replay_now();
        if let Some(o) = o {
            let _ = self.start_sync(o);
        }
        Ok(())
    }

    /// Follow a rekey (§13.4): keys from my wraps, a fresh replica in the new
    /// epoch (files kept), sync until the base is in, then the replay. The
    /// replica left is kept frozen if it holds its base; one frozen for the
    /// new epoch comes back instead of a fresh one.
    pub(crate) fn follow(self: &Arc<Self>, path: Vec<EpochId>, to: EpochId, cut: VClock, cuts: BTreeMap<u32, VClock>) -> Res<()> {
        let _g = lock(&self.member.busy);
        if self.epoch_id() == to {
            return Ok(());
        }
        let id = self.identity().ok_or("no identity")?;
        let mf = self.member_file();
        let t = mf.tree();
        // Keys of the path: what I hold, my wraps, admissions of me. A device
        // admitted at the end of a path (a restored backup) has no wrap in the
        // intermediate rekeys, but its admission carries the admitter's whole
        // ring, which covers the path up to that admission (G8).
        let mut ring = self.data_key();
        let old = self.epoch_id();
        let freeze = (old.n > 0 && mf.removed.is_none() && self.store.with(|r| r.holds_base()))
            .then(|| FrozenEpoch::new(&self.lib_id(), gleanash_store::now_ms() + LINGER_MS, &KeyRing::load(&self.dir()).path, &ring))
            .flatten()
            .filter(|f| f.epoch == old);
        let thaw = mf.frozen.iter().any(|f| f.epoch == to);
        let dk0 = ring.first().copied().ok_or("no key")?;
        let kept_key = |e: &EpochId| mf.frozen.iter().find_map(|f| f.key_of(&mf.lib, &dk0, e));
        let keep = path.iter().take_while(|e| self.dir_path_contains(e)).count();
        ring.truncate(keep.max(1));
        let admitted_ring = path
            .iter()
            .rev()
            .find_map(|e| t.admits.get(&e.id).and_then(|a| a.get(&id.member_id())))
            .and_then(|a| id.unwrap_admit(a));
        for ep in path.iter().skip(ring.len()) {
            let k = t
                .node(ep)
                .and_then(|n| n.doc.as_ref())
                .and_then(|d| id.unwrap_rekey(d))
                .or_else(|| admitted_ring.as_ref().and_then(|r| r.get(ep.n as usize).copied()))
                .or_else(|| t.admits.get(&ep.id).and_then(|a| a.get(&id.member_id())).and_then(|a| id.unwrap_admit(a)).and_then(|r| r.get(ep.n as usize).copied()))
                // A device paired into an epoch it later left has no wrap there.
                .or_else(|| kept_key(ep))
                .ok_or_else(|| format!("no key for epoch {}", ep.n))?;
            ring.push(k);
        }
        // Admitted on the way: that certificate is mine now; the chain the
        // new epoch lists for me is the one I go by.
        let admitted = path.iter().rev().find_map(|e| t.admits.get(&e.id).and_then(|a| a.get(&id.member_id()))).map(|a| a.member.clone());
        let listed = t.node(&to).and_then(|n| n.members.get(&id.member_id())).cloned();
        // Devices I connected that opened the library (their own member record
        // names me): remembered before the replica goes, to be admitted again
        // where the new branch does not know them.
        let me = id.member_id();
        let introduced: Vec<Chain> = self.chains().into_iter().filter(|c| c.len() > 1 && c[c.len() - 2].id() == me).collect();
        let o = self.sync_opts();
        self.stop_sync();
        // Versions this replica held before the rekeys on the new
        // path (by the checkpoints) that the base lacks: a photo a removed
        // device synced here but not to the issuer. Carried as entries
        // before my own; nothing without a checkpoint old enough.
        let old_path = KeyRing::load(&self.dir()).path;
        // A rekey counts at its issuer's clock or, if earlier, when this
        // device first received it (a fast issuer clock).
        let ats: Vec<u64> = path
            .iter()
            .filter(|e| !old_path.contains(e))
            .filter_map(|e| t.node(e).and_then(|n| n.doc.as_ref()))
            .map(|d| carry::carry_time(d.at, mf.heard.get(&d.id()).copied()))
            .collect();
        // What the checksum repair took back, from the store (this process) and
        // the saved copy (earlier runs): not carried if after the checkpoint.
        let revived = {
            let mut f = lock(&self.member.file);
            let live = self.store.revived();
            f.revived.absorb(live.dots);
            f.revived.floor = f.revived.floor.max(live.floor);
            f.revived.clone()
        };
        let carried = {
            let f = lock(&self.member.file);
            carry::Seen::safe_time(&ats).and_then(|t| Some((f.seen.before(t)?.clone(), revived.after(t)?)))
        };
        let mut todo = match carried {
            Some((safe, skip)) => {
                let keys = self.keys();
                self.store.with(|rep| carry::adopt(rep, &cut, &safe, &skip, |rec: &Record, v: &Version| self.open_ver(&keys, rec, v)))
            }
            None => vec![],
        };
        if !todo.is_empty() {
            eprintln!("member: follow carries {} record(s) the base may lack", todo.len());
        }
        todo.extend(self.store.log());
        self.save_member(|f| {
            for c in &introduced {
                f.remember_connected(c, gleanash_store::now_ms());
            }
            if let Some(c) = admitted {
                f.chain = c;
            }
            if let Some(c) = listed {
                f.chain = c;
            }
            // `to` too: switching sides of a contest can lead back to a room
            // lingered in, and one device is in a room once.
            f.lingers.retain(|(e, _)| *e != old && *e != to);
            if f.removed.is_none() {
                f.lingers.push((old.clone(), gleanash_store::now_ms() + LINGER_MS));
            }
            // The key is saved before the store writes the replica.
            f.frozen.retain(|x| x.epoch != old);
            f.frozen.extend(freeze.clone());
            f.removed = None;
            f.not_waiting();
            let todo = with_waiting(f, todo);
            // The log is of the replica left.
            f.revived = carry::Revived::default();
            f.follow = Some(Follow { to: to.clone(), path: path.clone(), cut: cut.clone(), cuts: cuts.clone(), todo, reset: false, based: false, prev: self.store.device() });
            f.held = None; // in `todo` (the whole log, and what waited)
        });
        self.crash_point(0)?;
        // Links of every epoch of the path after epoch 0 (for opening with
        // the password, also with a bundle whose base is on the branch I
        // leave: `unlock_plan` then starts at epoch 0, K1): from the old key
        // ring file, plus mine for what my wraps gave me.
        let mut kr = KeyRing::load(&self.dir());
        for (i, ep) in path.iter().enumerate().skip(1) {
            kr.links.entry(ep.id.clone()).or_insert_with(|| gleanash_ident::seal_link(&ring[i - 1], &self.lib_id(), ep, &ring[i]));
        }
        // The durable switch: keyring.json (new path, old in `prev`), the
        // store reset (the commit point), `prev` dropped. A crash anywhere
        // leaves a path that ends at the store's epoch (KeyRing::settle), and
        // keys.json opens either.
        kr.moving_to(&path);
        kr.save(&self.dir())?;
        self.crash_point(1)?;
        let start = Start { epoch: to.n, cuts: cuts.clone(), fps: path_fps(&path), log: self.store.log() };
        let switched = self.store.switch_replica(start, freeze.as_ref().map(|f| f.epoch.id.as_str()), thaw.then_some(to.id.as_str())).map_err(|e| e.to_string())?;
        lock(&self.clock).set_device(switched.device.clone());
        self.crash_point(2)?;
        kr.prev.clear();
        kr.save(&self.dir())?;
        self.crash_point(3)?;
        self.set_ring(ring);
        self.remember_ring();
        self.save_member(|f| {
            if let Some(fo) = f.follow.as_mut() {
                fo.reset = true;
                if let Some((was, v)) = &switched.thawed {
                    // What the replica taken back has needs no replay.
                    fo.todo.retain(|e| !v.covers(&e.dot));
                    fo.prev = was.clone();
                }
            }
        });
        if let Some((was, _)) = &switched.thawed {
            // My entry in it is under the id it had: it moves to the new one.
            *lock(&self.device) = was.clone();
        } else {
            *lock(&self.member.progress) = Some((0, cut.iter().map(|(_, n)| *n).sum()));
        }
        self.prune_frozen_locked();
        self.refresh_full();
        self.refresh_contests();
        // My entry under the new id, with the new keys (the old one comes
        // with the base and moves at the end: `move_device_entry`).
        self.ensure_device();
        if switched.thawed.is_some() {
            self.base_ready(); // the base is here already
        }
        let waiting = self.member_file().follow.is_some();
        if let Some(o) = o {
            let _ = self.start_sync(o);
        }
        if waiting {
            self.with_node(|n| n.set_base_cut(Some(cut.clone())));
        }
        self.publish_status(true);
        Ok(())
    }

    /// Tests: a crash after durable step `n` of a follow.
    fn crash_point(&self, n: usize) -> Res<()> {
        #[cfg(test)]
        if *lock(&self.member.crash_at) == Some(n) {
            return Err(format!("crash after step {n}"));
        }
        let _ = n;
        Ok(())
    }

    fn dir_path_contains(&self, e: &EpochId) -> bool {
        KeyRing::load(&self.dir()).path.contains(e)
    }

    /// `Note::BaseReady`, and after later syncs while entries wait.
    pub(crate) fn base_ready(&self) {
        self.save_member(|f| {
            if let Some(fo) = f.follow.as_mut() {
                fo.based = true;
            }
        });
        *lock(&self.member.progress) = None;
        self.replay_now();
        self.publish_status(true);
    }

    /// Replay what is left of the own-edit log onto the base (R1: the whole
    /// compacted log, in log order; pending entries wait for their record).
    ///
    /// The first round after the base is in ends the follow, whatever is left:
    /// entries that wait (their record is not here yet, their locked folder's
    /// key is not open) move to [`Held`] and are retried by [`Session::retry_held`]
    /// (VERIFY_FINDINGS G8: before, they kept the follow open — "키를 바꾸는 중",
    /// no 연결 끊기 — until a locked folder was opened, forever on a device
    /// that never opens it, e.g. a PC restored from a backup whose own-edit
    /// log has edits in a locked folder).
    pub(crate) fn replay_now(&self) {
        let mf = self.member_file();
        // (todo, cut, path, the follow's target: None for held entries)
        let (todo, cut, path, to) = match (&mf.follow, &mf.held) {
            (Some(fo), _) if fo.reset && fo.based => (fo.todo.clone(), fo.cut.clone(), fo.path.clone(), Some((fo.to.clone(), fo.prev.clone()))),
            (None, Some(h)) => (h.todo.clone(), VClock::new(), h.path.clone(), None),
            _ => return,
        };
        let keys = self.keys();
        let open: BTreeSet<String> = keys.vaults.keys().cloned().collect();
        let r = self.store.with(|rep| carry::replay(&todo, &cut, rep, &Ctx { open_keys: &open, path: &path }, |rec: &Record, v: &Version| self.open_ver(&keys, rec, v)));
        let Ok(out) = r else { return };
        let writes = out.writes.clone();
        let mut again: BTreeSet<String> = BTreeSet::new();
        let res = self.commit_with(|rep| -> Res<Vec<Op>> {
            again.clear();
            let mut ops = vec![];
            for w in &writes {
                let (id, base) = match w {
                    Write::Put { id, base, .. } | Write::Delete { id, base } => (id, base),
                };
                let have: Vec<_> = rep.record(id).filter(|r| r.is_live()).map(|r| r.vers.iter().map(|x| x.dot.clone()).collect()).unwrap_or_default();
                if &have != base {
                    again.insert(id.clone()); // changed meanwhile: next round
                    continue;
                }
                match w {
                    Write::Put { id, kind, doc, key, .. } => {
                        let Some(k) = keys.get(key.as_deref()) else {
                            again.insert(id.clone());
                            continue;
                        };
                        ops.push(Op::Put { id: id.clone(), kind: kind.clone(), v: crypto::seal_record(k, kind, id, doc.as_bytes()), k: key.clone() });
                    }
                    Write::Delete { id, .. } => ops.push(Op::Delete { id: id.clone() }),
                }
            }
            Ok(ops)
        });
        if let Err(e) = &res {
            eprintln!("member: replay commit: {e}");
            return;
        }
        // Left: what waits, and the entries of writes skipped above.
        let mut left: Vec<Edit> = out.pending.clone();
        left.extend(todo.iter().filter(|e| again.contains(&e.id) && !out.pending.contains(e)).cloned());
        self.save_member(|f| {
            // Only if no new follow or issue started meanwhile (it takes the whole log).
            let same = match &to {
                Some((t, _)) => f.follow.as_ref().is_some_and(|x| x.to == *t),
                None => f.follow.is_none() && f.held.as_ref().is_some_and(|h| h.path == path),
            };
            if same {
                f.follow = None;
                f.held = (!left.is_empty()).then(|| Held { path: path.clone(), todo: left.clone() });
            }
        });
        let n = self.member_file().held.map_or(0, |h| h.todo.len()) as u64;
        self.with_node(|x| x.set_pending_edits(n)); // G6
        if let Some((_, prev)) = &to {
            // The follow is over: my device entry moves from the id before it
            // (its record came with the base), here and not later.
            self.move_device_entry(prev);
        }
        self.refresh();
        if to.is_some() {
            self.publish_status(true);
            if let Some(me) = self.me.upgrade() {
                std::thread::spawn(move || me.after_settle());
            }
        }
    }

    /// Retry held entries (after a remote change, a folder opened). Not while
    /// an issue or a follow runs (it takes the whole log anyway).
    pub(crate) fn retry_held(&self) {
        if self.member_file().held.is_none() {
            return;
        }
        let Ok(_g) = self.member.busy.try_lock() else { return };
        self.replay_now();
    }

    /// "이 기기의 사본으로 계속 쓰기": keep my branch as my own copy.
    pub fn keep_my_branch(&self) {
        self.save_member(|f| {
            f.keep_branch = true;
            f.removed = None;
        });
        self.publish_status(true);
    }

    // ------------------------------------------------------------ keys

    fn set_ring(&self, ring: Ring) {
        let mut k = self.keys_mut();
        k.dk = *ring.last().unwrap();
        k.ring = ring;
    }

    fn remember_ring(&self) {
        if crate::dpapi::recall(&self.dir(), &self.lib_id()).is_some() {
            let _ = crate::dpapi::remember(&self.dir(), &self.lib_id(), &self.data_key());
        }
    }

    /// The password bundle of a password change: the ring of the current
    /// epoch (epoch 0: today's bundle).
    pub(crate) fn password_bundle_for(&self, password: &str) -> KeyBundle {
        let at = self.epoch_id();
        let ring = self.data_key();
        if at.n == 0 {
            return crypto::new_bundle(password, &ring[0]);
        }
        let b = gleanash_ident::ring_bundle(password, &self.lib_id(), &at, &ring[..=at.n as usize], crypto::ITER);
        KeyBundle { e: b.e, eid: b.eid, salt: b.salt, iter: b.iter, wrapped_dk: b.wrapped_dk, ..Default::default() }
    }

    /// Does the library's password bundle stop short of my epoch? A new
    /// device then needs one made for it (no forward link goes with a code).
    pub fn pair_needs_password(&self) -> bool {
        let at = self.epoch_id();
        let k = self.store.keys().unwrap_or_default();
        (k.e, k.eid.as_str()) != (at.n, at.id.as_str())
    }

    /// The options of a code about to be shown. `password` is checked here
    /// when it is needed ([`Session::pair_needs_password`]).
    pub fn pair_opts(&self, password: Option<&str>, restored: bool) -> Res<PairOpts> {
        if !self.pair_needs_password() {
            return Ok(PairOpts { restored, ring: None });
        }
        let password = password.ok_or_else(|| text_pair_password().to_string())?;
        let cur = self.store.keys().map_err(|e| e.to_string())?;
        let ring = open_with_password(password, &self.lib_id(), &cur, &KeyRing::load(&self.dir()))?;
        if ring.last() != self.data_key().last() {
            return Err(tr("비밀번호가 틀렸습니다").into());
        }
        Ok(PairOpts { restored, ring: Some(self.password_bundle_for(password)) })
    }

    /// The chain of a re-pair hello that may be admitted (PROTOCOL §9.4):
    /// `proof` is the MAC of this pairing session and these keys under the
    /// library's epoch-0 PSK, and the chain's last card binds the keys.
    /// The pairing code alone proves nothing here.
    fn repair_asker(&self, hello: &serde_json::Value, sign: &str, rk: &str, restored: bool) -> Res<Chain> {
        let refused = || text_repair_refused().to_string();
        let lib = self.lib_id();
        let chain: Chain = serde_json::from_value(hello["chain"].clone()).map_err(|_| refused())?;
        let session: PairSession = serde_json::from_value(hello["session"].clone()).map_err(|_| refused())?;
        let proof = hello["proof"].as_str().ok_or_else(refused)?;
        if !chain.last().is_some_and(|c| c.sign == sign && c.rk == rk) {
            return Err(refused());
        }
        let keys = self.keys();
        let dk0 = keys.ring.first().copied().unwrap_or(keys.dk);
        let text = repair_input(&lib, &session.room, &session.offer, &session.join, sign, rk, &chain);
        if !repair_proof_ok(&RoomSecrets::from_dk(&dk0).psk, &text, proof) {
            return Err(refused());
        }
        if !repair_chain_ok(&lib, &chain, &gleanash_ident::verify_all(&chain_checks(&lib, &chain))) {
            return Err(refused());
        }
        // The old key passes the proof for a disconnected device too.
        let members = self.members();
        match chain.last().and_then(|c| members.get(&c.id())).and_then(|m| m.last()) {
            // A member: the ring is wrapped to the recipient key recorded
            // for it, never to another one a card puts under its name.
            Some(m) if m.rk == rk => {}
            Some(_) => return Err(refused()),
            None => {
                // A disconnected device does not come back with its identity.
                let mut chains = vec![chain.clone()];
                chains.extend(self.chains());
                if repair_removed(&self.member_file().tree(), &self.epoch_id(), &chains) {
                    return Err(text_repair_removed().to_string());
                }
                // A new identity cannot be told from a restored backup's:
                // once a device was disconnected, the person has to say so.
                if self.epoch_id().n > 0 && !restored {
                    return Err(text_repair_unknown().to_string());
                }
            }
        }
        Ok(chain)
    }

    /// Pairing (§13.7, PROTOCOL §9.4): given the new device's hello, its
    /// certificate for my epoch with the documents and the path (and the ring
    /// under the password when the library's bundle stops short of it); or,
    /// re-pairing, an admission and the documents.
    #[cfg(test)]
    pub(crate) fn pair_member(&self, hello: &serde_json::Value) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        self.pair_member_with(hello, PairOpts::default())
    }

    /// [`Session::pair_member`] for a code shown with `opts`.
    pub fn pair_member_with(&self, hello: &serde_json::Value, opts: PairOpts) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        use serde_json::json;
        // Which side a new device would join is not settled yet (§13.6).
        if self.stopped_on_contest() {
            return Err(text_contested().into());
        }
        let id = self.identity().ok_or("no identity")?;
        let lib = self.lib_id();
        let at = self.epoch_id();
        let mf = self.member_file();
        let kr = KeyRing::load(&self.dir());
        let mut out = serde_json::Map::new();
        // No forward links: one opens the next epoch to whoever held the key
        // before it, a disconnected device too.
        out.insert("path".into(), json!(kr.path));
        if self.store.keys().map(|k| k.e).unwrap_or(0) > 0 {
            let k = self.store.keys().unwrap_or_default();
            out.insert("e".into(), json!(k.e));
            out.insert("eid".into(), json!(k.eid));
        }
        // Only a device of this format joins (docs/PQC_DESIGN.md §3): an older
        // one would make a chain the tree refuses later, silently.
        let (Some(sign), Some(rk)) = (hello["sign"].as_str(), hello["rk"].as_str()) else {
            return Err(tr("이 기기는 이전 형식이라 연결할 수 없습니다. 두 기기를 모두 최신판으로 업데이트해 주세요").into());
        };
        if hello["v"].as_u64() != Some(FORMAT as u64) || member_id(sign).is_none() || !gleanash_core::member::recipient_key_ok(rk) {
            return Err(tr("이 기기는 이전 형식이라 연결할 수 없습니다. 두 기기를 모두 최신판으로 업데이트해 주세요").into());
        }
        if hello["repair"].as_bool() == Some(true) {
            let a = self.admit(&self.repair_asker(hello, sign, rk, opts.restored)?)?;
            let mf = self.member_file();
            // No `path`: the admission carries the ring.
            let mut out = serde_json::Map::new();
            out.insert("admit".into(), json!(a));
            out.insert("docs".into(), json!(DocSet::pack(&mf.rekeys, &mf.admits, &BTreeSet::new())));
            return Ok(out);
        }
        if self.pair_needs_password() {
            // Also when the epoch moved after the code was shown.
            let ring = opts.ring.filter(|r| (r.e, r.eid.as_str()) == (at.n, at.id.as_str())).ok_or_else(|| text_pair_password().to_string())?;
            out.insert("ring".into(), json!(ring));
        }
        let mine = self.members().get(&id.member_id()).cloned().unwrap_or(mf.chain.clone());
        let now = gleanash_store::now_ms();
        let card = Card { sign: sign.into(), rk: rk.into(), cert: Cert { by: id.member_id(), epoch: at.clone(), at: now, sig: id.sign(&cert_input(&lib, sign, rk, &id.member_id(), &at, now)) } };
        let mut chain = mine;
        chain.push(card);
        // No member record here: the code alone must not make a member (a
        // rekey wraps the next key to every recorded one). The new device
        // writes its own once it has opened the library with the password
        // (`ensure_member_record`, sealed with the library key).
        out.insert("chain".into(), json!(chain));
        out.insert("docs".into(), json!(DocSet::pack(&mf.rekeys, &mf.admits, &BTreeSet::new())));
        Ok(out)
    }

    /// Write a member record (write-once, grow-only) for `chain` if missing.
    pub(crate) fn put_member_record(&self, chain: &Chain) {
        let Some(last) = chain.last() else { return };
        // Named by the card (its hash covers keys, certificate and signature).
        let rid = format!("m{}", &last.hash()[..20]);
        let keys = self.keys();
        let body = serde_json::to_vec(chain).unwrap_or_default();
        let _ = self.commit_with(|rep| -> Res<Vec<Op>> {
            if rep.record(&rid).is_some() {
                return Ok(vec![]);
            }
            Ok(vec![Op::Put { id: rid.clone(), kind: gleanash_core::MEMBER.into(), v: crypto::seal_record(&keys.dk, gleanash_core::MEMBER, &rid, &body), k: None }])
        });
    }

    /// Members a rekey on this device's current epoch path removed (§13.3).
    /// A device that is not a member but was never removed (a restored PC
    /// waiting to be admitted) is not in here.
    pub fn removed_members(&self) -> BTreeSet<MemberId> {
        let mf = self.member_file();
        let tree = mf.tree();
        let epoch = self.epoch_id();
        // Explicitly removed by a rekey on this device's path.
        let mut out: BTreeSet<MemberId> = tree
            .path_to(&epoch)
            .iter()
            .filter_map(|e| tree.node(e))
            .filter_map(|n| n.doc.as_ref())
            .flat_map(|d| d.removed.iter().cloned())
            .collect();
        // Also a member the winning rekey did not list and whose introducer
        // did not stay (a cascade): `choose` calls it removed without naming
        // it in `removed`. Decide for every chain we know.
        let mut chains: BTreeMap<MemberId, Chain> = BTreeMap::new();
        for c in self.chains() {
            if let Some(id) = c.last().map(Card::id) {
                chains.entry(id).or_insert(c);
            }
        }
        for n in tree.nodes.values() {
            for (id, c) in &n.members {
                chains.entry(id.clone()).or_insert_with(|| c.clone());
            }
        }
        for a in tree.admits.values().flat_map(|m| m.values()) {
            if let Some(id) = a.member.last().map(Card::id) {
                chains.entry(id).or_insert_with(|| a.member.clone());
            }
        }
        for (id, chain) in chains {
            if !out.contains(&id) && matches!(gleanash_core::member::decide(&tree, &id, &chain, &epoch, &Answers::new()), gleanash_core::member::Decision::Removed { .. }) {
                out.insert(id);
            }
        }
        out
    }

    /// The device list's membership view: member id → (chain, introducer).
    pub fn member_rows(&self) -> Vec<MemberRow> {
        let members = self.members();
        let me = self.member_file().me();
        let names = self.device_names_by_member();
        members
            .iter()
            .map(|(id, c)| {
                let by = c.len().checked_sub(2).map(|i| c[i].id());
                MemberRow { id: id.clone(), name: names.get(id).cloned().filter(|n| !n.is_empty()).unwrap_or_else(|| tr("다른 기기").to_string()), introduced_by: by.as_ref().map(|b| names.get(b).cloned().filter(|n| !n.is_empty()).unwrap_or_else(|| tr("다른 기기").to_string())), this: *id == me, depth: c.len() }
            })
            .collect()
    }

    fn device_names_by_member(&self) -> BTreeMap<MemberId, String> {
        self.info_devices().into_iter().filter_map(|d| d.member.clone().map(|m| (m, d.doc.name.clone()))).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MemberRow {
    pub id: MemberId,
    pub name: String,
    pub introduced_by: Option<String>,
    pub this: bool,
    pub depth: usize,
}

/// My member record, and the device record's `member` / `msig` fields.
pub fn ensure_member_record(s: &Session) {
    let mf = s.member_file();
    s.put_member_record(&mf.chain);
    let Some(id) = s.identity() else { return };
    let dev = s.store.device();
    let me = id.member_id();
    let msig = id.sign(&device_input(&s.lib_id(), &dev, &me));
    let _ = s.edit_meta_pub(&dev, kind::DEVICE, &mut |m, c, now| {
        if m.get("member").and_then(|v| v.as_str()) != Some(me.as_str()) {
            m.set("member", me.clone().into(), c, now);
            m.set("msig", msig.clone().into(), c, now);
        }
        Ok(())
    });
}

impl Keys {
    #[allow(dead_code)]
    pub fn epoch(&self) -> u32 {
        self.ring.len().saturating_sub(1) as u32
    }
}

/// The pairing offer's membership step for this library (§13.7).
pub fn member_fn(s: &Arc<Session>, opts: PairOpts) -> gleanash_net::pairing::MemberFn {
    let w = Arc::downgrade(s);
    Arc::new(move |hello: &serde_json::Value| w.upgrade().ok_or_else(|| "the library was closed".to_string())?.pair_member_with(hello, opts.clone()))
}

impl Session {
    /// 다시 연결 (§13.5): pair again through a member's code, keeping this
    /// store: my keys, chain and key proof go with the hello, an admission
    /// comes back, then the usual follow.
    pub fn repair_with_code(self: &Arc<Self>, relay: &str, code: &str) -> Res<()> {
        let (fields, prove) = self.repair_parts()?;
        let cfg = gleanash_net::pairing::PairConfig::new(relay.trim(), crate::session::DEVICE_KIND, &crate::session::computer_name());
        let b = gleanash_net::pairing::join_bound(cfg, code, fields, prove).map_err(|e| match e {
            PairError::Protocol(_) => self.repair_refusal().to_string(),
            e => format!("{e:?}"),
        })?;
        self.apply_repair(&b.lib, &b.extra)
    }

    /// What to say when a re-pair was refused: the other side does not say
    /// why, but a device that knows it was disconnected can. (A restored
    /// backup's new identity is `Decision::Unknown`, never removed.)
    pub(crate) fn repair_refusal(&self) -> &'static str {
        if self.member_file().removed.is_some() { text_repair_removed() } else { text_repair_refused() }
    }

    /// A re-pair hello: my keys and chain (a restored backup's new identity
    /// too), and what makes the `proof` for a
    /// pairing session.
    #[allow(clippy::type_complexity)]
    fn repair_parts(&self) -> Res<(serde_json::Map<String, serde_json::Value>, impl Fn(&PairSession) -> serde_json::Map<String, serde_json::Value>)> {
        let id = self.identity().ok_or("no identity")?;
        let chain = self.member_file().chain;
        let mut h = hello_keys(&id);
        h.insert("repair".into(), true.into());
        h.insert("chain".into(), serde_json::to_value(&chain).unwrap_or_default());
        let keys = self.keys();
        let psk = RoomSecrets::from_dk(&keys.ring.first().copied().unwrap_or(keys.dk)).psk;
        let (lib, sign, rk) = (self.lib_id(), id.sign_public(), id.rk_public());
        let prove = move |s: &PairSession| {
            let text = repair_input(&lib, &s.room, &s.offer, &s.join, &sign, &rk, &chain);
            [("proof".to_string(), repair_proof(&psk, &text).into())].into_iter().collect()
        };
        Ok((h, prove))
    }

    /// The hello `repair_with_code` sends in session `s`, as the offering
    /// device gets it (tests, without a relay).
    #[cfg(test)]
    pub(crate) fn repair_hello(&self, s: &PairSession) -> Res<serde_json::Value> {
        let (mut h, prove) = self.repair_parts()?;
        h.extend(prove(s));
        h.insert("session".into(), serde_json::to_value(s).unwrap_or_default());
        Ok(serde_json::Value::Object(h))
    }

    /// What a member's answer to a repair hello brought (its admission of
    /// me and the documents): take it and decide again.
    pub fn apply_repair(self: &Arc<Self>, lib: &str, extra: &serde_json::Map<String, serde_json::Value>) -> Res<()> {
        if lib != self.lib_id() {
            return Err(tr("다른 스크랩북의 코드입니다").into());
        }
        let (rekeys, mut admits) = bundle_docs(extra);
        let admit = extra.get("admit").and_then(|v| serde_json::from_value::<Admit>(v.clone()).ok());
        admits.extend(admit.clone());
        self.save_member(|f| {
            f.removed = None;
            f.keep_branch = false;
            f.not_waiting();
            f.add_docs(rekeys, admits);
        });
        // The stored answers go: one left over would lead back to the side
        // answered before. Where the way to the admitting member passes a
        // contest, its side is the answer now.
        let mf = self.member_file();
        let t = mf.tree();
        let at = self.epoch_id();
        let plan = admit.and_then(|a| repaired(&t, &mf.me(), &at, &a.epoch));
        self.save_member(|f| {
            f.answers = plan.as_ref().map(|p| p.answers.clone()).unwrap_or_default();
            if let Some(c) = plan.as_ref().and_then(|p| p.chain.clone()) {
                f.chain = c;
            }
        });
        let mf = self.member_file();
        let from = plan.map_or_else(|| at.clone(), |p| p.from);
        let d = decide_here(&t, &mf.me(), &mf.chain, &from, &mf.answers);
        if !mf.answers.is_empty() {
            self.drop_overruled(&d); // re-paired through a side of a contest
        }
        self.with_node(|n| {
            n.set_answers(mf.answers.clone());
            n.set_identity(mf.me(), mf.chain.clone(), at.clone());
        });
        self.push_docs();
        self.refresh_contests();
        self.decided(d);
        Ok(())
    }
}

/// After a crash: finish an issue whose store move did not happen, redo a
/// follow's reset that did not happen (the store's own reset is atomic).
fn resume(s: &Arc<Session>) {
    let mf = s.member_file();
    if let Some(rid) = mf.issuing.clone() {
        let doc = mf.rekeys.iter().find(|d| d.id() == rid).cloned();
        let dk = doc.as_ref().and_then(|d| s.identity()?.unwrap_rekey(d));
        match (doc, dk) {
            (Some(doc), Some(dk)) => {
                if let Err(e) = s.finish_issue(&doc, dk, None) {
                    eprintln!("member: resuming an issue: {e}");
                }
            }
            _ => s.save_member(|f| f.issuing = None),
        }
        return;
    }
    if let Some(fo) = mf.follow {
        // The label, not the number: a move to a sibling branch keeps it (§13.6).
        if s.store.label() != (fo.to.n, fo.to.fp()) && s.epoch_id() != fo.to {
            // keyring.json was settled back to the old path (the store did
            // not move): the follow again, from its saved plan.
            if let Err(e) = s.follow(fo.path, fo.to, fo.cut, fo.cuts) {
                eprintln!("member: resuming a follow: {e}");
            }
            return;
        }
        if s.store.label() != (fo.to.n, fo.to.fp()) {
            let thaw = s.member_file().frozen.iter().any(|f| f.epoch == fo.to);
            match s.store.switch_replica(Start { epoch: fo.to.n, cuts: fo.cuts.clone(), fps: path_fps(&fo.path), log: s.store.log() }, None, thaw.then_some(fo.to.id.as_str())) {
                Ok(x) => lock(&s.clock).set_device(x.device),
                Err(e) => {
                    eprintln!("member: resuming a follow: {e}");
                    return;
                }
            }
            s.refresh_full();
            s.ensure_device();
        }
        if !fo.reset {
            s.save_member(|f| {
                if let Some(x) = f.follow.as_mut() {
                    x.reset = true;
                }
            });
        }
    }
    // The base was in: the replay round (a follow left open by entries that
    // waited, from before G8 was fixed, ends here), or held entries again.
    let mf = s.member_file();
    if mf.follow.as_ref().is_some_and(|f| f.reset && f.based) || (mf.follow.is_none() && mf.held.is_some()) {
        s.replay_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ring bundle's iteration count has the same range as the others.
    #[test]
    fn ring_bundles_with_a_count_out_of_range_are_refused() {
        let at = EpochId { n: 1, id: "b1".into() };
        let open = |iter, claimed| {
            let b = gleanash_ident::ring_bundle("pw", "lib1", &at, &[[1; 32], [2; 32]], iter);
            let b = KeyBundle { e: b.e, eid: b.eid, salt: b.salt, iter: claimed, wrapped_dk: b.wrapped_dk, ..Default::default() };
            open_with_password("pw", "lib1", &b, &Default::default())
        };
        // Bundles that would open, but for their count.
        assert!(open(1, 1).is_err());
        assert!(open(crypto::MIN_ITER - 1, crypto::MIN_ITER - 1).is_err());
        assert_eq!(open(crypto::MIN_ITER, crypto::MIN_ITER).unwrap(), [[1; 32], [2; 32]]);
        // Above the range: refused before deriving (this would run for minutes).
        assert!(open(1, u32::MAX).is_err());
    }
}
