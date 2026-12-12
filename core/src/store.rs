//! The causal store: a library is "record id → the
//! set of live sealed versions", every version named by a [`Dot`]. Replicas
//! exchange deltas against version vectors and join them record by record.
//! This is an ORMap of multi-value registers (delta-state CRDT).
//!
//! Invariants the code keeps (and the simulation test checks):
//! - Every dot a replica holds (as version or tomb) is covered by its `V`.
//! - `V` is causally closed: a replica that covers a dot covers everything
//!   the writer of that dot had seen, because vectors only grow by joining
//!   whole vectors after a complete delta.
//! - For every covered dot that wrote record `r`, the replica holds that dot
//!   or a later dot of `r` (version or tomb), or the dot is under `H`. This
//!   is what makes "send every record with a dot the peer lacks" complete,
//!   and why a peer whose vector does not cover `H` needs a full reconcile.
//!
//! Vault records (kind [`VAULT`]) hold folder-password parameters. They are
//! written once and never replaced or deleted, so a version sealed under any
//! folder password ever set can always find what is needed to open it
//! A version's `k` names such a record.
//!
//! Durability gate (§2.5): a store that persists asynchronously turns on
//! [`Replica::set_gated`] and reports what reached the disk with
//! [`Replica::mark_durable`]. While own dots exist beyond that mark, nothing
//! that could reveal them leaves the replica (deltas, listings, fetches,
//! checksums), and the hello vector only advertises the durable prefix. A
//! power cut then loses only dots no one has seen, and the device keeps its id.

use crate::vclock::{Dot, VClock};
use crate::Digest;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

/// Tombs kept before the oldest are dropped and the horizon moves.
pub const DEFAULT_TOMB_CAP: usize = 100_000;

/// Kind of the write-once records holding folder-password parameters.
pub const VAULT: &str = "v";

/// Kind of member records (`member` module): one
/// device identity with the certificate that admitted it, id derived from
/// the certificate. Write-once like vault records, and grow-only: the join
/// never drops a version of one, so a member that turns hostile before it is
/// removed cannot erase another member's record by claiming to have seen
/// and replaced it.
pub const MEMBER: &str = "m";

/// Kinds a local commit can only create, never replace or delete.
pub fn write_once(kind: &str) -> bool {
    kind == VAULT || kind == MEMBER
}

/// Characters of an epoch fingerprint ([`epoch_fp`]).
pub const FP_LEN: usize = 16;

/// The fingerprint of an epoch (VERIFY_FINDINGS G4): 16 characters of the
/// apps' id alphabet (no `0`, no `_`), one per byte of SHA-256 of the epoch
/// id (the rekey document id, [`crate::member::Rekey::id`]), 5 bits each:
/// 80 bits. "" for epoch 0 (whose id is ""). Two epochs with the same number
/// (sibling branches, §13.6) get different fingerprints; a member choosing
/// its rekey's contents to hit another epoch's fingerprint needs about 2^80
/// tries (a second preimage, not a birthday collision: the target is an
/// honest rekey it did not make).
pub fn epoch_fp(id: &str) -> String {
    const A: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    if id.is_empty() {
        return String::new();
    }
    crate::sha256::sha256(id.as_bytes()).iter().take(FP_LEN).map(|b| A[(*b % 32) as usize] as char).collect()
}

/// The epoch label a replica id carries (§13, the tomb guard): ids made for
/// epoch n > 0 are `<base>0<n>_<fp>` with the epoch's fingerprint
/// ([`epoch_fp`], VERIFY_FINDINGS G4); ids made before fingerprints are
/// `<base>0<n>` (label `(n, "")`, a legacy library, see
/// [`Replica::set_epoch`]). The apps' random ids never contain `0` (their
/// alphabet has none), so an id without one, or whose part after the first
/// `0` is not a decimal number without leading zeros (optionally followed by
/// `_` and a non-empty fingerprint), is of epoch 0.
pub fn id_label(dev: &str) -> (u32, &str) {
    let Some((base, tag)) = dev.split_once('0') else { return (0, "") };
    let (num, fp) = match tag.split_once('_') {
        Some((n, f)) if !f.is_empty() => (n, f),
        Some(_) => return (0, ""),
        None => (tag, ""),
    };
    if base.is_empty() || num.is_empty() || num.starts_with('0') || !num.bytes().all(|b| b.is_ascii_digit()) {
        return (0, "");
    }
    match num.parse() {
        Ok(n) => (n, fp),
        Err(_) => (0, ""),
    }
}

/// The key epoch number of a replica id ([`id_label`]).
pub fn id_epoch(dev: &str) -> u32 {
    id_label(dev).0
}

/// A replica id for epoch `n` with fingerprint `fp` from a fresh random
/// `base` (which must not contain `0` or `_`).
pub fn epoch_device_id(base: &str, n: u32, fp: &str) -> String {
    match (n, fp) {
        (0, _) => base.to_string(),
        (_, "") => format!("{base}0{n}"),
        _ => format!("{base}0{n}_{fp}"),
    }
}

/// One immutable sealed version of a record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub dot: Dot,
    /// Sealed payload, opaque to the core.
    pub v: String,
    /// The locked folder whose key sealed `v` (None = library key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k: Option<String>,
    /// Key epoch of the replica that wrote it: the
    /// library key generation that sealed `v` (for a `k` version, the epoch it
    /// was written in). 0 is omitted, so epoch-0 data and digests are as before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub e: u32,
    /// The fingerprint of that epoch ([`epoch_fp`], VERIFY_FINDINGS G4): with
    /// `e` the label names one epoch, not only a number shared by sibling
    /// branches. Empty (omitted) in epoch 0.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ef: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn no_fp(s: &&str) -> bool {
    s.is_empty()
}

/// A record with its complete set of live versions (usually one; more after
/// concurrent edits) and the dots of deletions still remembered.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    /// `i` item, `f` folder, `n` library name, … (opaque to the store).
    pub kind: String,
    #[serde(default)]
    pub vers: Vec<Version>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tombs: Vec<Dot>,
}

impl Record {
    pub fn is_live(&self) -> bool {
        !self.vers.is_empty()
    }
    fn has_ver(&self, d: &Dot) -> Option<&Version> {
        self.vers.iter().find(|x| &x.dot == d)
    }
}

/// One record change of a local commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Op {
    /// Write a new version that replaces every current version.
    Put {
        id: String,
        kind: String,
        v: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        k: Option<String>,
    },
    /// Remove every current version, leaving a tomb.
    Delete { id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The peer's vector does not cover my tomb horizon: deltas could miss
    /// deletions, do a full reconcile instead.
    NeedFull,
    /// A delta was made for a vector mine does not cover (a previous delta
    /// was lost or this replica was rolled back): say hello again.
    Gap,
    /// A peer has seen more of my device id than I wrote: this store was
    /// rolled back or copied. Rotate the device id before writing.
    NeedRotation,
    /// The same dot with different content: two writers used one device id.
    Collision(Dot),
    /// A record arrived with a different kind than the one held.
    Kind(String),
    Malformed(String),
    /// Versions needed by a full reconcile were not supplied.
    Missing(Vec<Dot>),
    /// A snapshot's checksum does not match its content.
    Digest { have: String, want: String },
    /// Vault records are written once and never replaced or deleted.
    Immutable(String),
    /// A version names a vault record (`k`) that does not exist.
    UnknownKey(String),
    /// Own dots beyond the durable mark exist: flush the store first.
    NotDurable,
    /// The epoch guard refused these incoming versions or tombs (written in
    /// a closed epoch after its cut, or in a later epoch): nothing was
    /// applied. Honest members of an epoch never send any (they all screen
    /// alike), so the sender forwards closed-epoch data: stop syncing with it.
    Screened(Vec<Dot>),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

/// What an applied delta or full reconcile changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Records whose set of live versions changed (re-decrypt only these).
    pub changed: Vec<String>,
    /// Incoming versions the epoch guard refused ([`Replica::set_epoch`]):
    /// sealed in an earlier epoch after it was closed, or in a later one.
    pub dropped: Vec<Dot>,
    /// The peer has seen dots of my device id that I did not write: call
    /// [`Replica::rotate`] before the next local write.
    pub rotate: bool,
    /// Versions [`Replica::restore_lost`] took back: dots my vector covered
    /// that were not held (lost, or replaced by a later state and so dead).
    /// A host keeps them with the local time (the follow's carry
    /// does not take what was revived after its checkpoint).
    pub revived: Vec<Dot>,
}

/// Every record with a dot the receiver lacks, each with its complete
/// version set, plus the vector it was made for and the sender's vector.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    #[serde(rename = "for")]
    pub for_v: VClock,
    pub vs: VClock,
    pub records: Vec<Record>,
}

/// Full-reconcile listing: every record with the dots of its versions and
/// tombs, but no payloads (§2.3-3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Listing {
    pub vs: VClock,
    pub hs: VClock,
    pub entries: Vec<ListEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListEntry {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub vers: Vec<Dot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tombs: Vec<Dot>,
}

/// A replica written out for a local store (journal snapshot, IndexedDB).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub lib: String,
    pub device: String,
    pub counter: u64,
    pub v: VClock,
    pub h: VClock,
    pub digest: String,
    /// Every record, with its versions; tombs are listed in `tombs`.
    pub records: Vec<Record>,
    /// `(record id, tomb dot)` oldest first (the pruning order).
    pub tombs: Vec<(String, Dot)>,
}

/// A [`Snapshot`] whose records are shared with the replica it was taken
/// from ([`Replica::snapshot_shared`]); serializes to the same JSON.
#[derive(Clone, Debug)]
pub struct SharedSnapshot {
    pub lib: String,
    pub device: String,
    pub counter: u64,
    pub v: VClock,
    pub h: VClock,
    pub digest: String,
    pub records: Vec<Arc<Record>>,
    pub tombs: Vec<(String, Dot)>,
}

impl Serialize for SharedSnapshot {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        // As `Snapshot`: the records without their tombs (listed in `tombs`).
        #[derive(Serialize)]
        struct Rec<'a> {
            id: &'a str,
            kind: &'a str,
            vers: &'a [Version],
        }
        #[derive(Serialize)]
        struct Out<'a> {
            lib: &'a str,
            device: &'a str,
            counter: u64,
            v: &'a VClock,
            h: &'a VClock,
            digest: &'a str,
            records: Vec<Rec<'a>>,
            tombs: &'a [(String, Dot)],
        }
        let records = self.records.iter().map(|r| Rec { id: &r.id, kind: &r.kind, vers: &r.vers }).collect();
        Out { lib: &self.lib, device: &self.device, counter: self.counter, v: &self.v, h: &self.h, digest: &self.digest, records, tombs: &self.tombs }.serialize(s)
    }
}

/// The checksum of one live version: `kind + {"id","dot","v","k"?,"e"?,"ef"?}`
/// as compact JSON (§2.4; `e` and `ef` are omitted in epoch 0, so epoch-0
/// checksums are as before). Tombs are not part of it.
pub fn version_hash(kind: &str, id: &str, ver: &Version) -> Digest {
    #[derive(Serialize)]
    struct H<'a> {
        id: &'a str,
        dot: &'a Dot,
        v: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        k: &'a Option<String>,
        #[serde(skip_serializing_if = "is_zero")]
        e: &'a u32,
        #[serde(skip_serializing_if = "no_fp")]
        ef: &'a str,
    }
    let json = serde_json::to_string(&H { id, dot: &ver.dot, v: &ver.v, k: &ver.k, e: &ver.e, ef: &ver.ef }).unwrap_or_default();
    Digest::of(&format!("{kind}{json}"))
}

/// The per-record join of §2.2. `r` is my record under my vector `vr`, `s`
/// the peer's complete record under its vector `vs`:
///
/// versions = (R ∩ S) ∪ (R not seen by Vs) ∪ (S not seen by Vr)
///
/// Tombs only help find records for deltas; they are joined as
/// R ∪ (S not seen by Vr) so a deletion keeps travelling, and a tomb I
/// already cover (held, pruned, or overwritten by my own later write) is
/// not brought back.
pub fn join(r: &Record, vr: &VClock, s: &Record, vs: &VClock) -> (Vec<Version>, Vec<Dot>) {
    // Member records are grow-only: nothing held is ever dropped.
    let grow = r.kind == MEMBER;
    let mut vers: Vec<Version> = r.vers.iter().filter(|x| grow || s.has_ver(&x.dot).is_some() || !vs.covers(&x.dot)).cloned().collect();
    for y in &s.vers {
        if r.has_ver(&y.dot).is_none() && !vr.covers(&y.dot) {
            vers.push(y.clone());
        }
    }
    vers.sort_by(|a, b| a.dot.cmp(&b.dot));
    let mut tombs: BTreeSet<Dot> = r.tombs.iter().cloned().collect();
    tombs.extend(s.tombs.iter().filter(|t| !vr.covers(t)).cloned());
    (vers, tombs.into_iter().collect())
}

/// Where a dot lives: record id, and whether it is a tomb.
type Slot = (String, bool);

/// One library copy with its vector, horizon and checksum.
#[derive(Clone, Debug)]
pub struct Replica {
    lib: String,
    device: String,
    counter: u64,
    v: VClock,
    h: VClock,
    /// Shared so a snapshot can be taken without copying them (P5): a record
    /// is replaced, never changed in place while a snapshot holds it.
    records: BTreeMap<String, Arc<Record>>,
    /// Every held dot (versions and tombs) → its record; deltas range-scan it.
    by_dot: BTreeMap<Dot, Slot>,
    /// Tombs in arrival order; may hold stale entries (lazily skipped).
    fifo: VecDeque<(String, Dot)>,
    tombs: usize,
    cap: usize,
    sum: Digest,
    /// Durability gate: when on, own dots above `durable` are not exposed.
    gated: bool,
    durable: u64,
    /// The whole vector known durable, for a host that journals remote
    /// changes before it fsyncs them (`track_durable_vector`): hello and ack
    /// advertise only this (VERIFY_FINDINGS A1). None: what is applied counts
    /// as durable (a host that sends nothing before it is journaled).
    durable_v: Option<VClock>,
    /// Epoch guard (§13.4): the key epoch local writes are sealed in, and for
    /// each earlier epoch of this replica's chain the cut of the rekey that
    /// closed it; `fps[n]` the fingerprint of the epoch numbered n on that
    /// chain, 1 ≤ n ≤ `epoch` (G4: labels name epochs, not numbers).
    epoch: u32,
    cuts: BTreeMap<u32, VClock>,
    fps: BTreeMap<u32, String>,
    /// Replaying this store's own journal ([`Replica::replaying`]): the
    /// units passed the guard of their time, so they are not screened again.
    replay: bool,
    /// Records that went from live to dead since the last
    /// [`Replica::take_deaths`], as they were just before (None: not
    /// tracked). For the hosts' "recently deleted" list;
    /// not part of any snapshot, digest or exchange.
    deaths: Option<Vec<Arc<Record>>>,
}

impl Replica {
    pub fn new(lib: impl Into<String>, device: impl Into<String>) -> Replica {
        Replica {
            lib: lib.into(),
            device: device.into(),
            counter: 0,
            v: VClock::new(),
            h: VClock::new(),
            records: BTreeMap::new(),
            by_dot: BTreeMap::new(),
            fifo: VecDeque::new(),
            tombs: 0,
            cap: DEFAULT_TOMB_CAP,
            sum: Digest::default(),
            gated: false,
            durable: 0,
            durable_v: None,
            epoch: 0,
            cuts: BTreeMap::new(),
            fps: BTreeMap::new(),
            replay: false,
            deaths: None,
        }
    }

    /// Remember records that die (all their live versions replaced by
    /// nothing: a delete, local or received) until [`Replica::take_deaths`].
    pub fn track_deaths(&mut self, on: bool) {
        self.deaths = on.then(Vec::new);
    }

    /// The records that died since the last call, each as it was just
    /// before it died (its last live versions), oldest first.
    pub fn take_deaths(&mut self) -> Vec<Arc<Record>> {
        self.deaths.as_mut().map(std::mem::take).unwrap_or_default()
    }

    // ---- reading ----

    pub fn lib_id(&self) -> &str {
        &self.lib
    }
    pub fn device(&self) -> &str {
        &self.device
    }
    /// Number of the last dot this device id issued.
    pub fn counter(&self) -> u64 {
        self.counter
    }
    pub fn vector(&self) -> &VClock {
        &self.v
    }
    /// Tomb horizon: tombs at or below it may have been dropped.
    pub fn horizon(&self) -> &VClock {
        &self.h
    }
    pub fn digest(&self) -> String {
        self.sum.hex()
    }
    pub fn digest_raw(&self) -> Digest {
        self.sum
    }
    pub fn record(&self, id: &str) -> Option<&Record> {
        self.records.get(id).map(|r| &**r)
    }
    /// The live version named by `dot`, with its record (an index lookup).
    pub fn version(&self, dot: &Dot) -> Option<(&Record, &Version)> {
        match self.by_dot.get(dot) {
            Some((id, false)) => self.records.get(id).and_then(|r| r.has_ver(dot).map(|x| (&**r, x))),
            _ => None,
        }
    }
    /// All records, including ones that only hold tombs.
    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.records.values().map(|r| &**r)
    }
    pub fn tomb_count(&self) -> usize {
        self.tombs
    }
    pub fn tomb_cap(&self) -> usize {
        self.cap
    }
    pub fn set_tomb_cap(&mut self, cap: usize) {
        self.cap = cap;
        self.prune();
    }
    /// The checksum recomputed from scratch (tests, and `restore`).
    pub fn recompute_digest(&self) -> Digest {
        let mut d = Digest::default();
        for r in self.records.values() {
            for x in &r.vers {
                d.add(version_hash(&r.kind, &r.id, x));
            }
        }
        d
    }

    // ---- key epoch (§13) ----

    /// Set the key epoch this replica lives in: its number, the fingerprints
    /// of the epochs of its chain (`fps[n]` = [`epoch_fp`] of the epoch
    /// numbered n on the path from epoch 0, 1 ≤ n ≤ `epoch`), and the cuts of
    /// the rekeys that closed the earlier ones (`cuts[e]` = the cut of the
    /// rekey from epoch `e` on that path). Local puts are labelled
    /// `(e, ef) = (epoch, fps[epoch])`. Incoming versions are screened by
    /// their label: the current epoch, or an epoch of *my own path* (number
    /// and fingerprint) whose closing cut covers the dot. One of an earlier
    /// epoch whose dot is beyond the cut was written in a closed epoch after
    /// it closed (by a removed device, or by a device that had not followed
    /// yet, possibly under a forged dot); one of a later epoch, or of an
    /// epoch off my path (a sibling branch with the same number, G4), cannot
    /// be legitimate here. Tombs are screened by the label of their replica
    /// id ([`Replica::admissible_tomb`]). A delta or listing holding any such
    /// write is refused whole ([`Error::Screened`]); honest members of an
    /// epoch hold none, so only a peer forwarding closed-epoch or other-branch
    /// data (a bug, an old backup) is refused. Not part of a snapshot: the
    /// caller sets it after `restore`.
    ///
    /// Held versions labelled with a number only (`e` > 0, no `ef`: a
    /// library from before fingerprints) of an epoch on the path get that
    /// epoch's fingerprint: the guard of their time took them as that epoch
    /// of this path, by number (the one-time upgrade, run when the app first
    /// sets fingerprints; the result only depends on the path, so devices on
    /// one path compute the same versions and checksums). Held tombs the new
    /// guard refuses are dropped ([`Replica::drop_inadmissible_tombs`]: none,
    /// unless the library predates G1, or the upgrade: tombs under ids
    /// without a fingerprint). Without `fps` (an old store before its
    /// upgrade) labels are numbers only, as before G4.
    pub fn set_epoch(&mut self, epoch: u32, fps: BTreeMap<u32, String>, cuts: BTreeMap<u32, VClock>) {
        self.epoch = epoch;
        self.cuts = cuts;
        self.fps = fps;
        self.fps.retain(|n, f| *n >= 1 && *n <= epoch && !f.is_empty());
        self.relabel_legacy();
        self.drop_inadmissible_tombs();
    }
    /// The upgrade of [`Replica::set_epoch`]: number-only labels of epochs on
    /// the path get the path's fingerprint. Returns how many versions.
    fn relabel_legacy(&mut self) -> usize {
        if self.fps.is_empty() {
            return 0;
        }
        let ids: Vec<String> = self.records.values().filter(|r| r.vers.iter().any(|x| x.e > 0 && x.ef.is_empty() && self.fps.contains_key(&x.e))).map(|r| r.id.clone()).collect();
        let mut n = 0;
        for id in ids {
            let r = Arc::make_mut(self.records.get_mut(&id).expect("held record"));
            for x in r.vers.iter_mut() {
                if let (true, Some(f)) = (x.e > 0 && x.ef.is_empty(), self.fps.get(&x.e)) {
                    self.sum.sub(version_hash(&r.kind, &r.id, x));
                    x.ef = f.clone();
                    self.sum.add(version_hash(&r.kind, &r.id, x));
                    n += 1;
                }
            }
        }
        n
    }
    pub fn epoch(&self) -> u32 {
        self.epoch
    }
    pub fn cuts(&self) -> &BTreeMap<u32, VClock> {
        &self.cuts
    }
    /// Fingerprints of the epochs of this replica's path (`fps[n]`, n ≥ 1).
    pub fn fps(&self) -> &BTreeMap<u32, String> {
        &self.fps
    }
    /// The fingerprint of the epoch numbered `e` on my path ("" for epoch 0,
    /// and in an old store without fingerprints).
    pub fn fp_of(&self, e: u32) -> &str {
        self.fps.get(&e).map_or("", String::as_str)
    }
    /// My epoch's label: number and fingerprint.
    pub fn label(&self) -> (u32, &str) {
        (self.epoch, self.fp_of(self.epoch))
    }
    /// A replica id of my epoch from a fresh random `base` ([`epoch_device_id`]).
    pub fn epoch_id_for(&self, base: &str) -> String {
        epoch_device_id(base, self.epoch, self.fp_of(self.epoch))
    }
    /// The epoch guard for one label `(e, ef)` and dot: my current epoch, or
    /// an earlier epoch of my path (same number and fingerprint) whose
    /// closing cut covers the dot (Lean `EpochIds.Adm`).
    pub fn label_admissible(&self, e: u32, ef: &str, dot: &Dot) -> bool {
        ef == self.fp_of(e) && (e == self.epoch || (e < self.epoch && self.cuts.get(&e).is_some_and(|c| c.covers(dot))))
    }
    /// Whether the epoch guard lets this version in.
    pub fn admissible(&self, x: &Version) -> bool {
        self.label_admissible(x.e, &x.ef, &x.dot)
    }
    /// Whether a label is my current epoch's.
    fn is_current(&self, e: u32, ef: &str) -> bool {
        (e, ef) == self.label()
    }
    /// Whether the epoch guard lets this tomb in. Tombs carry no epoch; the
    /// replica id that wrote them does ([`id_epoch`]): every replica id used
    /// in epoch n > 0 is tagged with n (a follower starts a new store, the
    /// issuer rotates when it issues, rotations keep the tag). So the rule is
    /// the one for versions with `e` = the writer's tag, in every epoch
    /// including 0 (VERIFY_FINDINGS G1/G2, Lean `Epochs.never_screened` and
    /// `r2_guard` without (HL), i.e. `¬ lax0`): an epoch-0 replica refuses a
    /// tomb under an id tagged for a later epoch. Such a tomb, taken in
    /// epoch 0, would sit in the first rekey's base and every follower would
    /// refuse the issuer whole; or, forwarded later, pass the new epoch's
    /// guard by its forged tag. The apps' ids in epoch 0 carry no tag. Since
    /// G4 the tag is a label ([`id_label`]: number and fingerprint), checked
    /// like a version's: a tomb under an id of a sibling branch is refused.
    pub fn admissible_tomb(&self, t: &Dot) -> bool {
        let (e, ef) = id_label(&t.dev);
        self.label_admissible(e, ef, t)
    }
    /// Drop held tombs the guard of this replica's epoch refuses, and lower
    /// horizon entries it refuses (the dropped tomb under them could be
    /// one). Run by [`Replica::set_epoch`]: an honest replica holds none
    /// (`Epochs.HAdm`), so this does nothing, except to a library made before
    /// epoch 0 screened tombs (G1) that took one from a modified client, and
    /// to a library from before fingerprints when it is upgraded (G4): its
    /// tombs under ids `<base>0<n>` carry no fingerprint and cannot be
    /// relabelled (the id is part of the dot). Such a delete is then undone where a device still holds the version
    /// it deleted (the checksum repair at equal vectors is a union, A7);
    /// nothing becomes unreadable, and the library syncs and rekeys again.
    /// Returns how many tombs were dropped.
    pub fn drop_inadmissible_tombs(&mut self) -> usize {
        let bad: Vec<(String, Dot)> = self.records.values().flat_map(|r| r.tombs.iter().filter(|t| !self.admissible_tomb(t)).map(|t| (r.id.clone(), t.clone()))).collect();
        for (id, t) in &bad {
            let r = Arc::make_mut(self.records.get_mut(id).expect("held record"));
            r.tombs.retain(|x| x != t);
            if r.vers.is_empty() && r.tombs.is_empty() {
                self.records.remove(id);
            }
            self.by_dot.remove(t);
            self.tombs -= 1;
        }
        let lower: Vec<(String, u64)> = self.h.iter().filter(|(d, n)| !self.admissible_tomb(&Dot::new((*d).clone(), **n))).map(|(d, n)| (d.clone(), *n)).collect();
        for (d, n) in lower {
            let (e, ef) = id_label(&d);
            let keep = if e < self.epoch && ef == self.fp_of(e) { self.cuts.get(&e).map_or(0, |c| c.get(&d).min(n)) } else { 0 };
            if keep == 0 {
                self.h.0.remove(&d);
            } else {
                self.h.0.insert(d, keep);
            }
        }
        bad.len()
    }
    /// Refuse incoming records whole if the guard refuses any of their
    /// versions or tombs, or a horizon `hs` over refused dots (the sender may
    /// have dropped a tomb the guard would refuse). Taking the rest would
    /// still join the sender's vector, which covers what the refused writes
    /// replaced: those versions would then count as seen here and never come.
    fn screen<'a>(&self, recs: impl Iterator<Item = (&'a [Version], &'a [Dot])>, hs: Option<&VClock>) -> Result<(), Error> {
        if self.replay {
            return Ok(());
        }
        let mut out = vec![];
        for (vers, tombs) in recs {
            out.extend(vers.iter().filter(|x| !self.admissible(x)).map(|x| x.dot.clone()));
            out.extend(tombs.iter().filter(|t| !self.admissible_tomb(t)).cloned());
        }
        for (d, n) in hs.into_iter().flat_map(|h| h.iter()) {
            let t = Dot::new(d.clone(), *n);
            if !self.admissible_tomb(&t) {
                out.push(t);
            }
        }
        if out.is_empty() {
            Ok(())
        } else {
            Err(Error::Screened(out))
        }
    }

    /// Run `f` (applying units of this store's own journal) without the
    /// epoch guard: they passed the guard of their time, and a library
    /// journaled before G1 must still open. The caller runs
    /// [`Replica::drop_inadmissible_tombs`] afterwards.
    pub fn replaying<R>(&mut self, f: impl FnOnce(&mut Replica) -> R) -> R {
        self.replay = true;
        let r = f(self);
        self.replay = false;
        r
    }

    /// The cut of the rekey that opened this replica's epoch (None in epoch
    /// 0, or if its cut is not known here).
    pub fn base_cut(&self) -> Option<&VClock> {
        self.epoch.checked_sub(1).and_then(|e| self.cuts.get(&e))
    }
    /// This replica holds the base of its epoch: its vector covers the cut
    /// of the rekey that opened it (always in epoch 0). From then on no
    /// write under a dot the cut covers can enter (the join adds only dots
    /// it has not seen), forged or not (G3).
    pub fn settled(&self) -> bool {
        self.base_cut().is_none_or(|c| self.v.dominates(c))
    }
    /// Whether replica data with closed-epoch writes may come now from the
    /// replica `from` whose vector is `vs` (VERIFY_FINDINGS G3, Lean
    /// `Cex.dot_under_cut`): always once this replica is settled; before
    /// that only from a replica of this epoch (its id carries this epoch's
    /// label, number and fingerprint: an old replica or a backup of one, or
    /// a replica of a sibling branch, does not) that holds the base itself
    /// (`vs` covers the cut), so the transfer is the base, whole.
    pub fn takes_closed_from(&self, from: &str, vs: &VClock) -> bool {
        let (e, ef) = id_label(from);
        self.settled() || (self.is_current(e, ef) && self.base_cut().is_none_or(|c| vs.dominates(c)))
    }
    /// The source check before applying replica data (a delta: its records
    /// and `vs`; a full reconcile: the fetched versions, the listing's tombs,
    /// `vs` and `hs`; a restore: the fetched versions) from the replica
    /// `from`: if [`Replica::takes_closed_from`] says no, refuse it whole
    /// when it holds any write not labelled with this epoch (a version of an
    /// earlier epoch, a tomb or horizon entry under an id of one; anything
    /// else the guard refuses anyway). Writes of this epoch pass: they need
    /// no base. The engine runs it with the peer's hello id; the epoch guard
    /// proper runs in the apply.
    pub fn screen_source<'a>(&self, from: &str, vs: &VClock, recs: impl Iterator<Item = (&'a [Version], &'a [Dot])>, hs: Option<&VClock>) -> Result<(), Error> {
        if self.takes_closed_from(from, vs) {
            return Ok(());
        }
        let mut out = vec![];
        let closed = |d: &str| {
            let (e, ef) = id_label(d);
            !self.is_current(e, ef)
        };
        for (vers, tombs) in recs {
            out.extend(vers.iter().filter(|x| !self.is_current(x.e, &x.ef)).map(|x| x.dot.clone()));
            out.extend(tombs.iter().filter(|t| closed(&t.dev)).cloned());
        }
        for (d, n) in hs.into_iter().flat_map(|h| h.iter()) {
            if closed(d) {
                out.push(Dot::new(d.clone(), *n));
            }
        }
        if out.is_empty() {
            Ok(())
        } else {
            Err(Error::Screened(out))
        }
    }
    /// [`Replica::screen_source`] for what the engine holds: the records a
    /// peer sent (a delta's, or the versions fetched for a full reconcile or
    /// a restore) and, for a full reconcile, its listing (tombs, horizon).
    pub fn screen_sender(&self, from: &str, vs: &VClock, recs: &[Record], l: Option<&Listing>) -> Result<(), Error> {
        let none: &[Version] = &[];
        let lt = l.into_iter().flat_map(|l| l.entries.iter().map(move |e| (none, &e.tombs[..])));
        self.screen_source(from, vs, recs.iter().map(|r| (&r.vers[..], &r.tombs[..])).chain(lt), l.map(|l| &l.hs))
    }

    // ---- durability gate (§2.5) ----

    /// Turn the gate on (for a store that makes writes durable later than it
    /// applies them) or off. Turning it on declares the current state durable.
    pub fn set_gated(&mut self, on: bool) {
        self.gated = on;
        self.durable = self.counter;
        if self.durable_v.is_some() {
            self.durable_v = Some(self.v.clone());
        }
    }
    /// Advertise remote dots too only once they are durable: from now on
    /// [`hello_vector`] is at most the last vector given to
    /// [`mark_durable_v`] (the current vector counts as durable now).
    ///
    /// [`hello_vector`]: Replica::hello_vector
    /// [`mark_durable_v`]: Replica::mark_durable_v
    pub fn track_durable_vector(&mut self) {
        self.durable_v = Some(self.v.clone());
    }
    /// After an fsync: own dots up to `n` and the vector `v` (taken when
    /// the fsynced writes were the last ones) are on disk.
    pub fn mark_durable_v(&mut self, n: u64, v: &VClock) {
        self.mark_durable(n);
        if let Some(d) = &mut self.durable_v {
            for (dev, k) in v.iter() {
                d.raise(dev, (*k).min(self.v.get(dev)));
            }
        }
    }
    /// The vector known durable (the current one without tracking).
    pub fn durable_vector(&self) -> VClock {
        self.durable_v.clone().unwrap_or_else(|| self.v.clone())
    }
    pub fn is_gated(&self) -> bool {
        self.gated
    }
    /// Own dots up to `n` are on disk (call after fsync returned).
    pub fn mark_durable(&mut self, n: u64) {
        self.durable = self.durable.max(n.min(self.counter));
    }
    /// Highest own dot that may be shown to others.
    pub fn durable(&self) -> u64 {
        if self.gated {
            self.durable
        } else {
            self.counter
        }
    }
    /// No own dot is ahead of the disk: deltas, listings, fetches and the
    /// checksum may leave the replica.
    pub fn exposable(&self) -> bool {
        self.durable() >= self.counter
    }
    /// The vector to advertise in hello and ack: my own entry only up to the
    /// durable mark.
    pub fn hello_vector(&self) -> VClock {
        let mut v = match &self.durable_v {
            Some(d) if self.gated => d.clone(),
            _ => self.v.clone(),
        };
        if self.gated && v.get(&self.device) > self.durable {
            if self.durable == 0 {
                v.0.remove(&self.device);
            } else {
                v.0.insert(self.device.clone(), self.durable);
            }
        }
        v
    }
    /// The checksum to advertise next to [`hello_vector`], if it may be: it
    /// would cover non-durable versions otherwise, and not match a peer that
    /// advertises the same vector.
    ///
    /// [`hello_vector`]: Replica::hello_vector
    pub fn exposed_digest(&self) -> Option<String> {
        let all_durable = !self.gated || self.durable_v.as_ref().is_none_or(|d| d == &self.v);
        (self.exposable() && all_durable).then(|| self.digest())
    }
    fn gate(&self) -> Result<(), Error> {
        if self.exposable() {
            Ok(())
        } else {
            Err(Error::NotDurable)
        }
    }

    // ---- device id (§2.6) ----

    /// Someone has seen dots of my device id that I did not write.
    pub fn needs_rotation(&self) -> bool {
        self.v.get(&self.device) > self.counter
    }
    /// Check a peer's vector from its hello: true if it has seen more of my
    /// device id than I wrote (this store was rolled back or copied).
    pub fn peer_saw_more(&self, peer: &VClock) -> bool {
        peer.get(&self.device) > self.counter
    }
    /// Continue under a fresh device id. Nothing is lost: versions written
    /// under the old id stay as they are, and the old id's later dots that
    /// peers hold arrive like anyone else's, because my vector still says
    /// only how far I really got. With the gate on, own dots must be durable
    /// first: under the new id they would no longer count as mine.
    pub fn rotate(&mut self, new_device: impl Into<String>) -> Result<(), Error> {
        let new_device = new_device.into();
        self.gate()?;
        if new_device.is_empty() || new_device == self.device || self.v.get(&new_device) > 0 {
            return Err(Error::Malformed(format!("device id {new_device:?} is not fresh")));
        }
        self.device = new_device;
        self.counter = 0;
        self.durable = 0;
        Ok(())
    }

    // ---- local writes ----

    /// Apply local changes, one new dot per op, as one commit. Returns each
    /// op's dot (None for deleting a record that has no live version).
    pub fn commit(&mut self, ops: &[Op]) -> Result<Vec<Option<Dot>>, Error> {
        if self.needs_rotation() {
            return Err(Error::NeedRotation);
        }
        if self.epoch > 0 && id_label(&self.device) != self.label() {
            // Its tombs would be refused by every other replica of the epoch.
            return Err(Error::Malformed(format!("replica id {} is not of epoch {} ({})", self.device, self.epoch, self.fp_of(self.epoch))));
        }
        let mut new_vaults: BTreeSet<&str> = BTreeSet::new();
        let mut new_once: BTreeSet<&str> = BTreeSet::new();
        for op in ops {
            match op {
                Op::Put { id, kind, k, .. } => {
                    if id.is_empty() || kind.is_empty() {
                        return Err(Error::Malformed("empty id or kind".into()));
                    }
                    match self.records.get(id) {
                        Some(r) if &r.kind != kind => return Err(Error::Kind(id.clone())),
                        Some(_) if write_once(kind) => return Err(Error::Immutable(id.clone())),
                        _ => {}
                    }
                    if write_once(kind) && !new_once.insert(id) {
                        return Err(Error::Immutable(id.clone()));
                    }
                    if kind == VAULT {
                        new_vaults.insert(id);
                    }
                    if let Some(k) = k {
                        let known = new_vaults.contains(k.as_str()) || self.records.get(k).map_or(false, |r| r.kind == VAULT && r.is_live());
                        if !known {
                            return Err(Error::UnknownKey(k.clone()));
                        }
                    }
                }
                Op::Delete { id } => {
                    if self.records.get(id).map_or(false, |r| write_once(&r.kind)) || new_once.contains(id.as_str()) {
                        return Err(Error::Immutable(id.clone()));
                    }
                }
            }
        }
        let mut out = Vec::with_capacity(ops.len());
        for op in ops {
            match op {
                Op::Put { id, kind, v, k } => {
                    let dot = self.next_dot();
                    let ver = Version { dot: dot.clone(), v: v.clone(), k: k.clone(), e: self.epoch, ef: self.fp_of(self.epoch).to_string() };
                    self.set_record(id, kind, vec![ver], vec![]);
                    out.push(Some(dot));
                }
                Op::Delete { id } => {
                    let Some(kind) = self.records.get(id).filter(|r| r.is_live()).map(|r| r.kind.clone()) else {
                        out.push(None);
                        continue;
                    };
                    let dot = self.next_dot();
                    self.set_record(id, &kind, vec![], vec![dot.clone()]);
                    out.push(Some(dot));
                }
            }
        }
        self.prune();
        Ok(out)
    }

    pub fn put(&mut self, id: &str, kind: &str, v: &str, k: Option<&str>) -> Result<Dot, Error> {
        let op = Op::Put { id: id.into(), kind: kind.into(), v: v.into(), k: k.map(Into::into) };
        Ok(self.commit(&[op])?.pop().flatten().expect("put issues a dot"))
    }

    pub fn delete(&mut self, id: &str) -> Result<Option<Dot>, Error> {
        Ok(self.commit(&[Op::Delete { id: id.into() }])?.pop().flatten())
    }

    fn next_dot(&mut self) -> Dot {
        self.counter += 1;
        self.v.raise(&self.device.clone(), self.counter);
        Dot::new(self.device.clone(), self.counter)
    }

    // ---- sync ----

    /// The delta for a peer whose vector is `peer`: every record holding a
    /// dot `peer` does not cover. `Err(NeedFull)` if `peer` does not cover
    /// my horizon (a dropped tomb could be the only trace of a deletion).
    pub fn delta_for(&self, peer: &VClock) -> Result<Delta, Error> {
        self.gate()?;
        if !peer.dominates(&self.h) {
            return Err(Error::NeedFull);
        }
        let mut ids = BTreeSet::new();
        for (dev, &max) in self.v.iter() {
            let from = peer.get(dev) + 1;
            if from > max {
                continue;
            }
            for (_, (id, _)) in self.by_dot.range(Dot::new(dev.clone(), from)..=Dot::new(dev.clone(), max)) {
                ids.insert(id.clone());
            }
        }
        let records = ids.iter().filter_map(|id| self.records.get(id).map(|r| Record::clone(r))).collect();
        Ok(Delta { for_v: peer.clone(), vs: self.v.clone(), records })
    }

    /// Apply a complete delta atomically: either everything (and then
    /// `V := V ⊔ Vs`) or nothing.
    pub fn apply_delta(&mut self, d: &Delta) -> Result<Applied, Error> {
        if !self.v.dominates(&d.for_v) {
            return Err(Error::Gap);
        }
        self.screen(d.records.iter().map(|s| (&s.vers[..], &s.tombs[..])), None)?;
        let mut staged = Vec::with_capacity(d.records.len());
        let mut seen_ids = BTreeSet::new();
        let mut seen_dots = BTreeSet::new();
        for s in &d.records {
            if !seen_ids.insert(&s.id) {
                return Err(Error::Malformed(format!("record {} twice", s.id)));
            }
            self.check_incoming(s, &d.vs, &mut seen_dots)?;
            let empty = Record { id: s.id.clone(), kind: s.kind.clone(), ..Default::default() };
            let r = self.records.get(&s.id).map(|r| &**r).unwrap_or(&empty);
            let (vers, tombs) = join(r, &self.v, s, &d.vs);
            staged.push((s.id.clone(), s.kind.clone(), vers, tombs));
        }
        Ok(self.commit_staged(staged, &d.vs, None))
    }

    /// [`Replica::apply_delta`] taking the delta by value: the incoming
    /// versions move into the replica instead of being copied (a first sync
    /// holds one copy of them less). Same checks, same result.
    pub fn apply_delta_owned(&mut self, d: Delta) -> Result<Applied, Error> {
        if !self.v.dominates(&d.for_v) {
            return Err(Error::Gap);
        }
        self.screen(d.records.iter().map(|s| (&s.vers[..], &s.tombs[..])), None)?;
        let Delta { vs, records, .. } = d;
        let mut seen_ids = BTreeSet::new();
        let mut seen_dots = BTreeSet::new();
        for s in &records {
            if !seen_ids.insert(&s.id) {
                return Err(Error::Malformed(format!("record {} twice", s.id)));
            }
            self.check_incoming(s, &vs, &mut seen_dots)?;
        }
        drop((seen_ids, seen_dots));
        let mut staged = Vec::with_capacity(records.len());
        for s in records {
            let r = self.records.get(&s.id).map(|r| &**r);
            let mut vers: Vec<Version> = r.map_or(vec![], |r| r.vers.iter().filter(|x| r.kind == MEMBER || s.has_ver(&x.dot).is_some() || !vs.covers(&x.dot)).cloned().collect());
            let mut tombs: BTreeSet<Dot> = r.map_or(BTreeSet::new(), |r| r.tombs.iter().cloned().collect());
            let Record { id, kind, vers: svers, tombs: stombs } = s;
            for y in svers {
                if r.map_or(true, |r| r.has_ver(&y.dot).is_none()) && !self.v.covers(&y.dot) {
                    vers.push(y);
                }
            }
            vers.sort_by(|a, b| a.dot.cmp(&b.dot));
            tombs.extend(stombs.into_iter().filter(|t| !self.v.covers(t)));
            staged.push((id, kind, vers, tombs.into_iter().collect()));
        }
        Ok(self.commit_staged(staged, &vs, None))
    }

    /// The listing for a full reconcile.
    pub fn listing(&self) -> Result<Listing, Error> {
        self.gate()?;
        let entries = self
            .records
            .values()
            .map(|r| ListEntry { id: r.id.clone(), kind: r.kind.clone(), vers: r.vers.iter().map(|x| x.dot.clone()).collect(), tombs: r.tombs.clone() })
            .collect();
        Ok(Listing { vs: self.v.clone(), hs: self.h.clone(), entries })
    }

    /// Versions of a peer's listing I must fetch before [`apply_full`]: the
    /// ones I have not seen (seen-but-absent ones are dead).
    ///
    /// [`apply_full`]: Replica::apply_full
    pub fn full_wants(&self, l: &Listing) -> Vec<Dot> {
        l.entries.iter().flat_map(|e| e.vers.iter()).filter(|d| !self.v.covers(d)).cloned().collect()
    }

    /// Serve fetched versions (for a peer's `full_wants`), grouped as records
    /// that carry only the requested versions.
    pub fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, Error> {
        self.gate()?;
        let mut out: BTreeMap<String, Record> = BTreeMap::new();
        let mut missing = vec![];
        for d in dots {
            let found = match self.by_dot.get(d) {
                Some((id, false)) => self.records.get(id).and_then(|r| r.has_ver(d).map(|x| (r, x.clone()))),
                _ => None,
            };
            match found {
                Some((r, x)) => out.entry(r.id.clone()).or_insert_with(|| Record { id: r.id.clone(), kind: r.kind.clone(), ..Default::default() }).vers.push(x),
                None => missing.push(d.clone()),
            }
        }
        if !missing.is_empty() {
            return Err(Error::Missing(missing));
        }
        Ok(out.into_values().collect())
    }

    /// Exact join with a peer's whole state: the listing gives every record's
    /// dots, `fetched` the payloads of [`full_wants`]. Records I hold that the
    /// listing does not name are joined with an empty set, so whatever the
    /// peer has seen and dropped dies here too. Afterwards `V ⊔= Vs` and
    /// `H ⊔= Hs`: the peer may have dropped tombs I now cover without holding.
    ///
    /// [`full_wants`]: Replica::full_wants
    pub fn apply_full(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, Error> {
        let none: &[Version] = &[];
        let no: &[Dot] = &[];
        self.screen(fetched.iter().map(|r| (&r.vers[..], no)).chain(l.entries.iter().map(|e| (none, &e.tombs[..]))), Some(&l.hs))?;
        let mut pay: BTreeMap<&Dot, (&Record, &Version)> = BTreeMap::new();
        for r in fetched {
            for x in &r.vers {
                pay.insert(&x.dot, (r, x));
            }
        }
        let mut missing = vec![];
        let mut seen_ids = BTreeSet::new();
        let mut seen_dots = BTreeSet::new();
        let mut staged = vec![];
        for e in &l.entries {
            if !seen_ids.insert(e.id.clone()) {
                return Err(Error::Malformed(format!("record {} twice", e.id)));
            }
            let mine = self.records.get(&e.id).map(|r| &**r);
            let mut s = Record { id: e.id.clone(), kind: e.kind.clone(), vers: vec![], tombs: e.tombs.clone() };
            for d in &e.vers {
                if let Some(x) = mine.and_then(|r| r.has_ver(d)) {
                    s.vers.push(x.clone());
                } else if !self.v.covers(d) {
                    match pay.get(d) {
                        Some((pr, x)) if pr.id == e.id => s.vers.push((*x).clone()),
                        _ => missing.push(d.clone()),
                    }
                }
                // else: seen and not held, so dead here; the join would drop it
                // anyway, and no payload is needed.
            }
            self.check_incoming(&s, &l.vs, &mut seen_dots)?;
            for d in e.vers.iter().chain(e.tombs.iter()) {
                if !l.vs.covers(d) {
                    return Err(Error::Malformed(format!("dot {d} not covered by the listing's vector")));
                }
            }
            let empty = Record { id: e.id.clone(), kind: e.kind.clone(), ..Default::default() };
            let (vers, tombs) = join(mine.unwrap_or(&empty), &self.v, &s, &l.vs);
            staged.push((e.id.clone(), e.kind.clone(), vers, tombs));
        }
        if !missing.is_empty() {
            return Err(Error::Missing(missing));
        }
        for r in self.records.values() {
            if !seen_ids.contains(&r.id) {
                let empty = Record { id: r.id.clone(), kind: r.kind.clone(), ..Default::default() };
                let (vers, tombs) = join(r, &self.v, &empty, &l.vs);
                staged.push((r.id.clone(), r.kind.clone(), vers, tombs));
            }
        }
        Ok(self.commit_staged(staged, &l.vs, Some(&l.hs)))
    }

    /// Versions a peer's listing names that I cover but do not hold: at equal
    /// vectors (`l.vs == V`) either lost here (`converge`: an honest run
    /// loses nothing) or no longer current here. A replaced version (a later
    /// `put`) and a deleted one are not held either, and nothing remembers
    /// why: a version carries no causal context and a tomb only its own dot.
    /// So a damaged peer that lost the newest write of a record and still
    /// lists the old version gets it taken back here, as a sibling next to the
    /// newer one, or the deleted record live again. That is kept on
    /// purpose: telling the two apart would need per-version causal data in
    /// the listing, and the other answer (leave it) drops the only copy when
    /// the version really was lost. [`restore_lost`] takes them back.
    ///
    /// [`restore_lost`]: Replica::restore_lost
    pub fn lost_wants(&self, l: &Listing) -> Vec<Dot> {
        if l.vs != self.v {
            return vec![];
        }
        l.entries.iter().flat_map(|e| e.vers.iter()).filter(|d| self.v.covers(d) && !self.by_dot.contains_key(*d)).cloned().collect()
    }

    /// The repair of a checksum mismatch at equal vectors is a union
    /// (VERIFY_FINDINGS A7, `Y4.again_drops`): take back the versions of the
    /// peer's listing `l` that were lost here ([`lost_wants`], payloads in
    /// `fetched`), drop nothing. Only at equal vectors; dots must be named by
    /// the listing under the same record and must not mean something else here.
    ///
    /// [`lost_wants`]: Replica::lost_wants
    pub fn restore_lost(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, Error> {
        if l.vs != self.v {
            return Err(Error::Malformed("restore of lost versions at unequal vectors".into()));
        }
        let no: &[Dot] = &[];
        self.screen(fetched.iter().map(|r| (&r.vers[..], no)), None)?;
        let named: BTreeMap<&Dot, &ListEntry> = l.entries.iter().flat_map(|e| e.vers.iter().map(move |d| (d, e))).collect();
        let mut seen = BTreeSet::new();
        let mut staged = vec![];
        let mut revived = vec![];
        for r in fetched {
            let add: Vec<Version> = r.vers.iter().filter(|x| named.get(&x.dot).is_some_and(|e| e.id == r.id && e.kind == r.kind) && !self.by_dot.contains_key(&x.dot)).cloned().collect();
            if add.is_empty() {
                continue;
            }
            self.check_incoming(&Record { id: r.id.clone(), kind: r.kind.clone(), vers: add.clone(), tombs: vec![] }, &l.vs, &mut seen)?;
            let (mut vers, tombs) = self.records.get(&r.id).map_or((vec![], vec![]), |m| (m.vers.clone(), m.tombs.clone()));
            revived.extend(add.iter().map(|x| x.dot.clone()));
            vers.extend(add);
            staged.push((r.id.clone(), r.kind.clone(), vers, tombs));
        }
        let vs = self.v.clone();
        let mut ap = self.commit_staged(staged, &vs, None);
        ap.revived = revived;
        Ok(ap)
    }

    /// Validate an incoming record before anything is changed: its kind, that
    /// its dots are covered by the sender's vector, and that no dot means
    /// something else here (two writers under one device id).
    fn check_incoming(&self, s: &Record, vs: &VClock, seen: &mut BTreeSet<Dot>) -> Result<(), Error> {
        if let Some(r) = self.records.get(&s.id) {
            if r.kind != s.kind {
                return Err(Error::Kind(s.id.clone()));
            }
        }
        for x in &s.vers {
            if !vs.covers(&x.dot) {
                return Err(Error::Malformed(format!("dot {} not covered by the sender's vector", x.dot)));
            }
            if !seen.insert(x.dot.clone()) {
                return Err(Error::Collision(x.dot.clone()));
            }
            match self.by_dot.get(&x.dot) {
                None => {}
                Some((id, false)) if id == &s.id => {
                    if self.records[id].has_ver(&x.dot) != Some(x) {
                        return Err(Error::Collision(x.dot.clone()));
                    }
                }
                Some(_) => return Err(Error::Collision(x.dot.clone())),
            }
        }
        for t in &s.tombs {
            if !vs.covers(t) {
                return Err(Error::Malformed(format!("tomb {t} not covered by the sender's vector")));
            }
            if !seen.insert(t.clone()) {
                return Err(Error::Collision(t.clone()));
            }
            match self.by_dot.get(t) {
                None => {}
                Some((id, true)) if id == &s.id => {}
                Some(_) => return Err(Error::Collision(t.clone())),
            }
        }
        Ok(())
    }

    fn commit_staged(&mut self, staged: Vec<(String, String, Vec<Version>, Vec<Dot>)>, vs: &VClock, hs: Option<&VClock>) -> Applied {
        let mut changed = vec![];
        for (id, kind, vers, tombs) in staged {
            if self.set_record(&id, &kind, vers, tombs) {
                changed.push(id);
            }
        }
        self.v.join(vs);
        if let Some(hs) = hs {
            self.h.join(hs);
        }
        self.prune();
        Applied { changed, rotate: self.needs_rotation(), dropped: vec![], revived: vec![] }
    }

    /// Replace a record's versions and tombs, keeping checksum, dot index and
    /// tomb count in step. Returns whether the set of live versions changed.
    fn set_record(&mut self, id: &str, kind: &str, mut vers: Vec<Version>, mut tombs: Vec<Dot>) -> bool {
        vers.sort_by(|a, b| a.dot.cmp(&b.dot));
        tombs.sort();
        tombs.dedup();
        let old = self.records.remove(id).unwrap_or_else(|| Arc::new(Record { id: id.into(), kind: kind.into(), ..Default::default() }));
        let mut changed = false;
        for x in &old.vers {
            if !vers.iter().any(|y| y.dot == x.dot) {
                self.sum.sub(version_hash(&old.kind, id, x));
                self.by_dot.remove(&x.dot);
                changed = true;
            }
        }
        for y in &vers {
            if !old.vers.iter().any(|x| x.dot == y.dot) {
                self.sum.add(version_hash(kind, id, y));
                self.by_dot.insert(y.dot.clone(), (id.to_string(), false));
                changed = true;
            }
        }
        for t in &old.tombs {
            if tombs.binary_search(t).is_err() {
                self.by_dot.remove(t);
                self.tombs -= 1;
            }
        }
        for t in &tombs {
            if old.tombs.binary_search(t).is_err() {
                self.by_dot.insert(t.clone(), (id.to_string(), true));
                self.fifo.push_back((id.to_string(), t.clone()));
                self.tombs += 1;
            }
        }
        if let Some(d) = self.deaths.as_mut() {
            if old.is_live() && vers.is_empty() {
                d.push(old.clone());
            }
        }
        if !vers.is_empty() || !tombs.is_empty() {
            self.records.insert(id.to_string(), Arc::new(Record { id: id.into(), kind: kind.into(), vers, tombs }));
        }
        changed
    }

    /// Drop the oldest tombs above the cap and raise the horizon over them.
    fn prune(&mut self) {
        while self.tombs > self.cap {
            let Some((id, t)) = self.fifo.pop_front() else { break };
            if self.by_dot.get(&t) != Some(&(id.clone(), true)) {
                continue; // stale entry
            }
            let r = Arc::make_mut(self.records.get_mut(&id).expect("indexed record"));
            r.tombs.retain(|x| x != &t);
            if r.vers.is_empty() && r.tombs.is_empty() {
                self.records.remove(&id);
            }
            self.by_dot.remove(&t);
            self.tombs -= 1;
            self.h.raise(&t.dev, t.n);
        }
        if self.fifo.len() > 2 * self.tombs + 64 {
            let by_dot = &self.by_dot;
            self.fifo.retain(|(id, t)| by_dot.get(t).map(|(i, tomb)| *tomb && i == id).unwrap_or(false));
        }
    }

    // ---- persistence ----

    pub fn snapshot(&self) -> Snapshot {
        let records = self.records.values().map(|r| Record { tombs: vec![], ..Record::clone(r) }).collect();
        let by_dot = &self.by_dot;
        let tombs = self.fifo.iter().filter(|(id, t)| by_dot.get(t).map(|(i, tomb)| *tomb && i == id).unwrap_or(false)).cloned().collect();
        Snapshot {
            lib: self.lib.clone(),
            device: self.device.clone(),
            counter: self.counter,
            v: self.v.clone(),
            h: self.h.clone(),
            digest: self.digest(),
            records,
            tombs,
        }
    }

    /// The same snapshot, sharing the records instead of copying them: cheap
    /// to take (under a store lock), serialized later (outside it) exactly
    /// as [`Replica::snapshot`] would be.
    pub fn snapshot_shared(&self) -> SharedSnapshot {
        let by_dot = &self.by_dot;
        SharedSnapshot {
            lib: self.lib.clone(),
            device: self.device.clone(),
            counter: self.counter,
            v: self.v.clone(),
            h: self.h.clone(),
            digest: self.digest(),
            records: self.records.values().cloned().collect(),
            tombs: self.fifo.iter().filter(|(id, t)| by_dot.get(t).map(|(i, tomb)| *tomb && i == id).unwrap_or(false)).cloned().collect(),
        }
    }

    /// Rebuild a replica and prove it: every dot unique and covered by the
    /// vector, and the checksum equal to the one written with it.
    pub fn restore(s: &Snapshot, tomb_cap: usize) -> Result<Replica, Error> {
        Replica::restore_owned(s.clone(), tomb_cap)
    }

    /// [`Replica::restore`] taking the snapshot by value: its records move
    /// into the replica instead of being copied (at open the parsed snapshot
    /// and the replica are not both in memory in full).
    pub fn restore_owned(s: Snapshot, tomb_cap: usize) -> Result<Replica, Error> {
        let Snapshot { lib, device, counter, v, h, digest, records, tombs: tomb_list } = s;
        let mut r = Replica::new(lib, device);
        r.counter = counter;
        r.h = h;
        r.cap = usize::MAX; // do not prune while loading
        let mut tombs: BTreeMap<&str, Vec<Dot>> = BTreeMap::new();
        for (id, t) in &tomb_list {
            tombs.entry(id).or_default().push(t.clone());
        }
        let mut seen = BTreeSet::new();
        for rec in records {
            if r.records.contains_key(&rec.id) {
                return Err(Error::Malformed(format!("record {} twice", rec.id)));
            }
            let ts = tombs.remove(rec.id.as_str()).unwrap_or_default();
            for d in rec.vers.iter().map(|x| &x.dot).chain(ts.iter()) {
                if !v.covers(d) || !seen.insert(d.clone()) {
                    return Err(Error::Malformed(format!("dot {d} not covered or not unique")));
                }
            }
            let Record { id, kind, vers, .. } = rec;
            r.set_record(&id, &kind, vers, vec![]);
            // Tombs in their original arrival order.
            let rr = Arc::make_mut(r.records.entry(id.clone()).or_insert_with(|| Arc::new(Record { id: id.clone(), kind, ..Default::default() })));
            rr.tombs.extend(ts);
            rr.tombs.sort();
            if rr.vers.is_empty() && rr.tombs.is_empty() {
                r.records.remove(&id);
            }
        }
        drop(seen);
        if let Some((id, _)) = tombs.into_iter().next() {
            return Err(Error::Malformed(format!("tomb for unknown record {id}")));
        }
        for (id, t) in tomb_list {
            r.by_dot.insert(t.clone(), (id.clone(), true));
            r.fifo.push_back((id, t));
            r.tombs += 1;
        }
        r.v = v;
        // The checksum kept while loading is the sum over every version, as
        // `recompute_digest` would compute it again.
        if r.sum.hex() != digest {
            return Err(Error::Digest { have: r.sum.hex(), want: digest });
        }
        r.cap = tomb_cap;
        r.prune();
        Ok(r)
    }

    // ---- a replica left behind (§13.4) ----

    /// This replica holds the whole base of its key epoch: its id carries the
    /// epoch's label and its vector covers the cut of the rekey that opened it.
    /// Such a replica can hand the base to a follower (G3,
    /// [`Replica::takes_closed_from`]). Never in epoch 0, which has no base.
    pub fn holds_base(&self) -> bool {
        let (e, ef) = id_label(&self.device);
        self.epoch > 0 && self.is_current(e, ef) && self.base_cut().is_some_and(|c| self.v.dominates(c))
    }

    /// What a device keeps of an epoch it leaves while it [`Replica::holds_base`]
    /// (None otherwise): the JSON of [`Frozen`]. Both apps store these bytes as
    /// they are (invariant 8). Own dots go in with it, so take it from a replica
    /// whose writes are all on disk (invariant 2: it is sent to peers later).
    pub fn freeze(&self) -> Option<String> {
        if !self.holds_base() {
            return None;
        }
        serde_json::to_string(&Frozen { format: FROZEN_FORMAT, epoch: self.epoch, cuts: self.cuts.clone(), fps: self.fps.clone(), rep: self.snapshot() }).ok()
    }

    /// A [`Replica::freeze`] read back, with every dot and the checksum
    /// checked. For handing the base out as it is: it takes no write.
    pub fn frozen(text: &str, tomb_cap: usize) -> Result<Replica, Error> {
        let f: Frozen = serde_json::from_str(text).map_err(|e| Error::Malformed(format!("frozen replica: {e}")))?;
        if f.format != FROZEN_FORMAT {
            return Err(Error::Malformed(format!("frozen replica of format {}", f.format)));
        }
        let mut r = Replica::restore_owned(f.rep, tomb_cap)?;
        r.set_epoch(f.epoch, f.fps, f.cuts);
        if !r.holds_base() {
            return Err(Error::Malformed("a frozen replica without its base".into()));
        }
        Ok(r)
    }

    /// Back in the epoch of a frozen replica: the replica again, under the
    /// fresh id `device` of that epoch. A new id because the frozen bytes may
    /// be older than what this device last wrote under theirs (a restored
    /// folder), and a dot names one content forever (invariant 1). Also
    /// returns the id it was frozen under.
    pub fn thaw(text: &str, device: &str, tomb_cap: usize) -> Result<(Replica, String), Error> {
        let mut r = Replica::frozen(text, tomb_cap)?;
        let was = r.device().to_string();
        let (e, ef) = id_label(device);
        if !r.is_current(e, ef) {
            return Err(Error::Malformed(format!("device id {device:?} is not of the frozen epoch")));
        }
        r.rotate(device)?;
        Ok((r, was))
    }
}

/// Format number of [`Frozen`].
pub const FROZEN_FORMAT: u32 = 1;

/// A replica left behind in a key epoch (§13.4): its snapshot with the epoch,
/// the cuts and the path's fingerprints.
#[derive(Serialize, Deserialize)]
pub struct Frozen {
    pub format: u32,
    pub epoch: u32,
    pub cuts: BTreeMap<u32, VClock>,
    pub fps: BTreeMap<u32, String>,
    pub rep: Snapshot,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §13.4: only a replica holding its epoch's base is frozen; the frozen
    /// bytes read back as they were, and thawing takes a new id of the epoch.
    #[test]
    fn a_replica_holding_its_base_freezes_and_thaws() {
        let fps: BTreeMap<u32, String> = [(1, "abcdefgh".to_string())].into();
        let mut i = Replica::new("L", "iia");
        i.put("r", "i", "before", None).unwrap();
        assert!(i.freeze().is_none(), "epoch 0 has no base");
        let cuts: BTreeMap<u32, VClock> = [(0, i.vector().clone())].into();
        let mut f = Replica::new("L", epoch_device_id("ff", 1, "abcdefgh"));
        f.set_epoch(1, fps.clone(), cuts.clone());
        assert!(!f.holds_base() && f.freeze().is_none(), "a follower without the base");
        i.set_epoch(1, fps, cuts);
        assert!(i.freeze().is_none(), "an id of the epoch left");
        i.rotate(epoch_device_id("iib", 1, "abcdefgh")).unwrap();
        i.put("s", "i", "after", None).unwrap();
        let text = i.freeze().unwrap();
        let r = Replica::frozen(&text, DEFAULT_TOMB_CAP).unwrap();
        assert_eq!((r.device(), r.vector(), r.digest()), (i.device(), i.vector(), i.digest()));
        assert_eq!(r.freeze().as_deref(), Some(text.as_str()), "byte for byte");
        let new = epoch_device_id("iic", 1, "abcdefgh");
        let (t, was) = Replica::thaw(&text, &new, DEFAULT_TOMB_CAP).unwrap();
        assert_eq!((was.as_str(), t.device(), t.counter()), (i.device(), new.as_str(), 0));
        assert_eq!((t.vector(), t.digest(), t.holds_base()), (i.vector(), i.digest(), true));
        assert!(Replica::thaw(&text, "iid", DEFAULT_TOMB_CAP).is_err(), "an id of another epoch");
        assert!(Replica::thaw(&text, i.device(), DEFAULT_TOMB_CAP).is_err(), "never the id it had");
    }

    fn ver(dev: &str, n: u64, v: &str) -> Version {
        Version { dot: Dot::new(dev, n), v: v.into(), k: None, e: 0, ef: String::new() }
    }
    fn rec(vers: Vec<Version>, tombs: Vec<Dot>) -> Record {
        Record { id: "x".into(), kind: "i".into(), vers, tombs }
    }
    fn vc(e: &[(&str, u64)]) -> VClock {
        let mut v = VClock::new();
        for (d, n) in e {
            v.raise(d, *n);
        }
        v
    }
    fn dots(v: &[Version]) -> Vec<String> {
        v.iter().map(|x| x.dot.to_string()).collect()
    }

    #[test]
    fn join_rule() {
        // R = {a1}, S = {a1}: common versions stay.
        let (v, _) = join(&rec(vec![ver("a", 1, "p")], vec![]), &vc(&[("a", 1)]), &rec(vec![ver("a", 1, "p")], vec![]), &vc(&[("a", 1)]));
        assert_eq!(dots(&v), ["a:1"]);
        // B overwrote a1 with b1: S = {b1}, Vs covers a1 → a1 goes.
        let (v, _) = join(&rec(vec![ver("a", 1, "p")], vec![]), &vc(&[("a", 1)]), &rec(vec![ver("b", 1, "q")], vec![]), &vc(&[("a", 1), ("b", 1)]));
        assert_eq!(dots(&v), ["b:1"]);
        // Concurrent edits: a2 (unseen by B) and b1 (unseen by A) are siblings.
        let (v, _) = join(&rec(vec![ver("a", 2, "p")], vec![]), &vc(&[("a", 2)]), &rec(vec![ver("b", 1, "q")], vec![]), &vc(&[("a", 1), ("b", 1)]));
        assert_eq!(dots(&v), ["a:2", "b:1"]);
        // Delete (tomb b1, Vs covers a1) meets a concurrent edit a2: the edit stays.
        let (v, t) = join(&rec(vec![ver("a", 2, "p")], vec![]), &vc(&[("a", 2)]), &rec(vec![], vec![Dot::new("b", 1)]), &vc(&[("a", 1), ("b", 1)]));
        assert_eq!(dots(&v), ["a:2"]);
        assert_eq!(t, vec![Dot::new("b", 1)]);
        // Delete that saw everything: nothing remains, the tomb travels.
        let (v, t) = join(&rec(vec![ver("a", 2, "p")], vec![]), &vc(&[("a", 2)]), &rec(vec![], vec![Dot::new("b", 1)]), &vc(&[("a", 2), ("b", 1)]));
        assert!(v.is_empty() && t == vec![Dot::new("b", 1)]);
        // A version I have seen and dropped does not come back.
        let (v, _) = join(&rec(vec![ver("b", 2, "r")], vec![]), &vc(&[("a", 1), ("b", 2)]), &rec(vec![ver("a", 1, "p")], vec![]), &vc(&[("a", 1)]));
        assert_eq!(dots(&v), ["b:2"]);
        // Commutative and idempotent on a sample.
        let r = rec(vec![ver("a", 2, "p"), ver("c", 1, "z")], vec![Dot::new("a", 1)]);
        let s = rec(vec![ver("b", 1, "q"), ver("c", 1, "z")], vec![]);
        let (vr, vs) = (vc(&[("a", 2), ("c", 1)]), vc(&[("a", 1), ("b", 1), ("c", 1)]));
        let (j1, _) = join(&r, &vr, &s, &vs);
        let (j2, _) = join(&s, &vs, &r, &vr);
        assert_eq!(j1, j2);
        let mut vrs = vr.clone();
        vrs.join(&vs);
        let jr = rec(j1.clone(), vec![]);
        assert_eq!(join(&jr, &vrs, &jr, &vrs).0, j1);
    }

    #[test]
    fn local_writes_delta_and_digest() {
        let mut a = Replica::new("L", "a");
        let mut b = Replica::new("L", "b");
        a.commit(&[
            Op::Put { id: "x".into(), kind: "i".into(), v: "1".into(), k: None },
            Op::Put { id: "vault".into(), kind: VAULT.into(), v: "params".into(), k: None },
            Op::Put { id: "y".into(), kind: "i".into(), v: "2".into(), k: Some("vault".into()) },
        ])
        .unwrap();
        assert_eq!(a.counter(), 3);
        let d = a.delta_for(b.vector()).unwrap();
        assert_eq!(d.records.len(), 3);
        let ap = b.apply_delta(&d).unwrap();
        assert_eq!(ap.changed, ["vault", "x", "y"]);
        assert_eq!(a.vector(), b.vector());
        assert_eq!(a.digest(), b.digest());
        assert!(b.apply_delta(&d).unwrap().changed.is_empty(), "idempotent");
        // b deletes x, a edits y concurrently.
        b.delete("x").unwrap();
        a.put("y", "i", "3", None).unwrap();
        let (da, db) = (a.delta_for(b.vector()).unwrap(), b.delta_for(a.vector()).unwrap());
        assert_eq!(da.records.len(), 1);
        assert_eq!(db.records.len(), 1);
        a.apply_delta(&db).unwrap();
        b.apply_delta(&da).unwrap();
        assert_eq!(a.vector(), b.vector());
        assert_eq!(a.digest(), b.digest());
        assert!(!a.record("x").unwrap().is_live());
        assert_eq!(a.recompute_digest(), a.digest_raw());
        // A delta made for a vector the receiver does not cover is refused.
        let mut c = Replica::new("L", "c");
        let stale = a.delta_for(b.vector()).unwrap();
        assert_eq!(c.apply_delta(&stale), Err(Error::Gap));
        assert_eq!(c.vector(), &VClock::new());
    }

    /// A damaged peer that lost the newest write of a record (its
    /// vector covers it) still lists the older version. At equal vectors a
    /// replica cannot tell that version from one it lost: a `put` replaced
    /// it or a `delete` removed it, and nothing remembers which, so the
    /// repair (a union, A7) takes it back. These tests pin that: the cost of
    /// never dropping a version that might be the only copy.
    fn damaged_pair() -> (Replica, Replica) {
        let mut h = Replica::new("L", "h");
        let mut d = Replica::new("L", "d");
        h.put("r", "i", "old", None).unwrap();
        h.put("s", "i", "other", None).unwrap();
        d.apply_delta(&h.delta_for(d.vector()).unwrap()).unwrap();
        (h, d)
    }
    /// `d` receives `h`'s delta without the record `id`: its vector covers
    /// the newest write, its content is the old one.
    fn lose_record(h: &Replica, d: &mut Replica, id: &str) {
        let mut delta = h.delta_for(d.vector()).unwrap();
        delta.records.retain(|r| r.id != id);
        d.apply_delta(&delta).unwrap();
    }
    /// Both sides repair from the other's listing, as the sync engine does at
    /// a checksum mismatch with equal vectors.
    fn repair_both(h: &mut Replica, d: &mut Replica) {
        let (lh, ld) = (h.listing().unwrap(), d.listing().unwrap());
        let (wh, wd) = (h.lost_wants(&ld), d.lost_wants(&lh));
        let fetch = |from: &Replica, want: &[Dot]| -> Vec<Record> { from.records().filter(|r| r.vers.iter().any(|x| want.contains(&x.dot))).cloned().collect() };
        let (fh, fd) = (fetch(d, &wh), fetch(h, &wd));
        h.restore_lost(&ld, &fh).unwrap();
        d.restore_lost(&lh, &fd).unwrap();
    }

    #[test]
    fn restore_lost_brings_back_an_overwritten_version_as_a_sibling() {
        let (mut h, mut d) = damaged_pair();
        let old = h.record("r").unwrap().vers[0].dot.clone();
        h.put("r", "i", "new", None).unwrap();
        h.put("s", "i", "other2", None).unwrap();
        lose_record(&h, &mut d, "r");
        assert_eq!(h.vector(), d.vector());
        assert_ne!(h.digest(), d.digest(), "the damage shows as a checksum mismatch");
        assert_eq!(h.lost_wants(&d.listing().unwrap()), vec![old.clone()], "the healthy side takes the replaced version for a lost one");
        repair_both(&mut h, &mut d);
        assert_eq!(h.digest(), d.digest(), "the union converges");
        for rep in [&h, &d] {
            let mut live: Vec<&str> = rep.record("r").unwrap().vers.iter().map(|x| x.v.as_str()).collect();
            live.sort();
            assert_eq!(live, ["new", "old"], "no value is lost; the stale one is a sibling for the person to resolve");
            assert_eq!(rep.recompute_digest(), rep.digest_raw());
        }
    }

    #[test]
    fn restore_lost_brings_back_a_deleted_record() {
        let (mut h, mut d) = damaged_pair();
        h.delete("r").unwrap();
        h.put("s", "i", "other2", None).unwrap();
        lose_record(&h, &mut d, "r");
        assert!(d.record("r").unwrap().is_live() && !h.record("r").unwrap().is_live());
        repair_both(&mut h, &mut d);
        assert_eq!(h.digest(), d.digest());
        for rep in [&h, &d] {
            assert!(rep.record("r").unwrap().is_live(), "the deleted record is visible again; the person deletes it once more");
            assert_eq!(rep.recompute_digest(), rep.digest_raw());
        }
    }

    #[test]
    fn restore_lost_still_takes_back_a_version_lost_here() {
        // The repair this exists for: this copy covers a live version it lacks.
        let mut a = Replica::new("L", "a");
        let mut b = Replica::new("L", "b");
        a.put("t", "i", "mine", None).unwrap();
        a.put("u", "i", "x", None).unwrap();
        lose_record(&a, &mut b, "t");
        assert_eq!(a.vector(), b.vector());
        assert!(b.record("t").is_none());
        let l = a.listing().unwrap();
        assert_eq!(b.lost_wants(&l), vec![Dot::new("a", 1)]);
        let fetched: Vec<Record> = a.record("t").cloned().into_iter().collect();
        b.restore_lost(&l, &fetched).unwrap();
        assert_eq!(b.digest(), a.digest());
    }

    #[test]
    fn pruning_forces_full_reconcile_and_full_is_exact() {
        let mut a = Replica::new("L", "a");
        a.set_tomb_cap(1);
        let mut c = Replica::new("L", "c");
        a.put("x", "i", "1", None).unwrap();
        a.put("y", "i", "1", None).unwrap();
        c.apply_delta(&a.delta_for(c.vector()).unwrap()).unwrap();
        a.delete("x").unwrap();
        a.delete("y").unwrap(); // pushes x's tomb out
        assert_eq!(a.tomb_count(), 1);
        assert_eq!(a.horizon().get("a"), 3);
        assert_eq!(a.delta_for(c.vector()), Err(Error::NeedFull));
        let l = a.listing().unwrap();
        let wants = c.full_wants(&l);
        assert!(wants.is_empty());
        let fetched = a.fetch(&wants).unwrap();
        c.apply_full(&l, &fetched).unwrap();
        assert!(c.record("x").map(|r| !r.is_live()).unwrap_or(true), "deleted x must not survive");
        assert!(!c.record("y").unwrap().is_live());
        assert_eq!(c.vector(), a.vector());
        assert_eq!(c.digest(), a.digest());
        assert_eq!(c.horizon().get("a"), 3, "the receiver adopts the horizon");
    }

    #[test]
    fn rollback_detection_and_rotation() {
        let mut a = Replica::new("L", "a");
        let mut b = Replica::new("L", "b");
        a.put("x", "i", "1", None).unwrap();
        let backup = a.snapshot();
        a.put("y", "i", "2", None).unwrap();
        b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        let mut a = Replica::restore(&backup, DEFAULT_TOMB_CAP).unwrap();
        assert!(a.peer_saw_more(b.vector()));
        a.rotate("a2").unwrap();
        a.put("z", "i", "3", None).unwrap();
        a.apply_delta(&b.delta_for(a.vector()).unwrap()).unwrap();
        b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        assert_eq!(a.vector(), b.vector());
        assert_eq!(a.digest(), b.digest());
        assert!(a.record("y").unwrap().is_live(), "the lost write came back from the peer");
        // Without rotation, a delta that shows my own later dots blocks writing.
        let mut a = Replica::restore(&backup, DEFAULT_TOMB_CAP).unwrap();
        let ap = a.apply_delta(&b.delta_for(a.vector()).unwrap()).unwrap();
        assert!(ap.rotate);
        assert_eq!(a.put("w", "i", "4", None), Err(Error::NeedRotation));
    }

    #[test]
    fn same_dot_different_content_is_a_collision() {
        let mut a = Replica::new("L", "a");
        let mut b = Replica::new("L", "b");
        a.put("x", "i", "1", None).unwrap();
        let backup = a.snapshot();
        b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        a.put("x", "i", "2", None).unwrap();
        b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        // A restored copy writes a different a:2 into the same record.
        let mut a2 = Replica::restore(&backup, DEFAULT_TOMB_CAP).unwrap();
        a2.put("x", "i", "other", None).unwrap();
        assert_eq!(b.apply_delta(&a2.delta_for(&backup.v).unwrap()), Err(Error::Collision(Dot::new("a", 2))));
    }

    #[test]
    fn snapshot_roundtrip_verifies_digest() {
        let mut a = Replica::new("L", "a");
        a.put("x", "i", "1", None).unwrap();
        a.put("y", "f", "2", None).unwrap();
        a.delete("y").unwrap();
        let s = a.snapshot();
        let json = serde_json::to_string(&s).unwrap();
        let back: Snapshot = serde_json::from_str(&json).unwrap();
        let r = Replica::restore(&back, 10).unwrap();
        assert_eq!(r.digest(), a.digest());
        assert_eq!(r.tomb_count(), 1);
        assert_eq!(r.listing().unwrap(), a.listing().unwrap());
        let mut bad = back.clone();
        bad.records[0].vers[0].v = "tampered".into();
        assert!(matches!(Replica::restore(&bad, 10), Err(Error::Digest { .. })));
    }

    #[test]
    fn shared_snapshot_writes_the_same_bytes_and_stays_put() {
        let mut a = Replica::new("L", "a");
        let mut b = Replica::new("L", "b");
        a.put("x", "i", "1", Some("k")).unwrap_err();
        a.put("k", VAULT, "kv", None).unwrap();
        a.put("x", "i", "1", Some("k")).unwrap();
        a.put("y", "f", "2", None).unwrap();
        b.put("x", "i", "b1", None).unwrap();
        a.apply_delta(&b.delta_for(a.vector()).unwrap()).unwrap();
        a.delete("y").unwrap();
        a.set_tomb_cap(5);
        let shared = a.snapshot_shared();
        let json = serde_json::to_string(&a.snapshot()).unwrap();
        assert_eq!(serde_json::to_string(&shared).unwrap(), json);
        // Changes after it do not reach it (records are replaced, not edited).
        a.put("x", "i", "3", None).unwrap();
        a.delete("k").unwrap_err();
        a.set_tomb_cap(0);
        assert_eq!(serde_json::to_string(&shared).unwrap(), json);
        assert_ne!(serde_json::to_string(&a.snapshot()).unwrap(), json);
    }

    #[test]
    fn vault_records_are_write_once_and_keys_must_exist() {
        let mut a = Replica::new("L", "a");
        let put = |id: &str, kind: &str, k: Option<&str>| Op::Put { id: id.into(), kind: kind.into(), v: "s".into(), k: k.map(Into::into) };
        assert_eq!(a.commit(&[put("x", "i", Some("e1"))]), Err(Error::UnknownKey("e1".into())));
        a.commit(&[put("e1", VAULT, None), put("x", "i", Some("e1"))]).unwrap();
        assert_eq!(a.commit(&[put("e1", VAULT, None)]), Err(Error::Immutable("e1".into())));
        assert_eq!(a.commit(&[Op::Delete { id: "e1".into() }]), Err(Error::Immutable("e1".into())));
        assert_eq!(a.commit(&[put("e2", VAULT, None), put("e2", VAULT, None)]), Err(Error::Immutable("e2".into())));
        assert_eq!(a.counter(), 2, "refused commits change nothing");
        // A key written by a peer is known after its delta.
        let mut b = Replica::new("L", "b");
        b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        b.put("y", "i", "s", Some("e1")).unwrap();
    }

    #[test]
    fn durability_gate_hides_own_dots_until_marked() {
        let mut a = Replica::new("L", "a");
        let mut b = Replica::new("L", "b");
        a.set_gated(true);
        a.put("x", "i", "1", None).unwrap();
        assert!(!a.exposable());
        assert_eq!(a.delta_for(b.vector()), Err(Error::NotDurable));
        assert_eq!(a.listing(), Err(Error::NotDurable));
        assert_eq!(a.fetch(&[]), Err(Error::NotDurable));
        assert_eq!(a.exposed_digest(), None);
        assert_eq!(a.hello_vector(), VClock::new(), "no own dot advertised before it is durable");
        assert_eq!(a.rotate("a2"), Err(Error::NotDurable));
        a.mark_durable(1);
        assert!(a.exposable());
        assert_eq!(a.hello_vector().get("a"), 1);
        b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        // A second write, not yet durable, then a power cut: the restored
        // replica issues a:2 again, which nobody has seen, so no rotation.
        let disk = a.clone();
        a.put("y", "i", "2", None).unwrap();
        assert_eq!(a.hello_vector().get("a"), 1);
        b.put("z", "i", "3", None).unwrap();
        a.apply_delta(&b.delta_for(&a.hello_vector()).unwrap()).unwrap();
        assert!(a.delta_for(b.vector()).is_err(), "still nothing goes out");
        let mut a = disk;
        assert!(!a.peer_saw_more(&b.hello_vector()));
        a.put("w", "i", "other", None).unwrap();
        a.mark_durable(a.counter());
        b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        a.apply_delta(&b.delta_for(a.vector()).unwrap()).unwrap();
        assert_eq!((a.vector(), a.digest()), (b.vector(), b.digest()));
        // The mark never passes the counter, and is per device id.
        a.mark_durable(99);
        assert_eq!(a.durable(), a.counter());
        a.rotate("a2").unwrap();
        assert_eq!((a.durable(), a.counter()), (0, 0));
        // Ungated replicas expose everything at once.
        let mut c = Replica::new("L", "c");
        c.put("q", "i", "1", None).unwrap();
        assert!(c.exposable() && c.durable() == 1);
    }
}
