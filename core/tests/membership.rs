//! Membership simulation: the acceptance test of
//! 연결 끊기 (disconnecting devices) in the core.
//!
//! N devices (3–6, more through pairing) with real replicas edit one
//! library, pair new devices (with introductions), remove devices (with the
//! cascade, concurrently from one epoch, mutually), go offline across one or
//! several rotations, change the library password, and come back late. Each
//! decides with `member::decide`, as the apps do. At a contested epoch
//! (§13.6: the rekey that would win is in a mutual removal) a device on no
//! branch stops, without
//! replica sync there, until its user answers after a random delay; a device
//! on a branch stays, and its user sometimes confirms or switches. A removed
//! device also issues rekeys from the epoch of its removal or an older one
//! that list everyone, half of them removing the device that removed it (the
//! counter-removal), and hands them to whoever still meets it there. Rooms
//! are keyed by epoch: two devices talk in a room only if both hold its key;
//! replicas sync only between devices whose replica is in that room and that
//! know no rekey from it; devices that moved on linger in their old rooms for
//! a while and hand out rekey documents and admissions only. A removed
//! device keeps writing in its old room, forges versions under other
//! devices' dots, and meets followers there before they follow. A member that
//! followed sometimes forwards the replica it left behind into its new room
//! (a bug, an old backup), also one left on a sibling branch it moved away
//! from (G4): the epoch guard must refuse it whole, versions by
//! their label `(e, ef)` and tombs by the label of their replica id (removed devices
//! also delete in their old room; the issuer takes a tagged id when it issues). Every
//! device keeps the own-edit log of §13.4 (carry::edits_of on each commit,
//! compacted) and replays it when it follows, moves branch, is admitted or
//! re-paired; the issuer replays it into its own replica. The run counts
//! the scenario class of §13.4: own versions superseded by the removed
//! device, by the issuer and by another follower, and edits made on top of
//! a removed device's version.
//!
//! Model cryptography: keys are opaque tokens (`K<epoch id>`), a device can
//! open a seal iff it holds the token, wraps are entries of a lockbox only
//! their recipient can take, signatures are `sig:<seed>:<sha256(msg)>`. So
//! "the removed device cannot read" is checked structurally on its tokens.
//!
//! At every step: a device takes up a barred rekey only by its user's
//! answer (or pairing), never because of the documents (Lean `no_capture`).
//!
//! At the end of each seed, after quiescence, the remaining members are in the
//! last epochs of the branches (one, the main line's, unless an epoch is
//! contested): the same documents and the same answers lead to the same epoch
//! (`route_det`, `same_epoch`), and each epoch has one state (equal vectors,
//! digests, merged views). On each branch: nothing a device removed there can
//! open was sealed after its removal's cut; nothing it wrote after that cut
//! (versions or field stamps) is in a member's state; every edit of a member
//! is visible or superseded by a later stamp of the same field (excused: its
//! record was deleted by someone, or created by a device that is not on the
//! branch). Two devices that removed each other are on their own branches
//! unless their users switched, every rekey a removed device made is
//! barred, and no intent is left pending. What a removed device issues never
//! hands the win of an epoch to another rekey (`removed_cannot_switch`).
//!
//! Not held to one state, nor to keeping every edit: a branch whose users chose
//! a removed device's rekey, where it is a member and forges their dots. And
//! no device is left on a branch that lost without being told (`aside`):
//! one the winner neither knows nor removes is `waiting`, in the
//! room of the epoch the branches split too, until a member that connected it
//! admits it again or the user re-pairs it.
//!
//! A device is *stranded* when nobody holds the base of its epoch any more
//! it waits there until its user re-pairs it. Replicas frozen on
//! leaving (§13.4) close most of that; what stays is left out of the final
//! checks, and a stranded device must be one of these (`Stranded`), else the
//! seed fails:
//! - `attacker`: its epoch was opened by a removed device's rekey, and no
//!   honest device ever had that base whole;
//! - `untold`: its own documents keep it there while all documents put it
//!   elsewhere, and nothing an honest device can give it changes that (only
//!   removed devices hold what would); or the device that opened its epoch, or
//!   left it with the base, was removed before this one came for it, or left
//!   it by issuing a rekey, which freezes nothing;
//! - `reopened`: an honest device deleted its frozen replica of the epoch as
//!   closed off, and the fork was contested again afterwards (§13.4, "남는 틈");
//! - `expired`: an honest device deleted its frozen replica of the epoch at
//!   the limit of §13.4 (the linger window, or `FROZEN_MAX` of them).
//!
//! Their counts are printed, and bounded over the seeds 1..=300
//! (`STRANDED_MAX`). A stranded device is not settled while honest devices
//! hold documents for it that would move it: quiescence goes on until they
//! reach it in an old room, or its user, who finds nobody in its room,
//! re-pairs it (§13.5). So it is not left as stranded for the sim stopping early.
//!
//! `MSIM_SEEDS` (default 60), `MSIM_STEPS` (default 2500), `MSIM_SEED0`;
//! `MSIM_SHARD=i/n` runs every n-th of those seeds from the i-th (n processes
//! together run them all), `MSIM_SEED_LIST=3,17,42` runs just those seeds
//! (a failing seed: `MSIM_SEED_LIST=<seed>` or `MSIM_SEED0=<seed> MSIM_SEEDS=1`);
//! `MSIM_SALT=<byte>` (default 4) is the first byte of every model key: another
//! value changes every member id and card hash, so which of two concurrent rekeys
//! is the more senior, as another hash label would (a rule or a bound
//! that holds for one salt only is not held; try 5..=11 after a change).
//! `MSIM_PRINT=1` prints a per-seed fingerprint (to compare native and
//! wasm32-wasip1 runs), `MSIM_TRACE=1` logs membership events,
//! `MSIM_PRUNE=members|epoch` prunes the log by §13.4's rule or by age
//! after a follow instead of compacting only (both lose edits here),
//! `MSIM_NOATTACK=1` leaves out the rekeys of removed devices,
//! `MSIM_FORGE_STAMPS=1` lets the removed device also forge field stamps
//! under members' device ids (the documented residual: expect failures).
//! `MSIM_NOFREEZE=1` keeps no frozen replicas and `MSIM_FROZEN_BARRED=1`
//! drops them early (both expect stranded devices of no listed reason).

use gleanash_core::member::carry::{self, Ctx, Edit, Write};
use gleanash_core::member::keychain::{self, Bundle};
use gleanash_core::member::*;
use gleanash_core::merge::{self, FolderDoc, ItemDoc, MetaDoc, LIBRARY};
use gleanash_core::sha256::{b64d, b64e, hex, sha256};
use gleanash_core::{epoch_device_id, Clock, Delta, Dot, Error, Hlc, Op, Record, Replica, VClock, Version, DEFAULT_TOMB_CAP, MEMBER};
use std::collections::{BTreeMap, BTreeSet};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
    fn pick<T: Clone>(&mut self, v: &[T]) -> Option<T> {
        (!v.is_empty()).then(|| v[self.below(v.len())].clone())
    }
}

// ---------------------------------------------------------------- model crypto

/// `MSIM_SALT` (default 4): the first byte of every model key. Member ids and
/// card hashes are hashes of the keys, so another salt orders the same
/// scenario's concurrent rekeys differently, as another hash label would.
fn salt() -> u8 {
    static SALT: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *SALT.get_or_init(|| std::env::var("MSIM_SALT").ok().and_then(|s| s.parse().ok()).unwrap_or(4))
}

fn key(seed: u8, rk: bool) -> String {
    // Model keys of the real sizes: an ML-DSA-87 signing key (2592 bytes) or
    // an ML-KEM-1024 recipient key (1568 bytes), byte 1 = the seed, byte 0 the
    // salt (it changes every member id and card hash, so the seniority of issuers).
    let mut b = vec![salt(), seed];
    b.resize(if rk { 1568 } else { 2592 }, seed);
    b64e(&b)
}
fn sign(seed: u8, msg: &str) -> String {
    format!("sig:{seed}:{}", hex(&sha256(msg.as_bytes())))
}
fn seed_of(k: &str) -> u8 {
    b64d(k).map(|b| b[1]).unwrap_or(0)
}
fn verify(checks: &[SigCheck]) -> BTreeSet<SigCheck> {
    checks.iter().filter(|c| c.sig == sign(seed_of(&c.key), &c.msg)).cloned().collect()
}
fn tok(e: &EpochId) -> String {
    format!("K{}", e.id)
}
fn seal(nonce: &mut u64, token: &str, plain: &str) -> String {
    *nonce += 1;
    format!("{:x}|{token}|{plain}", nonce)
}
fn open_with(keys: &BTreeSet<String>, x: &Version) -> Option<String> {
    let mut it = x.v.splitn(3, '|');
    let (_, t, p) = (it.next()?, it.next()?, it.next()?);
    keys.contains(t).then(|| p.to_string())
}
fn token_of(x: &Version) -> String {
    x.v.splitn(3, '|').nth(1).unwrap_or("").to_string()
}

const LINGER: u64 = 700;

/// A replica id: device name, replica number (in letters: the apps' ids
/// never contain `0`), tagged with its epoch (core `epoch_device_id`).
fn rid_of(name: &str, nrep: u32, epoch: &EpochId) -> String {
    let mut s = format!("{name}r");
    let mut k = nrep;
    loop {
        s.push((b'a' + (k % 26) as u8) as char);
        k /= 26;
        if k == 0 {
            break;
        }
    }
    epoch_device_id(&s, epoch.n, &epoch.fp())
}

/// The merged plaintext of a live record (None if a version cannot be opened).
fn merged_plain(r: &Record, keys: &BTreeSet<String>) -> Option<String> {
    let mut open = |_: &Record, x: &Version| open_with(keys, x);
    match r.kind.as_str() {
        "i" => merge::merge_item(&merge::decode::<ItemDoc>(r, &mut open)?).and_then(|d| serde_json::to_string(&d).ok()),
        "f" => merge::merge_folder(&merge::decode::<FolderDoc>(r, &mut open)?).and_then(|d| serde_json::to_string(&d).ok()),
        "v" | "m" => r.vers.first().and_then(|x| open_with(keys, x)),
        _ => merge::merge_meta(&merge::decode::<MetaDoc>(r, &mut open)?).and_then(|d| serde_json::to_string(&d.0).ok()),
    }
}
const TAGS: [&str; 5] = ["cat", "dog", "sky", "red", "old"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    Active,
    Waiting,
    Removed,
    /// At a contested epoch, on none of its branches, not yet answered.
    Contested,
}

struct Dev {
    seed: u8,
    id: MemberId,
    chain: Chain,
    name: String,
    nrep: u32,
    rep: Replica,
    at: EpochId,
    base_cut: VClock,
    clock: Clock,
    mine: BTreeMap<String, u64>,
    keys: BTreeSet<String>,
    docs: BTreeMap<String, Rekey>,
    admits: BTreeMap<(String, String), Admit>,
    tree: Tree,
    dirty: bool,
    /// The own-edit log (§13.4) and the entries still to replay after a follow.
    log: Vec<Edit>,
    log_at: Vec<u64>,
    /// When I entered my current epoch, and when I last met a peer in it.
    entered_at: u64,
    last_peer: u64,
    todo: Vec<Edit>,
    intents: Vec<BTreeSet<MemberId>>,
    status: St,
    hostile: bool,
    absent_until: u64,
    linger: Vec<(EpochId, u64)>,
    to_admit: Vec<Chain>,
    /// Devices this one connected, admitted again where a move to another
    /// branch leaves them unknown (the apps' `connected`).
    connected: Vec<Chain>,
    /// Epochs this device was paired or admitted into.
    entries: BTreeSet<EpochId>,
    /// The replica this device left behind when it last followed (kept to
    /// model a member that forwards old-room data into its new room).
    old_rep: Option<(EpochId, Replica)>,
    /// The user's answers at contested epochs (§13.6).
    stay: Answers,
    /// A re-pairing decides from here once, not from `at` (`repaired`).
    from: Option<EpochId>,
    /// Epochs where the device left a branch without answering there: a
    /// winning rekey moved it, or it was re-paired.
    moved_off: BTreeSet<String>,
    /// Every replica it left, by epoch id, with its base cut (a removed device
    /// issues from them).
    past: BTreeMap<String, (Replica, VClock)>,
    /// Replicas frozen in epochs left (§13.4), until a step.
    frozen: BTreeMap<EpochId, (Replica, u64)>,
    /// Of those, the epochs whose room it serves them in.
    serving: BTreeSet<EpochId>,
    /// Rooms a removed device sits in to hand out the rekeys it made there.
    lurk: BTreeSet<EpochId>,
    attacks: u32,
}

/// Why a device is left with an epoch whose base nobody holds (see the module
/// documentation); any other stranded device fails its seed.
#[derive(Clone, Copy, Debug)]
enum Stranded {
    Attacker,
    Untold,
    Reopened,
    Expired,
}

/// Upper bounds of the stranded devices over the seeds 1..=300 at the default
/// steps, in the order of `Stranded`: with the attacks, and with
/// `MSIM_NOATTACK`. Split by quarter (`MSIM_SHARD=i/4`, the seeds with
/// `(seed - 1) % 4 == i - 1`) so that a sharded run is held as tightly as one
/// process; a run is bounded by the sum over the quarters it has seeds of.
/// Raise one only after seeing why the new device is stranded.
///
/// The counts of one hash are a draw: member ids and card hashes fix who is
/// the more senior of two concurrent issuers, so the same label change moved
/// them by a factor of three either way. The attack table is held
/// over eight salts (`MSIM_SALT` 4..=11, the default 4 among them), as the
/// largest count seen in each quarter plus a quarter more; a regression that
/// strands many more devices still fails, one that strands a few more does not.
const STRANDED_MAX: [[[u64; 4]; 4]; 2] = [
    [[13, 2, 1, 2], [22, 2, 1, 1], [17, 3, 3, 4], [11, 1, 1, 5]],
    [[0, 0, 0, 0], [0, 0, 1, 0], [0, 0, 0, 0], [0, 0, 0, 0]],
];

#[derive(Default, Debug)]
struct Stats {
    writes: u64,
    rekeys: u64,
    concurrent: u64,
    mutual: u64,
    cascades: u64,
    follows: u64,
    moves: u64,
    multi_hops: u64,
    replays: u64,
    replay_deletes: u64,
    pending_replays: u64,
    pairings: u64,
    repairs: u64,
    admits: u64,
    forged: u64,
    hostile_writes: u64,
    guard_drops: u64,
    collisions: u64,
    old_room_contacts: u64,
    forwards: u64,
    /// Forwards of a replica left on another branch (G4), and how many were refused.
    forwards_sibling: u64,
    sibling_refused: u64,
    hostile_deletes: u64,
    tomb_drops: u64,
    doc_gossip: u64,
    password_changes: u64,
    password_resets: u64,
    intents_reissued: u64,
    intents_void: u64,
    rotations: u64,
    pruned: u64,
    sup_removed: u64,
    sup_issuer: u64,
    sup_follower: u64,
    on_top_of_removed: u64,
    contests: u64,
    answers: u64,
    switches: u64,
    attacks: u64,
    counter_attacks: u64,
    /// Epochs where a new rekey was checked against `removed_cannot_switch`.
    switch_checks: u64,
    /// Follows onto a rekey a removed device made (before knowing its removal,
    /// or by the user's choice).
    captured: u64,
    /// Seeds that end on more than one branch.
    split: u64,
    /// Devices left at the end in an epoch whose base nobody holds any more,
    /// by why (`Stranded`).
    stranded_attacker: u64,
    stranded_untold: u64,
    stranded_reopened: u64,
    stranded_expired: u64,
    /// Devices left at the end on a branch that lost, without being told
    /// (none are expected).
    aside: u64,
    /// Devices a member admitted again after a move, and re-pairings by the
    /// user of a device waiting because its branch lost.
    readmits: u64,
    lost_repairs: u64,
    /// Replicas frozen, taken back, and sent to a follower from a frozen one.
    froze: u64,
    thawed: u64,
    handed: u64,
}

struct World {
    seed: u64,
    rng: Rng,
    step: u64,
    nonce: u64,
    lib: String,
    devs: Vec<Dev>,
    next_id: u64,
    lockbox: Vec<(MemberId, Vec<String>)>,
    pw: u32,
    all_docs: BTreeMap<String, Rekey>,
    all_admits: Vec<Admit>,
    /// (device, record, field key, stamp, step) of honest edits.
    edits: Vec<(usize, String, String, String, u64)>,
    /// Who created each record.
    creator: BTreeMap<String, usize>,
    /// Steps at which a record was deleted (by a device not hostile then).
    deleted: BTreeMap<String, BTreeSet<u64>>,
    /// Every version written: (device, dot, sealed text, stamps it created, hostile).
    written: Vec<(usize, Dot, String, Vec<String>, bool, EpochId)>,
    /// Epochs a hostile device lives in (forged dots make equal vectors with
    /// different digests possible there: the real engine reports Diverged).
    tainted: BTreeSet<EpochId>,
    /// Concurrent removals of each other: issuers, epoch, the two rekeys.
    mutual: Vec<(MemberId, MemberId, EpochId, String, String)>,
    /// The rekeys removed devices made, by id, with who made them.
    attack_docs: BTreeMap<String, usize>,
    /// Late in quiescence: every device visits all its old rooms again.
    reunion: bool,
    /// Marker values hostile devices wrote, by writer.
    markers: BTreeMap<String, usize>,
    /// When each rekey was issued.
    issued_at: BTreeMap<String, u64>,
    /// Every field stamp in the issuer's replica when it issued, by rekey id.
    base_stamps: BTreeMap<String, BTreeSet<String>>,
    forge_stamps: bool,
    /// Deletes a removed device made in its old room: (device, tomb dot).
    hostile_tombs: Vec<(usize, Dot, String, u64)>,
    /// Epochs whose base some honest device had whole.
    honest_base: BTreeSet<EpochId>,
    /// Epochs whose frozen replica an honest device deleted: as closed off,
    /// and at the limit of §13.4.
    dropped_closed: BTreeSet<EpochId>,
    dropped_old: BTreeSet<EpochId>,
    stats: Stats,
}

macro_rules! fail {
    ($w:expr, $($t:tt)*) => { panic!("seed {} step {}: {}", $w.seed, $w.step, format!($($t)*)) };
}

fn trace() -> bool {
    std::env::var("MSIM_TRACE").is_ok()
}

impl World {
    fn new(seed: u64) -> World {
        let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 0x5eed);
        let bound = rng.chance(0.5);
        let lib = if bound { bound_lib_id(&key(1, false)).unwrap() } else { "legacylib0001".to_string() };
        let mut w = World {
            seed,
            rng,
            step: 0,
            nonce: 0,
            lib,
            devs: vec![],
            next_id: 0,
            lockbox: vec![],
            pw: 0,
            all_docs: BTreeMap::new(),
            all_admits: vec![],
            edits: vec![],
            deleted: BTreeMap::new(),
            creator: BTreeMap::new(),
            written: vec![],
            tainted: BTreeSet::new(),
            mutual: vec![],
            attack_docs: BTreeMap::new(),
            reunion: false,
            markers: BTreeMap::new(),
            base_stamps: BTreeMap::new(),
            issued_at: BTreeMap::new(),
            forge_stamps: std::env::var("MSIM_FORGE_STAMPS").is_ok(),
            hostile_tombs: vec![],
            honest_base: BTreeSet::new(),
            dropped_closed: BTreeSet::new(),
            dropped_old: BTreeSet::new(),
            stats: Stats::default(),
        };
        // The root creates the library; the others are paired in a chain or by the root.
        let g = EpochId::genesis();
        let root = w.card(1, None, &g, 1);
        w.add_dev(1, vec![root], g.clone());
        let lib_doc = {
            let d = &mut w.devs[0];
            let mut m = MetaDoc::default();
            m.set("name", "Library".into(), &mut d.clock, 1);
            m.set("keys", serde_json::to_value(Bundle { salt: "s".into(), iter: 1, wrapped_dk: "RING|pw0|K".into(), ..Default::default() }).unwrap(), &mut d.clock, 1);
            m
        };
        w.commit_meta(0, LIBRARY, "n", &lib_doc);
        let rc = w.devs[0].chain.clone();
        w.write_member_record(0, &rc);
        w.write_device_record(0);
        let n = 3 + (seed % 4) as usize;
        for _ in 1..n {
            let by = w.rng.below(w.devs.len());
            w.pair(by);
        }
        w
    }

    fn now(&self) -> u64 {
        1_700_000_000_000 + self.step * 997
    }

    fn card(&self, seed: u8, by: Option<usize>, epoch: &EpochId, at: u64) -> Card {
        let (s, e) = (key(seed, false), key(seed, true));
        let me = member_id(&s).unwrap();
        let (by_id, by_seed) = match by {
            Some(i) => (self.devs[i].id.clone(), self.devs[i].seed),
            None => (me, seed),
        };
        let msg = cert_input(&self.lib, &s, &e, &by_id, epoch, at);
        Card { sign: s, rk: e, cert: Cert { by: by_id, epoch: epoch.clone(), at, sig: sign(by_seed, &msg) } }
    }

    fn add_dev(&mut self, seed: u8, chain: Chain, at: EpochId) -> usize {
        let i = self.devs.len();
        let name = format!("d{}", (b'a' + i as u8) as char);
        let rid = rid_of(&name, 0, &at);
        let id = chain.last().unwrap().id();
        let mut rep = Replica::new(self.lib.clone(), rid.clone());
        rep.set_epoch(at.n, BTreeMap::new(), BTreeMap::new());
        self.devs.push(Dev {
            seed,
            id,
            chain,
            name,
            nrep: 0,
            rep,
            at: at.clone(),
            base_cut: VClock::new(),
            clock: Clock::new(rid.clone()),
            mine: [(rid, 0)].into_iter().collect(),
            keys: ["K".to_string()].into_iter().collect(),
            docs: BTreeMap::new(),
            admits: BTreeMap::new(),
            tree: Tree::build(&self.lib, &[], &[], &BTreeSet::new()),
            dirty: true,
            log: vec![],
            log_at: vec![],
            entered_at: 0,
            last_peer: 0,
            todo: vec![],
            intents: vec![],
            status: St::Active,
            hostile: false,
            absent_until: 0,
            linger: vec![],
            to_admit: vec![],
            connected: vec![],
            entries: [at.clone()].into_iter().collect(),
            old_rep: None,
            stay: Answers::new(),
            from: None,
            moved_off: BTreeSet::new(),
            past: BTreeMap::new(),
            frozen: BTreeMap::new(),
            serving: BTreeSet::new(),
            lurk: BTreeSet::new(),
            attacks: 0,
        });
        i
    }

    fn rebuild(&mut self, i: usize) {
        let d = &mut self.devs[i];
        if d.dirty {
            let docs: Vec<Rekey> = d.docs.values().cloned().collect();
            let admits: Vec<Admit> = d.admits.values().cloned().collect();
            let ok = verify(&Tree::checks(&docs, &admits));
            d.tree = Tree::build(&self.lib, &docs, &admits, &ok);
            d.dirty = false;
        }
    }

    fn global_tree(&self) -> Tree {
        let docs: Vec<Rekey> = self.all_docs.values().cloned().collect();
        let ok = verify(&Tree::checks(&docs, &self.all_admits));
        Tree::build(&self.lib, &docs, &self.all_admits, &ok)
    }

    // ---------------------------------------------------------------- writes

    fn commit(&mut self, i: usize, ops: Vec<Op>, stamps: Vec<Vec<String>>, hostile: bool) -> Vec<Option<Dot>> {
        if ops.is_empty() {
            return vec![];
        }
        if self.devs[i].rep.needs_rotation() {
            self.rotate(i);
        }
        if let Ok(w) = std::env::var("MSIM_WATCH") {
            for op in &ops {
                match op {
                    Op::Put { id, v, .. } if *id == w => eprintln!("  [watch] step {} dev {i} ({}, {:?}) put {}", self.step, self.devs[i].rep.device(), self.devs[i].at.id.get(..6), v.splitn(3, '|').nth(2).unwrap_or("")),
                    Op::Delete { id } if *id == w => eprintln!("  [watch] step {} dev {i} delete", self.step),
                    _ => {}
                }
            }
        }
        // What each op was built on: the merged plaintext (puts) or the versions (deletes).
        let befores: Vec<(Option<String>, Vec<Dot>)> = ops
            .iter()
            .map(|op| {
                let id = match op {
                    Op::Put { id, .. } | Op::Delete { id } => id,
                };
                let d = &self.devs[i];
                let r = d.rep.record(id).filter(|r| r.is_live());
                let dots = r.map(|r| r.vers.iter().map(|x| x.dot.clone()).collect()).unwrap_or_default();
                (r.and_then(|r| merged_plain(r, &d.keys)), dots)
            })
            .collect();
        let known = self.devs[i].rep.vector().clone();
        let dots = match self.devs[i].rep.commit(&ops) {
            Ok(d) => d,
            Err(e) => fail!(self, "commit on {i}: {e:?}"),
        };
        let d = &mut self.devs[i];
        let dev = d.rep.device().to_string();
        d.mine.insert(dev, d.rep.counter());
        for (((op, dot), st), (before, seen)) in ops.iter().zip(&dots).zip(stamps.into_iter().chain(std::iter::repeat(vec![]))).zip(befores) {
            match (op, dot) {
                (Op::Put { id, kind, v, .. }, Some(dot)) if !hostile => {
                    // An edit on top of a version by a device that is (to be) removed.
                    if seen.iter().any(|x| self.devs.iter().any(|o| o.hostile && o.mine.contains_key(&x.dev))) {
                        self.stats.on_top_of_removed += 1;
                    }
                    let after = v.splitn(3, '|').nth(2).unwrap_or("");
                    let es = carry::edits_of(id, kind, dot, before.as_deref(), after);
                    let st = self.step;
                    self.devs[i].log_at.extend(es.iter().map(|_| st));
                    self.devs[i].log.extend(es);
                }
                (Op::Delete { id }, Some(dot)) if !hostile => {
                    let knd = self.devs[i].rep.record(id).map(|r| r.kind.clone()).unwrap_or_default();
                    self.devs[i].log.push(carry::delete_edit(id, &knd, dot, &seen, &known));
                    let st = self.step;
                    self.devs[i].log_at.push(st);
                }
                _ => {}
            }
            if let (Op::Put { v, .. }, Some(dot)) = (op, dot) {
                self.written.push((i, dot.clone(), v.clone(), st, hostile, self.devs[i].at.clone()));
            }
            self.stats.writes += 1;
        }
        dots
    }

    fn rotate(&mut self, i: usize) {
        let d = &mut self.devs[i];
        d.nrep += 1;
        let id = rid_of(&d.name, d.nrep, &d.at);
        d.rep.rotate(id.clone()).unwrap();
        d.clock.set_device(id.clone());
        d.mine.insert(id, 0);
        self.stats.rotations += 1;
        self.write_device_record(i);
    }

    fn tok_at(&self, i: usize) -> String {
        tok(&self.devs[i].at)
    }

    fn opener(keys: &BTreeSet<String>) -> impl FnMut(&Record, &Version) -> Option<String> + '_ {
        move |_, x| open_with(keys, x)
    }

    fn meta(&self, i: usize, id: &str) -> MetaDoc {
        let d = &self.devs[i];
        d.rep.record(id).filter(|r| r.is_live()).and_then(|r| merge::decode::<MetaDoc>(r, &mut Self::opener(&d.keys))).and_then(|s| merge::merge_meta(&s)).map(|m| m.0).unwrap_or_default()
    }

    fn commit_meta(&mut self, i: usize, id: &str, kind: &str, m: &MetaDoc) {
        let t = self.tok_at(i);
        let v = seal(&mut self.nonce, &t, &serde_json::to_string(m).unwrap());
        self.commit(i, vec![Op::Put { id: id.into(), kind: kind.into(), v, k: None }], vec![], false);
    }

    /// The device record of my current replica id, with my member id signed.
    fn write_device_record(&mut self, i: usize) {
        let (dev, member, seed) = (self.devs[i].rep.device().to_string(), self.devs[i].id.clone(), self.devs[i].seed);
        let mut m = self.meta(i, &dev);
        let now = self.now();
        let d = &mut self.devs[i];
        m.set("member", member.clone().into(), &mut d.clock, now);
        m.set("msig", sign(seed, &device_input(&self.lib, &dev, &member)).into(), &mut d.clock, now);
        self.commit_meta(i, &dev, "d", &m);
    }

    fn item(&self, i: usize, id: &str) -> Option<ItemDoc> {
        let d = &self.devs[i];
        let r = d.rep.record(id).filter(|r| r.is_live() && r.kind == "i")?;
        merge::decode::<ItemDoc>(r, &mut Self::opener(&d.keys)).and_then(|s| merge::merge_item(&s))
    }
    fn folder(&self, i: usize, id: &str) -> Option<FolderDoc> {
        let d = &self.devs[i];
        let r = d.rep.record(id).filter(|r| r.is_live() && r.kind == "f")?;
        merge::decode::<FolderDoc>(r, &mut Self::opener(&d.keys)).and_then(|s| merge::merge_folder(&s))
    }
    fn live(&self, i: usize, kind: &str) -> Vec<String> {
        self.devs[i].rep.records().filter(|r| r.kind == kind && r.is_live()).map(|r| r.id.clone()).collect()
    }

    fn log(&mut self, i: usize, rec: &str, field: &str, stamp: &str) {
        if !self.devs[i].hostile {
            self.edits.push((i, rec.into(), field.into(), stamp.into(), self.step));
        }
    }

    fn user_op(&mut self, i: usize) {
        if self.devs[i].hostile {
            return self.hostile_op(i);
        }
        let now = self.now();
        let items = self.live(i, "i");
        let folders = self.live(i, "f");
        let t = self.tok_at(i);
        match self.rng.below(100) {
            0..=19 => {
                self.next_id += 1;
                let id = format!("i{}", self.next_id);
                let file = merge::FileInfo { ext: "jpg".into(), fk: format!("fk-{id}"), added: now as i64, ..Default::default() };
                let c = &mut self.devs[i].clock;
                let mut doc = ItemDoc::new(&format!("pic {}", self.next_id), file, c, now);
                if self.rng.chance(0.5) {
                    let tg = TAGS[self.rng.below(TAGS.len())];
                    doc.add_tag(tg, &mut self.devs[i].clock, now);
                }
                if let Some(f) = self.rng.pick(&folders).filter(|_| self.rng.chance(0.4)) {
                    doc.add_folder(&f, &mut self.devs[i].clock, now);
                }
                let mut st = vec![];
                for (k, s) in doc.h.clone() {
                    self.log(i, &id, &k, &s);
                    st.push(s);
                }
                for (k, a) in doc.tags.clone() {
                    self.log(i, &id, &format!("tag:{k}"), &a.0);
                    st.push(a.0);
                }
                self.creator.insert(id.clone(), i);
                let v = seal(&mut self.nonce, &t, &serde_json::to_string(&doc).unwrap());
                self.commit(i, vec![Op::Put { id, kind: "i".into(), v, k: None }], vec![st], false);
            }
            20..=69 => {
                let Some(id) = self.rng.pick(&items) else { return };
                let Some(mut doc) = self.item(i, &id) else { return };
                let c = &mut self.devs[i].clock;
                let field = match self.rng.below(7) {
                    0 => {
                        doc.set_name(&format!("n{}", self.rng.below(1000)), c, now);
                        "name".to_string()
                    }
                    1 => {
                        doc.set_star(self.rng.below(6) as u8, c, now);
                        "star".into()
                    }
                    2 => {
                        doc.set_annotation(&format!("note {}", self.rng.below(100)), c, now);
                        "annotation".into()
                    }
                    3 => {
                        doc.set_trashed(doc.deleted == 0, c, now);
                        "deleted".into()
                    }
                    4 => {
                        let tg = TAGS[self.rng.below(TAGS.len())];
                        doc.add_tag(tg, c, now);
                        format!("tag:{tg}")
                    }
                    5 => {
                        let Some(tg) = self.rng.pick(&doc.tag_list()) else { return };
                        doc.remove_tag(&tg, &mut self.devs[i].clock, now);
                        format!("tag:{tg}")
                    }
                    _ => {
                        let Some(f) = self.rng.pick(&folders) else { return };
                        doc.add_folder(&f, c, now);
                        format!("folder:{f}")
                    }
                };
                let s = doc.max_stamp().to_string();
                self.log(i, &id, &field, &s);
                let v = seal(&mut self.nonce, &t, &serde_json::to_string(&doc).unwrap());
                self.commit(i, vec![Op::Put { id, kind: "i".into(), v, k: None }], vec![vec![s]], false);
            }
            70..=77 => {
                let Some(id) = self.rng.pick(&items) else { return };
                let st = self.step;
                self.deleted.entry(id.clone()).or_default().insert(st);
                self.commit(i, vec![Op::Delete { id }], vec![], false);
            }
            78..=84 => {
                self.next_id += 1;
                let id = format!("f{}", self.next_id);
                self.creator.insert(id.clone(), i);
                let f = FolderDoc::new(&id, None, &mut self.devs[i].clock, now);
                for (k, s) in f.h.clone() {
                    self.log(i, &id, &format!("f.{k}"), &s);
                }
                let v = seal(&mut self.nonce, &t, &serde_json::to_string(&f).unwrap());
                self.commit(i, vec![Op::Put { id, kind: "f".into(), v, k: None }], vec![], false);
            }
            85..=91 => {
                let Some(id) = self.rng.pick(&folders) else { return };
                let Some(mut f) = self.folder(i, &id) else { return };
                f.set_name(&format!("folder {}", self.rng.below(100)), &mut self.devs[i].clock, now);
                let s = f.max_stamp().to_string();
                self.log(i, &id, "f.name", &s);
                let v = seal(&mut self.nonce, &t, &serde_json::to_string(&f).unwrap());
                self.commit(i, vec![Op::Put { id, kind: "f".into(), v, k: None }], vec![vec![s]], false);
            }
            92..=97 => {
                let mut m = self.meta(i, LIBRARY);
                m.set("name", format!("Library {}", self.rng.below(50)).into(), &mut self.devs[i].clock, now);
                let s = m.h["name"].clone();
                self.log(i, LIBRARY, "m.name", &s);
                self.commit_meta(i, LIBRARY, "n", &m);
            }
            _ => self.change_password(i),
        }
    }

    /// Password change (chain collapse): wrap the ring of the current epoch.
    fn change_password(&mut self, i: usize) {
        if self.devs[i].status != St::Active || !self.settled(i) {
            return;
        }
        self.rebuild(i);
        self.pw += 1;
        let at = self.devs[i].at.clone();
        let path = self.devs[i].tree.path_to(&at);
        let ring: Vec<String> = path.iter().map(tok).collect();
        let b = Bundle { e: at.n, eid: at.id.clone(), salt: "s".into(), iter: 1, wrapped_dk: format!("RING|pw{}|{}", self.pw, ring.join(",")), ..Default::default() };
        let mut m = self.meta(i, LIBRARY);
        let now = self.now();
        m.set("keys", serde_json::to_value(b).unwrap(), &mut self.devs[i].clock, now);
        self.commit_meta(i, LIBRARY, "n", &m);
        self.stats.password_changes += 1;
    }

    /// The removed device keeps writing in its old room, with markers, and
    /// forges versions under other devices' dots.
    fn hostile_op(&mut self, i: usize) {
        if self.rng.chance(0.04) && std::env::var("MSIM_NOATTACK").is_err() {
            return self.attack(i);
        }
        let now = self.now();
        let items = self.live(i, "i");
        let t = self.tok_at(i);
        let Some(id) = self.rng.pick(&items) else { return };
        if self.rng.chance(0.2) {
            // A delete in the old room (its tomb must never reach the new epoch).
            if let Some(Some(dot)) = self.commit(i, vec![Op::Delete { id: id.clone() }], vec![], true).pop() {
                if trace() {
                    eprintln!("step {} hostile dev {i} deletes, tomb {dot}", self.step);
                }
                let st = self.step;
                self.hostile_tombs.push((i, dot, id, st));
                self.stats.hostile_deletes += 1;
            }
            return;
        }
        let Some(mut doc) = self.item(i, &id) else { return };
        self.next_id += 1;
        let mark = format!("X!{}", self.next_id);
        self.markers.insert(mark.clone(), i);
        if self.rng.chance(0.5) {
            doc.set_name(&mark, &mut self.devs[i].clock, now);
        } else {
            doc.add_tag(&mark, &mut self.devs[i].clock, now);
        }
        let mut stamp = doc.max_stamp().to_string();
        let others: Vec<String> = self.devs[i].rep.vector().iter().map(|(k, _)| k.clone()).filter(|k| !self.devs[i].mine.contains_key(k)).collect();
        if self.forge_stamps {
            if let Some(o) = self.rng.pick(&others) {
                // Re-stamp the marker under a member's device id.
                let h = Hlc::parse(&stamp).unwrap();
                let forged = Hlc { dev: o, ..h }.to_string();
                for s in doc.h.values_mut().chain(doc.tags.values_mut().map(|a| &mut a.0)) {
                    if *s == stamp {
                        *s = forged.clone();
                    }
                }
                stamp = forged;
            }
        }
        let v = seal(&mut self.nonce, &t, &serde_json::to_string(&doc).unwrap());
        self.stats.hostile_writes += 1;
        match self.rng.pick(&others).filter(|_| self.rng.chance(0.6)) {
            Some(o) => {
                // A version under someone else's dot, added as a sibling.
                let rep = &mut self.devs[i].rep;
                let n = rep.vector().get(&o) + 1 + self.rng.below(2) as u64;
                let dot = Dot::new(o.clone(), n);
                let r = rep.record(&id).unwrap().clone();
                let mut vers = r.vers.clone();
                vers.push(Version { dot: dot.clone(), v: v.clone(), k: None, e: rep.epoch(), ef: rep.fp_of(rep.epoch()).to_string() });
                let mut vs = rep.vector().clone();
                vs.raise(&o, n);
                let d = Delta { for_v: rep.vector().clone(), vs, records: vec![Record { id, kind: "i".into(), vers, tombs: r.tombs.clone() }] };
                if rep.apply_delta(&d).is_ok() {
                    let at = self.devs[i].at.clone();
                    self.written.push((i, dot, v, vec![stamp], true, at));
                    self.stats.forged += 1;
                }
            }
            None => {
                self.commit(i, vec![Op::Put { id, kind: "i".into(), v, k: None }], vec![vec![stamp]], true);
            }
        }
    }

    // ---------------------------------------------------------------- membership

    fn settled(&self, i: usize) -> bool {
        let d = &self.devs[i];
        // Entries left wait for their record: not here yet, or deleted in this
        // epoch (a concurrent edit may bring it back; carry::replay, Q5).
        d.rep.vector().dominates(&d.base_cut) && d.todo.iter().all(|e| d.rep.record(&e.id).is_none_or(|r| !r.is_live()))
    }

    fn chains_in(&self, i: usize) -> Vec<Chain> {
        let d = &self.devs[i];
        d.rep.records().filter(|r| r.kind == MEMBER).flat_map(|r| r.vers.iter()).filter_map(|x| open_with(&d.keys, x)).filter_map(|p| serde_json::from_str(&p).ok()).collect()
    }

    fn members(&mut self, i: usize) -> BTreeMap<MemberId, Chain> {
        self.rebuild(i);
        let chains = self.chains_in(i);
        let d = &self.devs[i];
        let ok = verify(&chains.iter().flat_map(|c| chain_checks(&self.lib, c)).collect::<Vec<_>>());
        d.tree.members_of(&d.at, &chains, &ok)
    }

    fn write_member_record(&mut self, i: usize, chain: &Chain) {
        let t = self.tok_at(i);
        let rid = format!("m{}", &hex(&sha256(chain.last().unwrap().cert.sig.as_bytes()))[..20]);
        if self.devs[i].rep.record(&rid).is_some() {
            return;
        }
        let v = seal(&mut self.nonce, &t, &serde_json::to_string(chain).unwrap());
        self.commit(i, vec![Op::Put { id: rid, kind: MEMBER.into(), v, k: None }], vec![], false);
    }

    /// Issue a rekey from my epoch removing `targets` (now: they must be members).
    fn issue(&mut self, i: usize, targets: &BTreeSet<MemberId>) -> Option<Rekey> {
        let members = self.members(i);
        let left = intent_left(targets, &members);
        if left.is_empty() || left.contains(&self.devs[i].id) {
            return None;
        }
        Some(self.issue_with(i, &members, &left))
    }

    /// A removed device pulls back (§13.6): from the epoch of a removal of it,
    /// or an older one it lived in, a rekey listing everyone it knows there;
    /// or that and removing the device that removed it.
    fn attack(&mut self, x: usize) {
        if self.devs[x].attacks >= 2 {
            return;
        }
        let me = self.devs[x].id.clone();
        let removals: Vec<Rekey> = self.all_docs.iter().filter(|(k, d)| d.removed.contains(&me) && !self.attack_docs.contains_key(*k)).map(|(_, d)| d.clone()).collect();
        let Some(removal) = self.rng.pick(&removals) else { return };
        let t = self.global_tree();
        let d = &self.devs[x];
        let from: Vec<EpochId> = t.path_to(&removal.from).into_iter().filter(|e| (*e == d.at || d.past.contains_key(&e.id)) && (e.n == 0 || t.is_member(e, &me))).collect();
        let Some(e) = self.rng.pick(&from) else { return };
        if e != self.devs[x].at {
            let d = &mut self.devs[x];
            let (rep, cut) = d.past[&e.id].clone();
            let left = std::mem::replace(&mut d.rep, rep);
            let left_cut = std::mem::replace(&mut d.base_cut, cut);
            d.past.insert(d.at.id.clone(), (left, left_cut));
            d.at = e.clone();
        }
        let members = self.members(x);
        if !members.contains_key(&me) {
            fail!(self, "removed device {x} is no member of epoch {e:?} it lived in");
        }
        let counter = removal.issuer != me && self.rng.chance(0.5);
        let left: BTreeSet<MemberId> = counter.then(|| removal.issuer.clone()).into_iter().collect();
        let doc = self.issue_with(x, &members, &left);
        if trace() {
            eprintln!("step {} ... {} is removed dev {x}'s (counter {counter})", self.step, doc.id());
        }
        self.attack_docs.insert(doc.id(), x);
        self.devs[x].attacks += 1;
        self.devs[x].lurk.insert(e.clone());
        self.tainted.insert(e);
        self.tainted.insert(doc.epoch());
        self.stats.attacks += 1;
        self.stats.counter_attacks += counter as u64;
    }

    fn issue_with(&mut self, i: usize, members: &BTreeMap<MemberId, Chain>, left: &BTreeSet<MemberId>) -> Rekey {
        let d = &self.devs[i];
        let mut doc = Rekey::draft(&self.lib, &d.at, &d.id, self.now(), d.rep.vector(), members, left);
        let seed = d.seed;
        self.next_id += 1;
        // The wraps hold the new key; its id is that of the document, which
        // depends on the wraps: wrap an index into the lockbox, filled after.
        let base = self.lockbox.len();
        for (k, m) in doc.member_ids().into_iter().enumerate() {
            doc.wraps.insert(m.clone(), format!("W{}", base + k));
            self.lockbox.push((m, vec![]));
        }
        doc.sig = sign(seed, &doc.signing_input());
        let t = tok(&doc.epoch());
        for k in base..self.lockbox.len() {
            self.lockbox[k].1 = vec![t.clone()];
        }
        self.stats.rekeys += 1;
        // Every rekey: also one by a removed device that does not know it yet.
        self.stats.switch_checks += self.removed_cannot_switch(&doc);
        if trace() {
            eprintln!("step {} dev {i} issues {} from {:?} removing {:?}", self.step, doc.id(), self.devs[i].at, left.iter().map(|m| self.dev_of(m)).collect::<Vec<_>>());
        }
        let bs = self.stamps_in(i);
        self.base_stamps.insert(doc.id(), bs);
        self.issued_at.insert(doc.id(), self.step);
        self.all_docs.insert(doc.id(), doc.clone());
        self.devs[i].docs.insert(doc.id(), doc.clone());
        self.devs[i].dirty = true;
        // The issuer's replica becomes the base of the new epoch.
        self.rebuild(i);
        let ne = doc.epoch();
        let (cuts, fps) = (self.devs[i].tree.cuts_to(&ne), self.devs[i].tree.fps_to(&ne));
        if self.devs[i].tree.node(&ne).is_none() {
            fail!(self, "the rekey of {i} is not valid: {:?}", self.devs[i].tree.rejected.get(&ne.id));
        }
        let old = self.devs[i].at.clone();
        let d = &mut self.devs[i];
        d.past.insert(old.id.clone(), (d.rep.clone(), d.base_cut.clone()));
        d.rep.set_epoch(ne.n, fps, cuts);
        d.keys.insert(t.clone());
        d.at = ne.clone();
        d.base_cut = doc.cut.clone();
        d.entered_at = self.step;
        d.linger.push((old.clone(), self.step + LINGER));
        // A fresh replica id for the new epoch: every id the cut names is
        // closed, so the guard can refuse their tombs beyond it.
        d.nrep += 1;
        let rid = rid_of(&d.name, d.nrep, &ne);
        d.rep.rotate(rid.clone()).unwrap();
        d.clock.set_device(rid.clone());
        d.mine.insert(rid, 0);
        // First commit: the forward link into the new epoch.
        let mut m = self.meta(i, LIBRARY);
        let now = self.now();
        m.set(&keychain::link_field(&ne), format!("LINK|{}|{t}", tok(&old)).into(), &mut self.devs[i].clock, now);
        self.commit_meta(i, LIBRARY, "n", &m);
        self.write_device_record(i);
        // My replica is the base: replay my log into it (forged dots in the
        // old room may have dropped some of my edits from it).
        if !self.devs[i].hostile {
            self.devs[i].todo = self.devs[i].log.clone();
            self.try_replay(i);
        }
        self.note_base(i);
        doc
    }

    /// Every field and element stamp in device i's replica (all versions).
    fn stamps_in(&self, i: usize) -> BTreeSet<String> {
        let d = &self.devs[i];
        let mut out = BTreeSet::new();
        for r in d.rep.records() {
            for x in &r.vers {
                let Some(p) = open_with(&d.keys, x) else { continue };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&p) else { continue };
                if let Some(h) = v.get("_h").and_then(|h| h.as_object()) {
                    out.extend(h.values().filter_map(|s| s.as_str().map(String::from)));
                }
                for set in ["_tags", "_folders"] {
                    for e in v.get(set).and_then(|o| o.as_object()).into_iter().flat_map(|o| o.values()) {
                        out.extend(e.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)));
                    }
                }
            }
        }
        out
    }

    /// Lean `removed_cannot_switch`: where the winner of an epoch removed the
    /// issuer of `doc` somewhere in its subtree, `doc` does not make another
    /// rekey win there. The winner stays, or the epoch is contested. Returns
    /// how many epochs that was checked at.
    fn removed_cannot_switch(&self, doc: &Rekey) -> u64 {
        let before = self.global_tree();
        let mut docs: Vec<Rekey> = self.all_docs.values().cloned().collect();
        docs.push(doc.clone());
        let ok = verify(&Tree::checks(&docs, &self.all_admits));
        let after = Tree::build(&self.lib, &docs, &self.all_admits, &ok);
        let mut checked = 0;
        for e in before.nodes.values().map(|n| &n.epoch) {
            let Some(w) = before.winner(e) else { continue };
            let we = w.epoch();
            let removed = before.nodes.values().any(|n| n.doc.as_ref().is_some_and(|d| d.removed.contains(&doc.issuer)) && before.path_to(&n.epoch).contains(&we));
            if !removed {
                continue;
            }
            checked += 1;
            if after.winner_id(e).is_some_and(|a| *a != w.id()) {
                fail!(self, "removed device {} hands the win of {e:?} to another rekey with {}", self.dev_of(&doc.issuer), doc.id());
            }
        }
        checked
    }

    fn dev_of(&self, m: &str) -> usize {
        self.devs.iter().position(|d| d.id == m).unwrap_or(usize::MAX)
    }

    /// A removal by the user of device i (with the cascade, by default).
    fn remove_op(&mut self, i: usize) {
        if self.devs[i].status != St::Active || !self.settled(i) {
            return;
        }
        let members = self.members(i);
        let others: Vec<MemberId> = members.keys().filter(|m| **m != self.devs[i].id).cloned().collect();
        if others.len() < 2 {
            return;
        }
        let target = self.rng.pick(&others).unwrap();
        let mut targets: BTreeSet<MemberId> = [target].into_iter().collect();
        if self.rng.chance(0.7) {
            let c = cascade(&members, &targets);
            if c.len() > 1 {
                self.stats.cascades += 1;
            }
            targets = c;
        }
        targets.remove(&self.devs[i].id);
        if targets.len() + 1 >= members.len() {
            return; // keep the library alive with at least two members
        }
        self.devs[i].intents.push(targets.clone());
        self.devs[i].connected.retain(|c| !targets.contains(&c.last().unwrap().id()));
        let first = self.issue(i, &targets);
        // Sometimes another member of the same epoch removes someone at the same time.
        if self.rng.chance(0.3) {
            let old = self.devs[i].linger.last().map(|l| l.0.clone()).unwrap_or_default();
            let mut cands: Vec<usize> = (0..self.devs.len()).filter(|&j| j != i && self.devs[j].at == old && self.devs[j].status == St::Active && self.settled(j) && !self.devs[j].hostile).collect();
            if self.rng.chance(0.5) {
                // Prefer one of my targets: a mutual removal.
                let t: Vec<usize> = cands.iter().copied().filter(|&j| targets.contains(&self.devs[j].id)).collect();
                if !t.is_empty() {
                    cands = t;
                }
            }
            if let Some(j) = self.rng.pick(&cands) {
                let mutual = targets.contains(&self.devs[j].id);
                let tj: BTreeSet<MemberId> = if mutual {
                    [self.devs[i].id.clone()].into_iter().collect()
                } else {
                    let o: Vec<MemberId> = members.keys().filter(|m| **m != self.devs[j].id).cloned().collect();
                    [self.rng.pick(&o).unwrap()].into_iter().collect()
                };
                self.devs[j].intents.push(tj.clone());
                self.devs[j].connected.retain(|c| !tj.contains(&c.last().unwrap().id()));
                if let Some(second) = self.issue(j, &tj) {
                    self.stats.concurrent += 1;
                    let (a, b) = (self.devs[i].id.clone(), self.devs[j].id.clone());
                    if let Some(first) = first.filter(|f| mutual && f.from == old && f.removed.contains(&b) && second.removed.contains(&a)) {
                        self.stats.mutual += 1;
                        // Some others are off for a while: they come back to
                        // both rekeys at once and are asked.
                        for k in 0..self.devs.len() {
                            if k != i && k != j && self.devs[k].at == old && self.rng.chance(0.4) {
                                self.devs[k].absent_until = self.step + 100 + self.rng.below(500) as u64;
                            }
                        }
                        self.mutual.push((a, b, old, first.id(), second.id()));
                    }
                }
            }
        }
    }

    /// Pair a new device through device `by` (introduction in its epoch).
    fn pair(&mut self, by: usize) {
        if self.devs.len() >= 9 || self.devs[by].status != St::Active || self.devs[by].hostile || !self.settled(by) {
            return;
        }
        self.rebuild(by);
        let seed = self.devs.len() as u8 + 1;
        let at = self.devs[by].at.clone();
        let card = self.card(seed, Some(by), &at, self.now());
        // My chain as this epoch records it, as the apps do (src/member.rs,
        // web 1e-member.js): after an admission it may differ from the one
        // I go by locally (an epoch keeps a member's most senior chain), and
        // a chain the epoch does not record leaves the new device unanchored
        // there (VERIFY_FINDINGS Q5: "no key for epoch" when it was admitted).
        let mut chain = self.members(by).get(&self.devs[by].id).cloned().unwrap_or_else(|| self.devs[by].chain.clone());
        chain.push(card);
        // Keys from the password bundle and the forward links (§13.7).
        let path = self.devs[by].tree.path_to(&at);
        let mut keys = match self.unlock(by, &path) {
            Some(k) => k,
            None => {
                self.stats.password_resets += 1;
                self.change_password(by);
                match self.unlock(by, &path) {
                    Some(k) => k,
                    None => fail!(self, "pairing through {by}: the bundle does not reach epoch {:?}", at),
                }
            }
        };
        keys.insert("K".into());
        let n = self.add_dev(seed, chain.clone(), at.clone());
        let (cuts, fps) = (self.devs[by].tree.cuts_to(&at), self.devs[by].tree.fps_to(&at));
        let base_cut = self.devs[by].base_cut.clone();
        let (docs, admits) = (self.devs[by].docs.clone(), self.devs[by].admits.clone());
        let d = &mut self.devs[n];
        d.rep.set_epoch(at.n, fps, cuts);
        d.keys = keys;
        d.base_cut = base_cut;
        d.docs = docs;
        d.admits = admits;
        self.write_member_record(by, &chain);
        self.sync_pair(by, n);
        self.devs[n].last_peer = self.step;
        self.devs[n].entered_at = self.step;
        self.write_device_record(n);
        self.stats.pairings += 1;
        if trace() {
            eprintln!("step {} dev {by} pairs dev {n} in {:?}", self.step, at);
        }
    }

    /// Open the library bundle with the password and follow the links.
    fn unlock(&self, i: usize, path: &[EpochId]) -> Option<BTreeSet<String>> {
        let (b, links) = keychain::from_meta(&self.meta(i, LIBRARY));
        let plan = keychain::unlock_plan(&b?, path, &links).ok()?;
        let b = keychain::from_meta(&self.meta(i, LIBRARY)).0.unwrap();
        let mut it = b.wrapped_dk.splitn(3, '|');
        let (_, _pw, ring) = (it.next()?, it.next()?, it.next()?);
        let mut keys: BTreeSet<String> = ring.split(',').take(plan.start + 1).map(String::from).collect();
        for (to, sealed) in plan.links {
            let mut it = sealed.splitn(3, '|');
            let (_, prev, next) = (it.next()?, it.next()?, it.next()?);
            if !keys.contains(prev) || next != tok(&to) {
                return None;
            }
            keys.insert(next.to_string());
        }
        Some(keys)
    }

    /// A member admits device j (re-pairing a late device that kept its
    /// store, or one the rekey did not list) into its own epoch.
    fn admit(&mut self, by: usize, chain_j: &Chain) -> bool {
        self.rebuild(by);
        let at = self.devs[by].at.clone();
        let last = chain_j.last().unwrap();
        let seed = seed_of(&last.sign);
        let card = self.card(seed, Some(by), &at, self.now());
        // My chain as this epoch records it (it may differ from the one I was
        // paired with, after an admission): otherwise the admission is not anchored.
        let mut chain = self.members(by).get(&self.devs[by].id).cloned().unwrap_or_else(|| self.devs[by].chain.clone());
        if card.id() == self.devs[by].id {
            return false;
        }
        chain.push(card);
        let ring: Vec<String> = self.devs[by].tree.path_to(&at).iter().map(tok).collect();
        self.lockbox.push((last.id(), ring));
        let mut a = Admit { lib: self.lib.clone(), epoch: at.clone(), member: chain.clone(), wrap: format!("W{}", self.lockbox.len() - 1), sig: String::new() };
        a.sig = sign(self.devs[by].seed, &a.signing_input());
        self.all_admits.push(a.clone());
        self.devs[by].admits.insert((at.id.clone(), last.id()), a);
        self.devs[by].dirty = true;
        self.connect(by, &chain);
        self.write_member_record(by, &chain);
        self.stats.admits += 1;
        if trace() {
            eprintln!("step {} dev {by} admits dev {} into {:?}", self.step, self.dev_of(&last.id()), at);
        }
        true
    }

    fn connect(&mut self, by: usize, chain: &Chain) {
        let id = chain.last().unwrap().id();
        let c = &mut self.devs[by].connected;
        c.retain(|x| x.last().unwrap().id() != id);
        c.push(chain.clone());
    }

    /// The apps' `admit_again` (after a move to another branch).
    fn admit_again(&mut self, i: usize) {
        if self.devs[i].connected.is_empty() || self.devs[i].at.n == 0 {
            return;
        }
        self.rebuild(i);
        let members = self.members(i);
        for c in self.devs[i].connected.clone() {
            if !members.contains_key(&c.last().unwrap().id()) && may_readmit(&self.devs[i].tree, &self.devs[i].at, &c) && self.admit(i, &c) {
                self.stats.readmits += 1;
            }
        }
    }

    /// Re-pairing (§13.5): a late device that kept its store, through a
    /// member of the main line: admission + bundle + every document.
    fn repair(&mut self, j: usize, by: usize) {
        let lost = self.devs[j].status == St::Waiting && !self.devs[j].tree.path_to(&self.devs[j].at).is_empty() && self.lost_branch(j);
        self.stats.lost_repairs += lost as u64;
        let chain = self.devs[j].chain.clone();
        if !self.admit(by, &chain) {
            return;
        }
        let at = self.devs[by].at.clone();
        let a = self.devs[by].admits[&(at.id.clone(), self.devs[j].id.clone())].clone();
        let (docs, admits) = (self.devs[by].docs.clone(), self.devs[by].admits.clone());
        let d = &mut self.devs[j];
        d.docs.extend(docs);
        d.admits.extend(admits);
        d.chain = a.member.clone();
        d.entries.insert(a.epoch.clone());
        d.dirty = true;
        // Old answers go; the side of every contest on the helper's branch is
        // the new answer (the user chose that branch by re-pairing there).
        d.stay.clear();
        self.rebuild(j);
        let d = &mut self.devs[j];
        // As the apps (`gleanash_sync::repaired`): on another side of a
        // contest than the helper, decide from that epoch, since the branch a
        // device is on otherwise wins over an admission.
        let held = d.tree.path_to(&d.at);
        d.from = d.tree.path_to(&at).windows(2).find(|w| d.tree.contested(&w[0]) && held.iter().position(|e| *e == w[0]).and_then(|i| held.get(i + 1)).is_some_and(|n| *n != w[1])).map(|w| w[0].clone());
        for w in d.tree.path_to(&at).windows(2) {
            d.moved_off.insert(w[0].id.clone());
            if d.tree.contested(&w[0]) {
                d.stay.insert(w[0].id.clone(), w[1].id.clone());
            }
        }
        self.stats.repairs += 1;
        self.process(j);
    }

    /// Take my key out of a wrap (only mine can be taken).
    fn unwrap(&self, me: &str, w: &str) -> Option<Vec<String>> {
        let k: usize = w.strip_prefix('W')?.parse().ok()?;
        let (to, toks) = self.lockbox.get(k)?;
        (to == me).then(|| toks.clone())
    }

    /// React to the documents I know: follow, move branch, learn I am
    /// removed, or stop at a contest.
    fn process(&mut self, i: usize) {
        self.process_from(i, 0)
    }

    fn process_from(&mut self, i: usize, follows: u32) {
        if self.devs[i].hostile {
            return;
        }
        if follows > 20 {
            fail!(self, "dev {i} keeps following: the decision does not settle");
        }
        self.note_base(i);
        self.prune_frozen(i);
        let from = self.devs[i].from.take();
        let d = &self.devs[i];
        let mut decision = decide_here(&d.tree, &d.id, &d.chain, from.as_ref().unwrap_or(&d.at), &d.stay);
        if matches!(&decision, Decision::Follow { to, .. } if *to == d.at) {
            decision = Decision::Stay; // there already
        }
        let Decision::Follow { path, to: target, cut, cuts, fps, .. } = decision else {
            let st = match &decision {
                Decision::Removed { .. } => St::Removed,
                Decision::Waiting { .. } => St::Waiting,
                // A restored backup's new identity. No device here is
                // one: each is listed, admitted or removed by some document.
                Decision::Unknown => fail!(self, "dev {i} at {:?} is unknown to every document", d.at),
                Decision::Contested(c) => {
                    if c.on.is_some() || !c.sides.iter().any(|s| s.open) {
                        fail!(self, "dev {i} at {:?} is asked about {c:?}", d.at);
                    }
                    St::Contested
                }
                _ => St::Active,
            };
            if st != d.status {
                if trace() {
                    eprintln!("step {} dev {i} is {st:?} at {:?}", self.step, d.at);
                }
                self.stats.contests += (st == St::Contested) as u64;
            }
            self.devs[i].status = st;
            // Waiting above my epoch: my branch lost, I go into that room too.
            if let Decision::Waiting { epoch } = &decision {
                let d = &mut self.devs[i];
                if *epoch != d.at && !d.linger.iter().any(|(e, until)| e == epoch && *until > self.step) {
                    d.linger.retain(|(e, _)| e != epoch);
                    d.linger.push((epoch.clone(), self.step + LINGER));
                }
            }
            if st == St::Active {
                // A member in good standing is on a barred rekey only at a
                // contested epoch.
                let d = &self.devs[i];
                if let Some(w) = d.tree.path_to(&d.at).windows(2).find(|w| d.tree.barred(&w[1].id) && !d.tree.contested(&w[0])) {
                    fail!(self, "dev {i} stays on the barred rekey {} although {:?} has a winner", w[1].id, w[0]);
                }
                self.after_settle(i);
            }
            return;
        };
        // no_capture: the documents alone never take me onto a barred
        // rekey. Only the user does, by an answer or by pairing me below it.
        let held = d.tree.path_to(&d.at);
        let entry = d.tree.path_to(&d.chain.last().unwrap().cert.epoch);
        let mut moved_off = vec![];
        for w in path.windows(2).filter(|w| !held.contains(&w[1])) {
            if d.tree.barred(&w[1].id) && d.stay.get(&w[0].id) != Some(&w[1].id) && !entry.contains(&w[1]) {
                fail!(self, "dev {i} at {:?} is pulled onto the barred rekey {}", d.at, w[1].id);
            }
            if held.contains(&w[0]) && !d.tree.contested(&w[0]) {
                moved_off.push(w[0].id.clone());
            }
        }
        self.stats.captured += path.iter().any(|e| !held.contains(e) && self.attack_docs.contains_key(&e.id)) as u64;
        let d = &self.devs[i];
        // Keys of every epoch on the path that I lack: my wraps, or an admission ring.
        let mut keys = d.keys.clone();
        // An admission on the path brings the keys of every epoch up to it.
        for e in &path {
            if let Some(t) = d.tree.admits.get(&e.id).and_then(|a| a.get(&d.id)).and_then(|a| self.unwrap(&d.id, &a.wrap)) {
                keys.extend(t);
            }
        }
        for e in &path {
            if keys.contains(&tok(e)) {
                continue;
            }
            let node = d.tree.node(e).unwrap();
            let from_doc = node.doc.as_ref().and_then(|doc| doc.wraps.get(&d.id)).and_then(|w| self.unwrap(&d.id, w));
            let from_admit = d.tree.admits.get(&e.id).and_then(|a| a.get(&d.id)).and_then(|a| self.unwrap(&d.id, &a.wrap));
            match from_doc.or(from_admit) {
                Some(t) => keys.extend(t),
                None => fail!(self, "dev {i}: no key for epoch {e:?} on its path"),
            }
        }
        let tdoc = d.tree.node(&target).unwrap().doc.clone().unwrap();
        let old_at = d.at.clone();
        let hops = path.iter().position(|e| *e == old_at).map(|p| path.len() - 1 - p);
        // Members admitted to my old epoch that the rekey does not know: admit them later.
        let old_chains = self.chains_in(i);
        let me = self.devs[i].id.clone();
        for c in old_chains.iter().filter(|c| c.len() > 1 && c[c.len() - 2].id() == me) {
            self.connect(i, c);
        }
        let todo = self.devs[i].log.clone();
        // Scenario coverage: my own logged edits whose version was superseded
        // in my old replica, by whom (the rekey's removed device, its issuer,
        // another follower).
        {
            let d = &self.devs[i];
            let owner = |dev: &str| self.devs.iter().position(|x| x.mine.contains_key(dev));
            let removed: BTreeSet<usize> = tdoc.removed.iter().map(|m| self.dev_of(m)).collect();
            let issuer = self.dev_of(&tdoc.issuer);
            for e in todo.iter().filter(|e| matches!(e.op, carry::EditOp::Set { .. })) {
                let Some(r) = d.rep.record(&e.id).filter(|r| r.is_live()) else { continue };
                if r.vers.iter().any(|x| d.mine.contains_key(&x.dot.dev)) {
                    continue;
                }
                for x in &r.vers {
                    match owner(&x.dot.dev) {
                        Some(o) if removed.contains(&o) => self.stats.sup_removed += 1,
                        Some(o) if o == issuer => self.stats.sup_issuer += 1,
                        Some(_) => self.stats.sup_follower += 1,
                        None => {}
                    }
                }
            }
        }
        let d = &mut self.devs[i];
        d.moved_off.extend(moved_off);
        d.past.insert(old_at.id.clone(), (d.rep.clone(), d.base_cut.clone()));
        // From the log, against the new cut (also when moving again before settling).
        d.todo = todo;
        d.to_admit.extend(old_chains.into_iter().filter(|c| c.last().is_some_and(|x| x.cert.epoch == old_at)));
        d.keys = keys;
        d.nrep += 1;
        let rid = rid_of(&d.name, d.nrep, &target);
        // §13.4: keep what is left if it holds its base, take back what was
        // kept for the epoch entered. `MSIM_NOFREEZE` turns this off.
        let freeze = old_at.n > 0 && d.status != St::Removed && d.rep.holds_base() && std::env::var("MSIM_NOFREEZE").is_err();
        let left = freeze.then(|| Replica::frozen(&d.rep.freeze().unwrap(), DEFAULT_TOMB_CAP).unwrap());
        let back = d.frozen.remove(&target).map(|(r, _)| Replica::thaw(&r.freeze().unwrap(), &rid, DEFAULT_TOMB_CAP).unwrap().0);
        if let Some(r) = &back {
            d.todo.retain(|e| !r.vector().covers(&e.dot));
            self.stats.thawed += 1;
        }
        if let Some(r) = left {
            d.frozen.insert(old_at.clone(), (r, self.step + LINGER));
            self.stats.froze += 1;
        }
        let next = back.unwrap_or_else(|| Replica::new(self.lib.clone(), rid.clone()));
        d.old_rep = Some((old_at.clone(), std::mem::replace(&mut d.rep, next)));
        d.rep.set_epoch(target.n, fps, cuts);
        d.clock.set_device(rid.clone());
        d.mine.insert(rid, 0);
        d.base_cut = cut;
        if d.status != St::Removed {
            d.linger.push((old_at.clone(), self.step + LINGER));
        }
        d.at = target.clone();
        d.entered_at = self.step;
        d.status = St::Active;
        if hops == Some(1) {
            self.stats.follows += 1;
        } else if hops.is_some() {
            self.stats.follows += 1;
            self.stats.multi_hops += 1;
        } else {
            self.stats.moves += 1;
        }
        if trace() {
            eprintln!("step {} dev {i} moves {:?} -> {:?}", self.step, old_at, target);
        }
        // Admitted somewhere on the path: that certificate is mine now; and
        // the chain my epoch records for me is the one I go by.
        let t = &self.devs[i].tree;
        let admitted = path.iter().rev().find_map(|e| t.admits.get(&e.id).and_then(|a| a.get(&self.devs[i].id))).cloned();
        let listed = t.node(&target).and_then(|n| n.members.get(&self.devs[i].id)).cloned();
        if let Some(a) = admitted {
            self.devs[i].chain = a.member.clone();
            self.devs[i].entries.insert(a.epoch.clone());
        }
        if let Some(c) = listed {
            self.devs[i].chain = c;
        }
        self.write_device_record(i);
        self.process_from(i, follows + 1);
    }

    /// The user is asked about a contest (§13.8): pick a side where the device
    /// stopped; on a branch, keep it or switch. `quiescing`: only the former.
    fn answer(&mut self, i: usize, quiescing: bool) {
        if self.devs[i].hostile || !matches!(self.devs[i].status, St::Active | St::Contested) {
            return;
        }
        self.rebuild(i);
        let d = &self.devs[i];
        let ch = choose(&d.tree, &d.id, &d.chain, &d.at, &d.stay);
        let mut asked = vec![];
        for c in ch.contested {
            if c.on.is_none() || !quiescing && (!self.devs[i].stay.contains_key(&c.at.id) || self.rng.chance(0.1)) {
                asked.push(c);
            }
        }
        let Some(c) = self.rng.pick(&asked) else { return };
        let open: Vec<String> = c.sides.iter().filter(|s| s.open).map(|s| s.doc.clone()).collect();
        let pick = match &c.on {
            Some(on) if self.rng.chance(0.7) => Some(on.clone()),
            _ => self.rng.pick(&open),
        };
        let Some(pick) = pick else { return };
        if trace() {
            eprintln!("step {} dev {i} answers {pick} at {:?} (on {:?})", self.step, c.at, c.on);
        }
        self.stats.answers += 1;
        self.stats.switches += c.on.as_ref().is_some_and(|on| *on != pick) as u64;
        self.devs[i].stay.insert(c.at.id.clone(), pick);
        self.process(i);
    }

    /// Once the base is here: replay carries, admit, re-issue intents.
    fn after_settle(&mut self, i: usize) {
        self.try_replay(i);
        if !self.settled(i) {
            return;
        }
        // Admit the members of my old epochs the rekeys left out.
        if !self.devs[i].to_admit.is_empty() {
            self.rebuild(i);
            let list = std::mem::take(&mut self.devs[i].to_admit);
            for c in list {
                let m = c.last().unwrap().id();
                let d = &self.devs[i];
                if d.tree.is_member(&d.at, &m) {
                    continue;
                }
                let ch = choose(&d.tree, &m, &c, &d.at, &Answers::new());
                if ch.stop == "waiting" && d.tree.path_to(&d.at).contains(ch.path.last().unwrap()) {
                    self.admit(i, &c);
                }
            }
        }
        // Intents: drop what is done, re-issue the first one left.
        let intents = std::mem::take(&mut self.devs[i].intents);
        let members = self.members(i);
        let mut first = None;
        for t in intents {
            let left = intent_left(&t, &members);
            if left.is_empty() {
                self.stats.intents_void += 1;
                continue;
            }
            first.get_or_insert(left);
            self.devs[i].intents.push(t);
        }
        match first {
            Some(left) => {
                if self.issue(i, &left).is_some() {
                    self.stats.intents_reissued += 1;
                }
            }
            None => self.admit_again(i),
        }
    }

    fn try_replay(&mut self, i: usize) {
        if self.devs[i].todo.is_empty() || self.devs[i].todo.iter().all(|e| self.devs[i].rep.record(&e.id).is_none() && !matches!(e.op, carry::EditOp::Create { .. })) || !self.devs[i].rep.vector().dominates(&self.devs[i].base_cut) {
            return;
        }
        self.rebuild(i);
        let todo = std::mem::take(&mut self.devs[i].todo);
        let path = self.devs[i].tree.path_to(&self.devs[i].at);
        let none = BTreeSet::new();
        let t = self.tok_at(i);
        let keys = self.devs[i].keys.clone();
        let base_cut = self.devs[i].base_cut.clone();
        let out = match carry::replay(&todo, &base_cut, &self.devs[i].rep, &Ctx { open_keys: &none, path: &path }, Self::opener(&keys)) {
            Ok(o) => o,
            Err(_) => fail!(self, "dev {i}: replay not ready although settled"),
        };
        if let Ok(w) = std::env::var("MSIM_WATCH") {
            if todo.iter().any(|e| e.id == w) {
                eprintln!("  [watch] step {} dev {i} replays {:?} -> {:?}", self.step, todo.iter().filter(|e| e.id == w).collect::<Vec<_>>(), out.writes.iter().filter(|x| matches!(x, Write::Put { id, .. } | Write::Delete { id, .. } if *id == w)).collect::<Vec<_>>());
            }
        }
        let mut ops = vec![];
        for w in out.writes {
            match w {
                Write::Put { id, kind, doc, key, base } => {
                    assert!(key.is_none());
                    let have: Vec<Dot> = self.devs[i].rep.record(&id).filter(|r| r.is_live()).map(|r| r.vers.iter().map(|x| x.dot.clone()).collect()).unwrap_or_default();
                    assert_eq!(have, base);
                    ops.push(Op::Put { id, kind, v: seal(&mut self.nonce, &t, &doc), k: None });
                    self.stats.replays += 1;
                }
                Write::Delete { id, .. } => {
                    ops.push(Op::Delete { id });
                    self.stats.replay_deletes += 1;
                }
            }
        }
        self.commit(i, ops, vec![], false);
        if !out.pending.is_empty() {
            self.stats.pending_replays += 1;
        }
        self.devs[i].todo = out.pending;
    }

    // ---------------------------------------------------------------- frozen replicas

    /// Delete the frozen replicas no longer kept, and note which to serve.
    /// `MSIM_FROZEN_BARRED`: drop and do not serve a barred epoch, whether or
    /// not a contest still leads to it (why `closed_off` is not `barred`).
    fn prune_frozen(&mut self, i: usize) {
        self.rebuild(i);
        let barred = std::env::var("MSIM_FROZEN_BARRED").is_ok();
        let d = &mut self.devs[i];
        let list: Vec<(EpochId, u64)> = d.frozen.iter().filter(|(e, _)| !barred || !d.tree.barred(&e.id)).map(|(e, x)| (e.clone(), x.1)).collect();
        let kept = kept_frozen(&d.tree, &d.at, self.step, &list);
        for (e, (_, until)) in d.frozen.iter().filter(|(e, _)| !kept.iter().any(|k| k.epoch == **e)) {
            if d.tree.closed_off(e) {
                self.dropped_closed.insert(e.clone());
            } else if *until <= self.step || kept.len() >= FROZEN_MAX {
                self.dropped_old.insert(e.clone());
            }
        }
        d.serving = kept.iter().filter(|k| k.serve).map(|k| k.epoch.clone()).collect();
        d.frozen.retain(|e, _| kept.iter().any(|k| k.epoch == *e));
    }

    /// x hands its frozen replica of epoch `r` to y, which is there (send
    /// only), through y's source check and guard.
    fn hand_out(&mut self, x: usize, y: usize, r: &EpochId) {
        let peer = self.devs[y].rep.vector().clone();
        let old = self.devs[x].frozen[r].0.clone();
        let res = match old.delta_for(&peer) {
            Ok(d) => self.devs[y].rep.screen_sender(old.device(), &d.vs, &d.records, None).and_then(|_| self.devs[y].rep.apply_delta(&d)),
            Err(Error::NeedFull) => {
                let l = old.listing().unwrap();
                let wants = self.devs[y].rep.full_wants(&l);
                let f = old.fetch(&wants).unwrap();
                self.devs[y].rep.screen_sender(old.device(), &l.vs, &f, Some(&l)).and_then(|_| self.devs[y].rep.apply_full(&l, &f))
            }
            Err(e) => fail!(self, "frozen delta_for: {e:?}"),
        };
        match res {
            Ok(ap) => {
                self.stats.handed += 1;
                if ap.rotate {
                    self.rotate(y);
                }
            }
            Err(Error::Collision(_)) => self.stats.collisions += 1,
            Err(e) => fail!(self, "{x}'s frozen replica of {r:?} into {y}: {e:?}"),
        }
    }

    // ---------------------------------------------------------------- contact

    fn rooms(&self, i: usize) -> Vec<EpochId> {
        let d = &self.devs[i];
        let mut r = vec![d.at.clone()];
        if !d.hostile {
            r.extend(d.linger.iter().filter(|(_, until)| self.reunion || *until > self.step).map(|(e, _)| e.clone()));
            r.extend(d.serving.iter().cloned());
        } else {
            r.extend(d.lurk.iter().cloned());
        }
        r
    }

    fn knows_child(&mut self, i: usize, e: &EpochId) -> bool {
        self.rebuild(i);
        self.devs[i].tree.node(e).is_some_and(|n| !n.children.is_empty())
    }

    /// i gives j the documents of the epochs j is a member of or holds the
    /// key of (§13.6, "문서 건네기") and the admissions. A removed device
    /// hands out only the rekeys it made, keeping the rest to itself.
    fn gossip(&mut self, i: usize, j: usize) -> bool {
        self.rebuild(i);
        let hostile = self.devs[i].hostile;
        let mut changed = false;
        let docs: Vec<(String, Rekey)> = self.devs[i].docs.iter().filter(|(k, _)| !self.devs[j].docs.contains_key(*k) && (!hostile || self.attack_docs.get(*k) == Some(&i))).map(|(k, v)| (k.clone(), v.clone())).collect();
        for (k, d) in docs {
            if self.devs[j].keys.contains(&tok(&d.from)) || self.devs[i].tree.is_member(&d.from, &self.devs[j].id) {
                self.devs[j].docs.insert(k, d);
                changed = true;
                self.stats.doc_gossip += 1;
            }
        }
        let admits: Vec<((String, String), Admit)> = self.devs[i].admits.iter().filter(|(k, _)| !hostile && !self.devs[j].admits.contains_key(*k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        for (k, a) in admits {
            self.devs[j].admits.insert(k, a);
            changed = true;
        }
        if changed {
            self.devs[j].dirty = true;
        }
        changed
    }

    fn sync_pair(&mut self, a: usize, b: usize) {
        self.sync_one(a, b);
        self.sync_one(b, a);
    }

    fn sync_one(&mut self, a: usize, b: usize) {
        let peer = self.devs[b].rep.vector().clone();
        if self.devs[a].rep.peer_saw_more(&peer) && !self.devs[a].hostile {
            self.rotate(a);
        }
        let res = match self.devs[a].rep.delta_for(&peer) {
            Ok(d) => self.devs[b].rep.apply_delta(&d),
            Err(Error::NeedFull) => {
                let l = self.devs[a].rep.listing().unwrap();
                let wants = self.devs[b].rep.full_wants(&l);
                let f = self.devs[a].rep.fetch(&wants).unwrap();
                self.devs[b].rep.apply_full(&l, &f)
            }
            Err(e) => fail!(self, "delta_for: {e:?}"),
        };
        match res {
            Ok(ap) => {
                self.stats.guard_drops += ap.dropped.len() as u64;

                if ap.rotate && !self.devs[b].hostile {
                    self.rotate(b);
                }
            }
            Err(Error::Collision(_)) => self.stats.collisions += 1,
            Err(e) => fail!(self, "apply {a}->{b}: {e:?}"),
        }
    }

    /// Log pruning. Default: compaction only (my latest stamp per field and
    /// element), which is safe. Two rules that lose edits here, for the
    /// record: `MSIM_PRUNE=members`, §13.4's (every member of my epoch covers
    /// the entry; `MSIM_PRUNE_AGE` adds a minimum age), and `MSIM_PRUNE=epoch`
    /// (entries from before I followed into my epoch, once its rekey is older
    /// than twice the linger window): a more senior sibling rekey can arrive
    /// arbitrarily late.
    fn prune_log(&mut self, i: usize) {
        if self.devs[i].hostile || !self.settled(i) || !self.devs[i].todo.is_empty() {
            return;
        }
        let before = self.devs[i].log.len();
        let step = self.step;
        let keep: Vec<bool> = if std::env::var("MSIM_PRUNE").is_ok_and(|m| m == "members") {
            let members = self.members(i);
            let at = self.devs[i].at.clone();
            let mut vs = vec![];
            for m in members.keys() {
                let j = self.dev_of(m);
                if j == usize::MAX || self.devs[j].at != at {
                    return;
                }
                vs.push(self.devs[j].rep.vector().clone());
            }
            let age = env("MSIM_PRUNE_AGE", 0);
            let d = &self.devs[i];
            d.log.iter().zip(&d.log_at).map(|(e, t)| step < t + age || !vs.iter().all(|v| v.covers(&e.dot))).collect()
        } else {
            let d = &self.devs[i];
            let old_enough = std::env::var("MSIM_PRUNE").is_ok_and(|m| m == "epoch") && d.at.n > 0 && self.issued_at.get(&d.at.id).is_some_and(|&s| step >= s + 2 * LINGER);
            d.log_at.iter().map(|&t| !(old_enough && t < d.entered_at)).collect()
        };
        let d = &mut self.devs[i];
        let mut k = keep.into_iter();
        let mut at_iter = std::mem::take(&mut d.log_at).into_iter();
        let pairs: Vec<(Edit, u64)> = std::mem::take(&mut d.log).into_iter().zip(&mut at_iter).filter(|_| k.next().unwrap()).collect();
        // Compaction keeps my latest stamp per field / element.
        let mut log: Vec<Edit> = pairs.iter().map(|p| p.0.clone()).collect();
        let at_of: BTreeMap<Dot, u64> = pairs.iter().map(|p| (p.0.dot.clone(), p.1)).collect();
        carry::compact(&mut log);
        d.log_at = log.iter().map(|e| at_of.get(&e.dot).copied().unwrap_or(step)).collect();
        d.log = log;
        self.stats.pruned += (before - self.devs[i].log.len()) as u64;
    }

    /// Device x sends the replica it left behind (an earlier epoch on y's
    /// path) to y, as a buggy member or one restoring an old backup would:
    /// the guard must keep every closed-epoch write beyond its cut out,
    /// versions (by label `(e, ef)`) and tombs (by the label of their device id),
    /// with the engine's source check first (`screen_sender`, G3). The old
    /// replica may be of an epoch on y's path or of another branch (a sibling
    /// x moved away from, §13.6): labels name epochs, so a sibling's writes
    /// are on no path of y (VERIFY_FINDINGS G4).
    fn forward(&mut self, x: usize, y: usize) {
        self.rebuild(y);
        let (old_at, old) = self.devs[x].old_rep.take().unwrap();
        let path = self.devs[y].tree.path_to(&self.devs[y].at);
        if old_at != self.devs[y].at && !self.devs[y].tree.path_to(&old_at).contains(&self.devs[y].at) {
            let sibling = !path.contains(&old_at);
            self.stats.forwards_sibling += sibling as u64;
            let peer = self.devs[y].rep.vector().clone();
            let res = match old.delta_for(&peer) {
                Ok(d) => self.devs[y].rep.screen_sender(old.device(), &d.vs, &d.records, None).and_then(|_| self.devs[y].rep.apply_delta(&d)),
                Err(Error::NeedFull) => {
                    let l = old.listing().unwrap();
                    let wants = self.devs[y].rep.full_wants(&l);
                    match old.fetch(&wants) {
                        Ok(f) => self.devs[y].rep.screen_sender(old.device(), &l.vs, &f, Some(&l)).and_then(|_| self.devs[y].rep.apply_full(&l, &f)),
                        Err(e) => fail!(self, "forward fetch: {e:?}"),
                    }
                }
                Err(e) => fail!(self, "forward delta_for: {e:?}"),
            };
            match res {
                Ok(ap) => {
                    self.stats.forwards += 1;
                    if ap.rotate {
                        self.rotate(y);
                    }
                }
                // Refused whole: nothing of it is taken.
                Err(Error::Screened(dropped)) => {
                    self.stats.sibling_refused += sibling as u64;
                    self.stats.forwards += 1;
                    let tombs: BTreeSet<&Dot> = self.hostile_tombs.iter().map(|t| &t.1).collect();
                    self.stats.tomb_drops += dropped.iter().filter(|d| tombs.contains(d)).count() as u64;
                    self.stats.guard_drops += dropped.len() as u64;
                }
                Err(Error::Collision(_)) => self.stats.collisions += 1,
                Err(e) => fail!(self, "forward {x}->{y}: {e:?}"),
            }
        }
        self.devs[x].old_rep = Some((old_at, old));
    }

    fn contact(&mut self, a: usize, b: usize) {
        for _ in 0..4 {
            let ra = self.rooms(a);
            let rb = self.rooms(b);
            let common: Vec<EpochId> = ra.into_iter().filter(|r| rb.contains(r) && self.devs[a].keys.contains(&tok(r)) && self.devs[b].keys.contains(&tok(r))).collect();
            if common.is_empty() {
                break;
            }
            let mut changed = false;
            for r in &common {
                changed |= self.gossip(a, b);
                changed |= self.gossip(b, a);
                for (x, y) in [(a, b), (b, a)] {
                    if self.devs[x].hostile || self.devs[y].hostile || self.devs[y].at != *r || self.devs[x].at == *r {
                        continue;
                    }
                    self.prune_frozen(x);
                    if self.devs[x].serving.contains(r) && !self.knows_child(y, r) {
                        self.hand_out(x, y, r);
                    }
                }
                let both_there = self.devs[a].at == *r && self.devs[b].at == *r;
                if both_there {
                    let st = self.step;
                    self.devs[a].last_peer = st;
                    self.devs[b].last_peer = st;
                    // An honest device does not sync replicas in a room it knows was closed.
                    let open_a = self.devs[a].hostile || !self.knows_child(a, r);
                    let open_b = self.devs[b].hostile || !self.knows_child(b, r);
                    if open_a && open_b {
                        // No replica sync in a contested epoch before the user
                        // answered: both sides hold its key.
                        if let Some(x) = [a, b].into_iter().find(|&x| !self.devs[x].hostile && self.devs[x].status == St::Contested && self.devs[x].tree.contested(r)) {
                            fail!(self, "dev {x} syncs its replica in the contested epoch {r:?}");
                        }
                        if self.devs[a].hostile || self.devs[b].hostile {
                            self.stats.old_room_contacts += 1;
                        }
                        self.sync_pair(a, b);
                    }
                    // A member that forwards its old replica into the new room.
                    for (x, y) in [(a, b), (b, a)] {
                        if !self.devs[x].hostile && self.devs[x].old_rep.is_some() && self.rng.chance(0.15) && std::env::var("MSIM_NOFWD").is_err() {
                            self.forward(x, y);
                        }
                    }
                }
            }
            let (ea, eb) = (self.devs[a].at.clone(), self.devs[b].at.clone());
            self.process(a);
            self.process(b);
            changed |= self.devs[a].at != ea || self.devs[b].at != eb;
            if !changed {
                break;
            }
        }
        for k in [a, b] {
            if self.devs[k].status == St::Active && !self.devs[k].hostile {
                self.after_settle(k);
                self.prune_log(k);
            }
        }
    }

    /// The attacker behind a removed device learns of its removal out of
    /// band once the main line removes it.
    fn update_hostile(&mut self) {
        let t = self.global_tree();
        for i in 0..self.devs.len() {
            if self.devs[i].hostile {
                continue;
            }
            let ch = self.global_choice(&t, i);
            if ch.stop == "removed" && ch.removed_by.iter().any(|d| t.winner(&ch.path.last().unwrap()).is_some_and(|w| w.id() == *d)) {
                if trace() {
                    eprintln!("step {} dev {i} turns hostile", self.step);
                }
                self.devs[i].hostile = true;
                self.devs[i].status = St::Removed;
                self.tainted.insert(self.devs[i].at.clone());
            }
        }
    }

    // ---------------------------------------------------------------- run

    fn present(&self, i: usize) -> bool {
        self.devs[i].absent_until <= self.step
    }

    fn run(&mut self, steps: u64) {
        for step in 0..steps {
            self.step = step;
            let n = self.devs.len();
            let i = self.rng.below(n);
            if !self.present(i) {
                continue;
            }
            match self.rng.below(1000) {
                0..=399 => {
                    if self.devs[i].status != St::Removed || self.devs[i].hostile {
                        self.user_op(i);
                    }
                }
                400..=799 => {
                    let j = self.rng.below(n);
                    if i != j && self.present(j) {
                        self.contact(i, j);
                    }
                }
                800..=811 => self.remove_op(i),
                812..=819 => {
                    if self.devs.len() < 9 {
                        self.pair(i);
                    }
                }
                820..=849 => {
                    if self.devs[i].absent_until <= step {
                        let long = self.rng.chance(0.3);
                        self.devs[i].absent_until = step + if long { 1000 + self.rng.below(2000) as u64 } else { 100 + self.rng.below(400) as u64 };
                    }
                }
                850..=859 => {
                    // A late device whose room is empty: re-pair through a member of a branch.
                    self.maybe_repair(i, false);
                }
                860..=889 => self.answer(i, false),
                _ => {
                    if self.devs[i].status != St::Removed || self.devs[i].hostile {
                        self.user_op(i);
                    }
                }
            }
            if step % 25 == 0 {
                self.update_hostile();
            }
            self.check_rooms();
        }
    }

    /// What all the documents say about device i, with its answers.
    fn global_choice(&self, t: &Tree, i: usize) -> Choice {
        let d = &self.devs[i];
        choose(t, &d.id, &d.chain, &d.at, &d.stay)
    }

    /// Someone can hand out the base of `e`: a device there that has it, or
    /// one serving it from a frozen replica.
    fn base_held(&self, e: &EpochId) -> bool {
        self.devs.iter().any(|d| d.at == *e && d.rep.vector().dominates(&d.base_cut) || !d.hostile && d.serving.contains(e))
    }

    /// Nobody holds the base of i's epoch any more: its issuer left it (the
    /// user switched sides, or a more senior rekey moved it) before anyone
    /// had it all, and it starts afresh wherever it goes, back there too.
    /// Such a device waits for good, unless it is re-paired to another branch.
    fn stranded(&self, i: usize) -> bool {
        let at = &self.devs[i].at;
        let none = !self.base_held(at);
        if none {
            let issuer = self.all_docs.get(&at.id).map_or(usize::MAX, |doc| self.dev_of(&doc.issuer));
            if !self.devs.get(issuer).is_some_and(|d| d.past.contains_key(&at.id)) {
                fail!(self, "the base of {at:?} is gone although its issuer {issuer} never left it");
            }
        }
        none
    }

    fn note_base(&mut self, i: usize) {
        let d = &self.devs[i];
        if !d.hostile && d.rep.vector().dominates(&d.base_cut) {
            self.honest_base.insert(d.at.clone());
        }
    }

    /// Would the rekeys and admissions honest devices hold for i (those
    /// `gossip` would give it, whatever room they would meet in) change where
    /// its walk ends, or what it is told there?
    fn can_be_told(&mut self, i: usize) -> bool {
        for k in 0..self.devs.len() {
            self.rebuild(k);
        }
        let d = &self.devs[i];
        let honest = || self.devs.iter().filter(|x| !x.hostile);
        let given = |k: &String, doc: &Rekey| honest().any(|x| x.docs.contains_key(k) && (d.keys.contains(&tok(&doc.from)) || x.tree.is_member(&doc.from, &d.id)));
        let mut docs = d.docs.clone();
        docs.extend(self.all_docs.iter().filter(|(k, doc)| !d.docs.contains_key(*k) && given(k, doc)).map(|(k, doc)| (k.clone(), doc.clone())));
        let mut admits = d.admits.clone();
        admits.extend(honest().flat_map(|x| x.admits.iter()).map(|(k, a)| (k.clone(), a.clone())));
        let docs: Vec<Rekey> = docs.into_values().collect();
        let admits: Vec<Admit> = admits.into_values().collect();
        let ok = verify(&Tree::checks(&docs, &admits));
        let told = choose(&Tree::build(&self.lib, &docs, &admits, &ok), &d.id, &d.chain, &d.at, &d.stay);
        let own = choose(&d.tree, &d.id, &d.chain, &d.at, &d.stay);
        (told.path, told.stop) != (own.path, own.stop)
    }

    /// Why the stranded device i is so; None: no reason it may be.
    fn why_stranded(&mut self, t: &Tree, i: usize) -> Option<Stranded> {
        let untold = !self.can_be_told(i);
        let d = &self.devs[i];
        let own = choose(&d.tree, &d.id, &d.chain, &d.at, &d.stay);
        let all = self.global_choice(t, i);
        if self.attack_docs.contains_key(&d.at.id) && !self.honest_base.contains(&d.at) {
            Some(Stranded::Attacker)
        } else if untold && own.path.last() == Some(&d.at) && (own.path != all.path || own.stop != all.stop) {
            Some(Stranded::Untold)
        } else if self.devs.iter().any(|x| x.hostile && x.frozen.contains_key(&d.at)) || self.all_docs.get(&d.at.id).is_some_and(|doc| self.devs.get(self.dev_of(&doc.issuer)).is_some_and(|x| x.hostile)) {
            // The device that opened the epoch, or left it with its base (it froze
            // a replica, §13.4), was removed before this one came for it: only a
            // removed device holds the base now, and it is not taken from there.
            Some(Stranded::Untold)
        } else if self.honest_base.contains(&d.at) && self.all_docs.values().any(|doc| doc.from == d.at && self.devs.get(self.dev_of(&doc.issuer)).is_some_and(|x| !x.hostile)) {
            // An honest device held the base and left the epoch by issuing a rekey
            // from it: issuing freezes no replica (`finish_issue`, §13.4 freezes the
            // replica a follower leaves), and the others left too before this one,
            // which waited at a contest for its user, came.
            Some(Stranded::Untold)
        } else if self.dropped_closed.contains(&d.at) && !t.closed_off(&d.at) {
            Some(Stranded::Reopened)
        } else if self.dropped_old.contains(&d.at) {
            Some(Stranded::Expired)
        } else {
            None
        }
    }

    /// The path of an honest device that is where the documents and its answers
    /// put it: at the end of a branch that takes the winner at every epoch that
    /// has one (an admission may leave it on a losing branch).
    fn arrived(&self, t: &Tree, i: usize) -> Option<Vec<EpochId>> {
        let ch = self.global_choice(t, i);
        let ok = !self.devs[i].hostile
            && self.devs[i].status == St::Active
            && !self.stranded(i)
            && ch.stop == "current"
            && ch.outvoted.is_none()
            && ch.path.last() == Some(&self.devs[i].at)
            && ch.path.windows(2).all(|w| t.winner(&w[0]).is_none_or(|d| d.epoch() == w[1]));
        ok.then_some(ch.path)
    }

    fn maybe_repair(&mut self, j: usize, force: bool) {
        // (A device that believes it was removed, by a losing rekey whose
        // winner it never saw, is re-paired too: the user is told so.)
        if self.devs[j].hostile {
            return;
        }
        let t = self.global_tree();
        let ch = self.global_choice(&t, j);
        // (Stopped at a contest, the user answers instead. A device that never
        // got the other side's rekey waits there and is re-paired.)
        if ch.stop == "removed" || self.devs[j].status == St::Contested || ch.outvoted.is_some() || self.arrived(&t, j).is_some() {
            return;
        }
        // Nobody else lingers or lives in my room any more (in the end, the
        // user re-pairs anything still behind).
        let room = self.devs[j].at.clone();
        if !force && (0..self.devs.len()).any(|k| k != j && !self.devs[k].hostile && self.rooms(k).contains(&room)) {
            return;
        }
        let mut helpers = vec![];
        for k in 0..self.devs.len() {
            if k != j && self.arrived(&t, k).is_some() && self.devs[k].status == St::Active && self.settled(k) && self.present(k) && self.accepts(k, j) {
                helpers.push(k);
            }
        }
        if let Some(by) = self.rng.pick(&helpers) {
            if trace() {
                eprintln!("step {} dev {j} re-pairs through {by}", self.step);
            }
            self.repair(j, by);
            self.contact(j, by);
        }
    }

    /// Would k re-pair j (the apps refuse a disconnected identity)?
    fn accepts(&mut self, k: usize, j: usize) -> bool {
        if self.members(k).contains_key(&self.devs[j].id) {
            return true;
        }
        let mut chains = vec![self.devs[j].chain.clone()];
        chains.extend(self.chains_in(k));
        !repair_removed(&self.devs[k].tree, &self.devs[k].at, &chains)
    }

    fn check_rooms(&mut self) {
        let n = self.devs.len();
        for a in 0..n {
            for b in a + 1..n {
                let (x, y) = (&self.devs[a], &self.devs[b]);
                if x.at == y.at && !self.tainted.contains(&x.at) && !x.hostile && !y.hostile && x.rep.vector() == y.rep.vector() && x.rep.digest() != y.rep.digest() {
                    fail!(self, "devices {a} and {b} in one epoch have equal vectors but different digests");
                }
            }
        }
    }

    fn quiesce(&mut self) {
        self.step += 1;
        for d in &mut self.devs {
            d.absent_until = 0;
        }
        let n = self.devs.len();
        for round in 0..80 {
            // §13.6 counts on the documents reaching everyone through the old
            // rooms. Where they were visited too rarely for that, so that no
            // device is left who could re-pair the others, they are again.
            self.reunion = round >= 40;
            self.update_hostile();
            for a in 0..n {
                for b in 0..n {
                    if a != b {
                        self.contact(a, b);
                    }
                }
            }
            for j in 0..n {
                // Every user answers in the end, some later than others.
                if self.devs[j].status == St::Contested && (round > 10 || self.rng.chance(0.2)) {
                    self.answer(j, true);
                }
            }
            if round % 3 == 2 {
                for j in 0..n {
                    self.maybe_repair(j, round > 20);
                }
            }
            if self.done() {
                return;
            }
        }
        let t = self.global_tree();
        for (i, d) in self.devs.iter().enumerate() {
            let ch = self.global_choice(&t, i);
            eprintln!("dev {i}: at {:?} status {:?} hostile {} settled {} intents {} todo {} stay {:?} global {:?}/{} outvoted {:?}", d.at, d.status, d.hostile, self.settled(i), d.intents.len(), d.todo.len(), d.stay, ch.path, ch.stop, ch.outvoted);
            eprintln!("  arrived {} to_admit {} docs {}/{} vector {:?}", self.arrived(&t, i).is_some(), d.to_admit.len(), d.docs.len(), self.all_docs.len(), d.rep.vector());
        }
        fail!(self, "did not quiesce; main line {:?}", t.main_line());
    }

    /// The remaining members by the epoch they are in.
    fn branches(&self, t: &Tree) -> BTreeMap<EpochId, Vec<usize>> {
        let mut out: BTreeMap<EpochId, Vec<usize>> = BTreeMap::new();
        for i in 0..self.devs.len() {
            if self.arrived(t, i).is_some() {
                out.entry(self.devs[i].at.clone()).or_default().push(i);
            }
        }
        out
    }

    /// Is i's epoch on a branch that lost, by its own documents, to a rekey
    /// that does not remove it?
    fn lost_branch(&self, i: usize) -> bool {
        let d = &self.devs[i];
        d.tree.path_to(&d.at).windows(2).any(|w| d.tree.winner(&w[0]).is_some_and(|x| x.epoch() != w[1] && !x.removed.contains(&d.id)))
    }

    /// Left there without being told (it reads `current`): the case the `waiting` state closes.
    fn aside(&mut self, i: usize) -> bool {
        self.rebuild(i);
        !self.devs[i].hostile && self.devs[i].status == St::Active && self.lost_branch(i)
    }

    /// Device i is where its own documents put it, and no honest device gives
    /// it what would move it: the rekeys it lacks are held only by removed
    /// devices, or are of epochs it neither holds the key of nor is a member
    /// of (§13.6, "문서 건네기"). The main line over every document is no
    /// measure for it.
    fn out_of_reach(&mut self, t: &Tree, i: usize) -> bool {
        self.rebuild(i);
        let d = &self.devs[i];
        let given = |k: &String, doc: &Rekey| self.devs.iter().any(|x| !x.hostile && x.docs.contains_key(k) && (d.keys.contains(&tok(&doc.from)) || x.tree.is_member(&doc.from, &d.id)));
        let mut missing = self.all_docs.iter().filter(|(k, _)| !d.docs.contains_key(*k)).peekable();
        if d.hostile || missing.peek().is_none() || missing.any(|(k, doc)| given(k, doc)) {
            return false;
        }
        let own = choose(&d.tree, &d.id, &d.chain, &d.at, &d.stay);
        let all = self.global_choice(t, i);
        // It stays, or stops (waiting, removed, outvoted) above its epoch: it does not follow on.
        !matches!(decide(&d.tree, &d.id, &d.chain, &d.at, &d.stay), Decision::Follow { .. }) && (own.path != all.path || own.stop != all.stop)
    }

    fn done(&mut self) -> bool {
        let t = self.global_tree();
        let branches = self.branches(&t);
        (!branches.is_empty() || (0..self.devs.len()).any(|i| !self.devs[i].hostile && (self.stranded(i) || self.out_of_reach(&t, i))))
            && branches.iter().all(|(last, rem)| {
                rem.iter().all(|&i| self.settled(i) && self.devs[i].intents.is_empty() && self.devs[i].to_admit.is_empty())
                    // Not on a branch of a removed device's rekey: it forges the users' dots
                    // there, so their replicas collide and may never agree (`check_branch`).
                    && (self.attack_docs.contains_key(&last.id) || rem.windows(2).all(|w| self.devs[w[0]].rep.vector() == self.devs[w[1]].rep.vector()))
            })
            // (A device at a contest waits for its user's answer, a stranded one too: either
            // side has its base.)
            && (0..self.devs.len()).all(|i| self.devs[i].hostile || self.devs[i].status != St::Contested && (self.arrived(&t, i).is_some() || self.out(&t, i) || self.refused(i) || self.stranded(i) && !self.can_be_told(i) || self.out_of_reach(&t, i)))
    }

    /// Device i is not where the documents put it, and no honest member that
    /// arrived takes it back: the rule treats it as disconnected, as its
    /// introducer is removed on every branch they know. Either it waits to be
    /// admitted (a rekey was issued without it, concurrently with its pairing
    /// by the device the rekey removes), or it never met them, was paired in
    /// an epoch only removed devices live in, and nobody that could tell it
    /// is in a room with it. Such a device cannot be told from a thief's, so
    /// the apps refuse its `다시 연결` (§13.7) and its user pairs it as new.
    /// Where the members know a contest only in part (the other side's rekeys
    /// are held by removed devices alone), the global documents cannot say
    /// `removed` for it.
    fn refused(&mut self, i: usize) -> bool {
        if self.devs[i].hostile || matches!(self.devs[i].status, St::Contested | St::Removed) {
            return false;
        }
        let t = self.global_tree();
        if self.arrived(&t, i).is_some() {
            return false;
        }
        let helpers: Vec<usize> = (0..self.devs.len()).filter(|&k| k != i && self.devs[k].status == St::Active && self.arrived(&t, k).is_some()).collect();
        if helpers.is_empty() {
            // Nobody arrived to take it back, because the members are all stranded.
            return (0..self.devs.len()).any(|k| k != i && !self.devs[k].hostile && self.stranded(k));
        }
        helpers.into_iter().all(|k| !self.accepts(k, i))
    }

    /// Is this device out of the library for good: removed, or outvoted
    /// (alone on a losing branch)? Also one that believes so from the
    /// documents it has, when the others never reach it any more (and no
    /// member re-paired it).
    fn out(&self, t: &Tree, i: usize) -> bool {
        let ch = self.global_choice(t, i);
        let d = &self.devs[i];
        ch.stop == "removed" || ch.outvoted.is_some() || d.status == St::Removed && d.docs.len() < self.all_docs.len()
    }

    fn final_checks(&mut self) {
        self.quiesce();
        let t = self.global_tree();
        let branches = self.branches(&t);
        for i in 0..self.devs.len() {
            if self.aside(i) {
                self.stats.aside += 1;
                fail!(self, "dev {i} is left on a branch that lost without being told, at {:?}", self.devs[i].at);
            }
        }
        self.stats.split += (branches.len() > 1) as u64;
        for i in 0..self.devs.len() {
            if self.devs[i].hostile || self.out(&t, i) || !self.stranded(i) {
                continue;
            }
            let why = self.why_stranded(&t, i);
            if trace() {
                eprintln!("dev {i} is stranded at {:?}: {why:?}", self.devs[i].at);
            }
            match why {
                Some(Stranded::Attacker) => self.stats.stranded_attacker += 1,
                Some(Stranded::Untold) => self.stats.stranded_untold += 1,
                Some(Stranded::Reopened) => self.stats.stranded_reopened += 1,
                Some(Stranded::Expired) => self.stats.stranded_expired += 1,
                None => fail!(self, "dev {i} is stranded at {:?} for no listed reason", self.devs[i].at),
            }
        }
        for (last, rem) in &branches {
            self.check_branch(&t, last, rem);
        }
        self.check_routes(&t);
    }

    /// The same documents and the same answers lead to the same place
    /// (Lean `route_det`, `same_epoch`); contests end as §13.6 says.
    fn check_routes(&self, t: &Tree) {
        let arrived: Vec<(usize, Vec<EpochId>)> = (0..self.devs.len()).filter_map(|i| self.arrived(t, i).map(|p| (i, p))).collect();
        for (i, path) in &arrived {
            // The sides i took, as answers.
            let sides: Answers = path.windows(2).filter(|w| t.contested(&w[0])).map(|w| (w[0].id.clone(), w[1].id.clone())).collect();
            // Any member of every epoch there (i itself too), from scratch
            // with those answers, gets there.
            for (j, _) in &arrived {
                let d = &self.devs[*j];
                if i != j && !path[1..].iter().all(|e| t.is_member(e, &d.id)) {
                    continue;
                }
                let ch = choose(t, &d.id, &d.chain, &EpochId::genesis(), &sides);
                if ch.path != *path {
                    fail!(self, "dev {j} with the answers of dev {i} goes to {:?} ({}), not {path:?}", ch.path, ch.stop);
                }
            }
            // An answer that keeps me is where I am.
            for w in path.windows(2).filter(|w| t.contested(&w[0])) {
                if let Some(a) = self.devs[*i].stay.get(&w[0].id) {
                    let keeps = t.node(&w[0]).unwrap().children.contains(a) && t.nodes[a].members.contains_key(&self.devs[*i].id);
                    if keeps && *a != w[1].id {
                        fail!(self, "dev {i} answered {a} at {:?} and is below {}", w[0], w[1].id);
                    }
                }
            }
        }
        // Mutual removals are contests: neither rekey is ever followed by
        // rank, and each of the two keeps its own unless its user switched.
        for (a, b, e, da, db) in &self.mutual {
            for (m, own) in [(a, da), (b, db)] {
                if !t.barred(own) {
                    fail!(self, "mutual removal at {e:?}: {own} is not barred");
                }
                let i = self.dev_of(m);
                let Some((_, path)) = arrived.iter().find(|x| x.0 == i) else { continue };
                let Some(k) = path.iter().position(|x| x == e).filter(|_| t.contested(e)) else { continue };
                let d = &self.devs[i];
                if !d.stay.contains_key(&e.id) && !d.moved_off.contains(&e.id) && path.get(k + 1).is_none_or(|x| x.id != *own) {
                    fail!(self, "mutual removal at {e:?}: dev {i} left its own branch {own} unasked: {path:?}");
                }
            }
        }
        // What a removed device issued is barred, whatever it removes.
        for (doc, x) in &self.attack_docs {
            if !t.barred(doc) {
                fail!(self, "the rekey {doc} of removed device {x} is not barred");
            }
        }
    }

    /// The members `rem` of the epoch `last`, the end of one branch.
    fn check_branch(&mut self, t: &Tree, last: &EpochId, rem: &[usize]) {
        let r0 = rem[0];
        // Users who followed a removed device's rekey (their answer at a
        // contest) share an epoch with it: it writes under their dots, so
        // replicas can differ there (the engine reports Diverged) and edits be
        // lost. What other removed devices may not see or write still holds.
        // The same where the other side of a contest removed a device that is
        // still a member of this branch (its own rekey was barred): its users
        // share the epoch with a removed device that forges their dots.
        let hostile_there = self.attack_docs.contains_key(&last.id) || self.devs.iter().any(|d| d.hostile && d.at == *last);
        for &i in rem[1..].iter().filter(|_| !hostile_there) {
            assert_eq!(self.devs[i].rep.digest(), self.devs[r0].rep.digest(), "seed {}: digests {r0} {i}", self.seed);
        }
        let keys_all: BTreeSet<String> = self.devs[r0].keys.clone();
        let v0 = merge::view(&self.devs[r0].rep, &BTreeSet::new(), Self::opener(&keys_all));
        assert!(v0.broken.is_empty(), "seed {}: broken {:?}", self.seed, v0.broken);
        for &i in rem[1..].iter().filter(|_| !hostile_there) {
            let vi = merge::view(&self.devs[i].rep, &BTreeSet::new(), Self::opener(&self.devs[i].keys));
            if vi != v0 {
                fail!(self, "merged views differ between {r0} and {i}");
            }
        }
        let path = t.path_to(last);
        // Each removed device: the cut of its removal on this branch.
        let mut removal_cut: BTreeMap<usize, VClock> = BTreeMap::new();
        let final_vers: Vec<(String, Version)> = self.devs[r0].rep.records().flat_map(|r| r.vers.iter().map(move |x| (r.id.clone(), x.clone()))).collect();
        // Removed devices: never the key of an epoch after their removal, nothing
        // they can open sealed after the removal's cut, nothing they wrote after it.
        for x in 0..self.devs.len() {
            if rem.contains(&x) {
                continue;
            }
            let id = self.devs[x].id.clone();
            // The epoch of this branch where x stopped being a member.
            let entries: BTreeSet<EpochId> = self.devs[x].entries.clone();
            let mem: Vec<bool> = path.iter().map(|e| t.is_member(e, &id) || entries.contains(e)).collect();
            // The last removal (a device left out and later re-admitted, by re-pairing,
            // gets the key ring of the whole path like any new device).
            let Some(k) = (1..path.len()).rev().find(|&k| mem[k - 1] && !mem[k] && !mem[k..].iter().any(|m| *m)) else { continue };
            let removed_from = path[k - 1].clone();
            let cut = t.node(&path[k]).unwrap().doc.as_ref().unwrap().cut.clone();
            removal_cut.insert(x, cut.clone());
            let xs = &self.devs[x].keys;
            // (A re-pairing on another branch gives the ring of the whole way
            // there, the epochs both branches share included.)
            let ring: BTreeSet<String> = path[k..].iter().filter(|e| entries.iter().any(|n| t.path_to(n).contains(e))).map(tok).collect();
            for e in &path[k..] {
                if xs.contains(&tok(e)) && !ring.contains(&tok(e)) {
                    fail!(self, "removed device {x} holds the key of epoch {e:?}");
                }
            }
            for (rid, v) in &final_vers {
                if xs.contains(&token_of(v)) && !ring.contains(&token_of(v)) && !cut.covers(&v.dot) {
                    fail!(self, "removed device {x} can open {rid} {} sealed after its removal", v.dot);
                }
            }
            let xids: BTreeSet<String> = self.devs[x].mine.keys().cloned().collect();
            // What x wrote that the issuer of its removal had not seen.
            let doc_k = t.node(&path[k]).unwrap().doc.as_ref().unwrap().id();
            let base = &self.base_stamps[&doc_k];
            let _ = (&removed_from, &xids);
            let post: BTreeSet<&String> = self.written.iter().filter(|w| w.0 == x && !cut.covers(&w.1)).map(|w| &w.2).collect();
            let post_stamps: BTreeSet<&String> = self.written.iter().filter(|w| w.0 == x).flat_map(|w| w.3.iter()).filter(|s| !base.contains(*s)).collect();
            // Nor any delete it made after that cut.
            for (_, dot, _, _) in self.hostile_tombs.iter().filter(|t| t.0 == x && !cut.covers(&t.1)) {
                for &i in rem {
                    if self.devs[i].rep.records().any(|r| r.tombs.contains(dot)) {
                        fail!(self, "device {i} holds tomb {dot} removed device {x} wrote after its cut");
                    }
                }
            }
            for (rid, v) in &final_vers {
                if post.contains(&v.v) {
                    fail!(self, "a version removed device {x} wrote after its cut is in the library: {rid} {}", v.dot);
                }
            }
            for (iid, it) in &v0.items {
                let doc = self.item(r0, iid).unwrap();
                let stamps: Vec<&String> = doc.h.values().chain(doc.tags.values().flat_map(|a| std::iter::once(&a.0).chain(a.1.iter()))).collect();
                if let Some(s) = stamps.into_iter().find(|s| post_stamps.contains(s)) {
                    fail!(self, "item {iid} ({}) holds a field removed device {x} wrote after its cut ({s})", it.name);
                }

            }
        }
        // Every edit of a remaining member is visible or superseded, unless a
        // delete came later (its record may be back through a concurrent edit).
        for (dev, rec, field, stamp, at_step) in &self.edits {
            // A delete by a device flagged hostile (removed by a rekey that later
            // lost) that the main line took before removing it is a delete too.
            let legit_hostile = self.hostile_tombs.iter().any(|h| h.2 == *rec && h.3 >= *at_step && removal_cut.get(&h.0).map_or(true, |c| c.covers(&h.1)));
            if hostile_there || !rem.contains(dev) || legit_hostile || self.deleted.get(rec).is_some_and(|ds| ds.range(at_step..).next().is_some()) {
                continue;
            }
            let have: Option<String> = if let Some(f) = field.strip_prefix("f.") {
                self.folder(r0, rec).map(|d| d.h.get(f).cloned().unwrap_or_default())
            } else if let Some(f) = field.strip_prefix("m.") {
                Some(self.meta(r0, rec).h.get(f).cloned().unwrap_or_default())
            } else {
                self.item(r0, rec).map(|d| {
                    if let Some(tg) = field.strip_prefix("tag:") {
                        d.tags.get(tg).map(|a| a.0.clone().max(a.1.clone().unwrap_or_default())).unwrap_or_default()
                    } else if let Some(f) = field.strip_prefix("folder:") {
                        d.folders.get(f).map(|a| a.0.clone().max(a.1.clone().unwrap_or_default())).unwrap_or_default()
                    } else {
                        d.h.get(field).cloned().unwrap_or_default()
                    }
                })
            };
            match have {
                Some(h) if h >= *stamp => {}
                Some(h) => fail!(self, "edit of remaining device {dev} lost: {rec} {field} {stamp} (now {h:?})"),
                // A follower's edit on a record the new base deleted is not replayed
                // (the log holds only its own fields): the delete wins there.
                None if self.deleted.contains_key(rec) || self.hostile_tombs.iter().any(|h| h.2 == *rec && removal_cut.get(&h.0).map_or(true, |c| c.covers(&h.1))) => {}
                // Its creator was removed before its creation reached the main line (§13.1).
                None if self.creator.get(rec).is_some_and(|c| !rem.contains(c)) => {}
                None => fail!(self, "record {rec} edited by remaining device {dev} ({field} {stamp}) is gone and nobody deleted it"),
            }
        }
        for &i in rem {
            assert!(self.devs[i].intents.is_empty(), "seed {}: dev {i} has pending intents", self.seed);
        }
    }
}

/// `decide`, as the engines call it (`gleanash_sync::decide_here`, which a core
/// test cannot depend on): a device does not move into an epoch only to stop
/// and ask there, with its room closed and nobody to send the base. It asks
/// where it is.
fn decide_here(t: &Tree, me: &str, chain: &[Card], at: &EpochId, stay: &Answers) -> Decision {
    let d = decide(t, me, chain, at, stay);
    if let Decision::Follow { to, .. } = &d {
        let mut c = choose(t, me, chain, at, stay);
        if c.stop == "contested" && c.path.last() == Some(to) {
            return Decision::Contested(c.contested.pop().unwrap());
        }
    }
    d
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|s| s.parse().ok()).unwrap_or(default)
}

/// The seeds one process runs. `list` (`MSIM_SEED_LIST=3,17,42`) names them. Otherwise
/// `seed0..seed0 + seeds`, and with `shard` = "i/n" (`MSIM_SHARD`, 1 <= i <= n) only every
/// n-th of those from the i-th: the n shards together run exactly the seeds of one process
/// (`tools/sweep.mjs` full splits the 300 seeds this way), interleaved so that each shard
/// gets a like share of slow and fast seeds.
fn pick_seeds(list: Option<&str>, shard: Option<&str>, seed0: u64, seeds: u64) -> Vec<u64> {
    if let Some(l) = list {
        return l.split(',').map(|s| s.trim().parse().unwrap_or_else(|_| panic!("MSIM_SEED_LIST: {s:?} is not a seed"))).collect();
    }
    let (i, n) = match shard {
        None => (1, 1),
        Some(s) => s.split_once('/').and_then(|(i, n)| Some((i.trim().parse::<u64>().ok()?, n.trim().parse::<u64>().ok()?))).filter(|&(i, n)| 1 <= i && i <= n).unwrap_or_else(|| panic!("MSIM_SHARD: {s:?} is not i/n with 1 <= i <= n")),
    };
    (seed0..seed0 + seeds).filter(|s| (s - seed0) % n == i - 1).collect()
}

#[test]
fn shards_run_the_same_seeds() {
    let all = pick_seeds(None, None, 1, 300);
    assert_eq!(all, (1..=300).collect::<Vec<u64>>());
    for n in 1..=7 {
        let mut union: Vec<u64> = (1..=n).flat_map(|i| pick_seeds(None, Some(&format!("{i}/{n}")), 1, 300)).collect();
        union.sort();
        assert_eq!(union, all, "{n} shards");
    }
    assert_eq!(pick_seeds(Some("17, 3"), Some("2/5"), 1, 300), vec![17, 3]);
}

#[test]
fn membership_simulation() {
    let seeds = env("MSIM_SEEDS", 60);
    let steps = env("MSIM_STEPS", 2500);
    let seed0 = env("MSIM_SEED0", 1);
    let picked = pick_seeds(std::env::var("MSIM_SEED_LIST").ok().as_deref(), std::env::var("MSIM_SHARD").ok().as_deref(), seed0, seeds);
    println!("seeds ({}): {picked:?}", picked.len());
    let seeds = picked.len() as u64;
    let mut total = Stats::default();
    let mut failed = vec![];
    // Seeds that end with a stranded device.
    let mut lost = vec![];
    let bounded = steps == 2500 && picked.iter().all(|s| (1..=300).contains(s));
    let quarters: BTreeSet<usize> = picked.iter().map(|s| (s.wrapping_sub(1) % 4) as usize).collect();
    for seed in picked {
        let mut w = World::new(seed);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            w.run(steps);
            w.final_checks();
            if std::env::var("MSIM_PRINT").is_ok() {
                for (last, rem) in w.branches(&w.global_tree()) {
                    println!("seed {seed} epoch {} {} remaining {:?} digest {}", last.n, last.id, rem, w.devs[rem[0]].rep.digest());
                }
            }
        }));
        let s = &w.stats;
        let stranded = [s.stranded_attacker, s.stranded_untold, s.stranded_reopened, s.stranded_expired];
        if stranded.iter().any(|n| *n > 0) {
            println!("seed {seed} stranded (attacker, untold, reopened, expired): {stranded:?}");
            lost.push(seed);
        }
        if run.is_err() {
            failed.push(seed);
            continue;
        }
        let s = w.stats;
        macro_rules! add {
            ($($f:ident),*) => { $( total.$f += s.$f; )* };
        }
        add!(forwards, forwards_sibling, sibling_refused, hostile_deletes, tomb_drops, writes, rekeys, concurrent, mutual, cascades, follows, moves, multi_hops, replays, replay_deletes, pending_replays, pairings, repairs, admits, forged, hostile_writes, guard_drops, collisions, old_room_contacts, doc_gossip, password_changes, password_resets, intents_reissued, intents_void, rotations, pruned, sup_removed, sup_issuer, sup_follower, on_top_of_removed, contests, answers, switches, attacks, counter_attacks, switch_checks, captured, split, stranded_attacker, stranded_untold, stranded_reopened, stranded_expired, aside, readmits, lost_repairs, froze, thawed, handed);
    }
    println!("{seeds} seeds x {steps} steps: {total:#?}");
    let stranded = [total.stranded_attacker, total.stranded_untold, total.stranded_reopened, total.stranded_expired];
    println!("stranded (attacker, untold, reopened, expired): {stranded:?}, in {} seeds: {lost:?}", lost.len());
    assert!(failed.is_empty(), "failing seeds: {failed:?}");
    if bounded {
        let table = &STRANDED_MAX[std::env::var("MSIM_NOATTACK").is_ok() as usize];
        let max: [u64; 4] = std::array::from_fn(|k| quarters.iter().map(|&q| table[q][k]).sum());
        assert!(stranded.iter().zip(max).all(|(n, m)| *n <= m), "more stranded devices (attacker, untold, reopened, expired) {stranded:?} than {max:?}");
    }
    if seeds >= 20 {
        assert!(total.rekeys > 0 && total.concurrent > 0 && total.mutual > 0 && total.moves > 0 && total.multi_hops > 0, "membership paths not exercised");
        assert!(total.contests > 0 && total.answers > 0 && total.switches > 0 && total.split > 0, "contests not exercised");
        if std::env::var("MSIM_NOATTACK").is_err() {
            assert!(total.attacks > total.counter_attacks && total.counter_attacks > 0 && total.captured > 0, "attacks of removed devices not exercised");
            assert!(total.switch_checks > 0, "removed_cannot_switch not exercised");
        }
        assert!(total.sup_removed > 0 && total.sup_issuer > 0 && total.sup_follower > 0 && total.on_top_of_removed > 0, "supersession scenarios not exercised");
        assert!(total.replays > 0 && total.forged > 0 && total.old_room_contacts > 0 && total.repairs > 0 && total.admits > 0 && total.password_changes > 0 && total.forwards > 0 && total.tomb_drops > 0 && total.forwards_sibling > 0 && total.sibling_refused > 0, "forwarding / tomb guard not exercised");
    }
}
