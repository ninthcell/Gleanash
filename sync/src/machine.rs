//! The sync state machine. See the crate docs for the interface; the rules:
//!
//! Records (§2.3–2.4, §4.4, §11):
//! - On `PeerUp` both sides send `Hello` (vector and checksum of the durable
//!   state, role). A hello showing more of my device id than I issued
//!   rotates the device id (§2.6-2).
//! - Deltas go out for my belief of the peer's vector: its hello, acks and
//!   the `vs` of its deltas, plus what I sent since (pipelined; the session
//!   is ordered and exactly-once, so the `for` precondition holds unless an
//!   apply failed, and then the receiver says hello again: re-hello on gap).
//! - `NeedFull` (the peer does not cover my tomb horizon) sends my listing
//!   instead; deltas to that peer wait until its ack covers the listing.
//!   The receiver fetches what it lacks (`full_want` / `full_data`), applies
//!   all at once, acks. `full_gone` restarts with `full_req`.
//! - After applying, once what was applied is durable (A1: hello and ack
//!   advertise only fsynced dots), ack with my vector and checksum to every
//!   connected peer (F1: a peer about to forward the same change sees I have
//!   it). Equal vectors with different checksums: a full reconcile
//!   (`full_req`), every time it is seen, at most once per back-off (2 s
//!   doubling to 10 min per peer). A listing carries the sender's checksum. A
//!   receiver that ends a full reconcile with the sender's vector and another
//!   checksum either lacks versions the listing names (lost here: it fetches
//!   them and takes them back, `restore_lost`: the repair is a union, A7) or
//!   holds exactly the listing's versions: then the same versions differ in
//!   content and the peer is reported `Diverged` (loud until the connection to
//!   it is made again: the flag is per `Peer`; `Status.diverged` stays). It
//!   never asks the other side to drop what it lost (the old `again`
//!   listing; one received from an older peer is taken as a union too).
//! - Catch-up (F2): a large first delta to a peer goes out at once only on
//!   a direct path (after a short random wait), else after a longer wait; the
//!   receiver takes one catch-up at a time, holds the others (`ack.hold`) and
//!   drops a second one that still comes (it says hello again afterwards).
//! - After a local commit deltas go out at once; after applying a peer's
//!   delta, every peer gets one after 100–300 ms of jitter. A peer's ack or
//!   delta arriving first raises my belief of its vector and the forward
//!   comes out empty and is skipped (§4.4 de-duplication).
//! - Nothing is exposed before it is durable: the host's gate answers
//!   `NotDurable`, the engine asks for a flush and continues on `Durable`.
//!
//! Blobs: see `dispatch` (requester) and `pump` (sender).
//! A received blob is checked by the host with the item's file key before it
//! is put in place (`FinishBlob` → `BlobStored {verdict}`); `blob_have`
//! goes out only after that, `verified` only for a copy that opened. An
//! archive answers a `blob_offer` for a file it holds only after checking
//! that copy again (`VerifyBlob`). Only verified acknowledgments from an
//! archive, naming the file key the cache's own record has, let a cache drop
//! its copy (`may_evict`, A11); they are withdrawn when that archive says it
//! is a cache now or is no longer a member (A6, A12). And only while this
//! device has seen one of the archives that acknowledged it alive recently
//! (`Config::archive_seen_ms`, its own wall clock), or two archives did: a
//! cache cannot tell a dead archive from an absent one (OBLIGATIONS N2).

use crate::*;
use gleanash_core::wire::{delta_messages_owned, listing_messages_owned, Assembled, Assembler, HeldAck, WHO_HAS_IDS};
use gleanash_core::Error as CoreError;
use gleanash_core::member::{card_index, may_readmit, Answers,Card, CardHash, DocSet, Tree, AdmitRef, RekeyRef};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const PROTO: u32 = 1;
/// Dots per `full_want` message.
const WANT_DOTS: usize = 4000;
/// Ids per `blob_offer` message.
const OFFER_IDS: usize = 2000;
/// Most acknowledgements one `held_by` may add, and the most entries in the
/// vector it carries (a broken peer cannot grow the state without bound).
const HELD_ACKS_MAX: usize = 20_000;
const HELD_V_MAX: usize = 4096;
/// Minimum gap between two hellos to one peer after gaps / broken deltas.
const REHELLO_MS: u64 = 2000;
/// How often a machine waiting for disk space looks again.
const SPACE_POLL_MS: u64 = 2000;
/// Retry a refused chunk after this.
const BLOCKED_MS: u64 = 10;
/// Back-fill entries examined per dispatch beyond the ones placed.
const SCAN: usize = 256;
/// A rescan that finds at most this many blobs newly missing puts them ahead of the back-fill
/// backlog (a photo just added, a handful of edits); a larger find (a first sync, a big import)
/// is a backlog itself and queues behind it.
const FRESH_FRONT: usize = 64;
/// A state save that only records more of what is already counted
/// conservatively (acknowledgements received, an archive's new pins, which a
/// demotion would pin anyway) waits longer when the state is large:
/// about this many bytes of saved JSON per second, never longer than
/// `SAVE_MAX_MS`.
const SAVE_BYTES_PER_S: u64 = 256 * 1024;
const SAVE_MAX_MS: u64 = 30_000;
/// Offered originals are not wanted beyond this many outstanding wants.
const MAX_WANTS: usize = 500_000;
/// `full_want` messages waiting to be answered per peer.
const MAX_OWED: usize = 4096;
/// Largest file accepted from a peer: originals, previews.
pub const MAX_ORIGINAL: u64 = 4 << 30;
pub const MAX_PREVIEW: u64 = 64 << 20;
/// Back-off between full reconciles to repair a checksum mismatch with one
/// peer: the first at once, then from this doubling up to the maximum.
const REPAIR_MIN_MS: u64 = 2_000;
const REPAIR_MAX_MS: u64 = 600_000;
/// Documents taken from one `docs` message, and remembered as seen.
const MAX_DOCS_MSG: usize = 64;
const MAX_SEEN_DOCS: usize = 16_384;
/// Documents held until the cards they name arrive, and the cards kept for
/// them (docs/PQC_DESIGN.md §4.2: a document whose cards are missing waits,
/// as if it had not arrived).
const MAX_PENDING_DOCS: usize = 256;
const MAX_PENDING_CARDS: usize = 1024;
/// While an archive stays connected, its sighting is written down again at
/// least this often (at most a quarter of the window), so a crash during a
/// long session does not leave an old one behind.
const SEEN_REFRESH_MS: u64 = 3_600_000;
const DAY_MS: u64 = 24 * 3600 * 1000;
/// Range streams (`blob_range`, B'1) take their ids from here up, whole-file
/// streams from 1 below it: the requester tells them apart by the id.
const RANGE_STREAM_BASE: u32 = 1 << 31;
/// Range streams one peer may have at once (their own cap, so a full queue of
/// whole-file streams cannot refuse a preview).
const RANGE_SERVE_MAX: usize = 4;

fn admit_key(a: &Admit) -> String {
    format!("{}:{}:{}", a.epoch.id, a.member_id(), a.by())
}

/// (item id, original?) — `BlobKind` has no ordering.
type Key = (String, bool);

fn key(id: &str, kind: BlobKind) -> Key {
    (id.to_string(), kind == BlobKind::Original)
}
fn kind_of(k: &Key) -> BlobKind {
    if k.1 {
        BlobKind::Original
    } else {
        BlobKind::Thumb
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WantAt {
    Queued,
    Flight(String),
    Parked(u64),
    Finishing,
}

/// Which of a peer's request slots a want in flight is counted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    /// The user slots (`Config::user_slots`).
    User,
    /// The one slot of the focus original, besides the user slots.
    Focus,
    /// The back-fill slots; also what a user request taken to the
    /// background (`Input::FocusOriginal`) is counted in.
    Bg,
}

#[derive(Debug)]
struct Want {
    user: bool,
    backfill: bool,
    at: WantAt,
    since: u64,
    /// Peers that answered "missing" since the want was last parked.
    tried: BTreeSet<String>,
    /// Peers that offered it (`blob_offer`): it is only there.
    offered_by: BTreeSet<String>,
    fails: u32,
    /// The peer's slot it is counted in while in flight.
    slot: Slot,
    /// A user request that `Input::FocusOriginal` took to the background: it
    /// goes on like a user request would (it is not a back-fill want, so the
    /// rescan does not drop it; a tunnel may carry it).
    kept: bool,
    /// The request was sent again from this offset while in flight (its old
    /// stream's `blob_start` may still be on the way): a start at this offset
    /// that is behind the part is that old stream's twin, see `blob_start`.
    renew: Option<u64>,
    /// Parked because the only holders are behind a tunnel (wake on Direct).
    tunnel: bool,
    noted: bool,
    /// `BlobWaitingDirect` already sent for this wait.
    direct_noted: bool,
    /// Parked because storing it failed for lack of room: woken by room, not by a timer.
    no_space: bool,
    /// `BlobNoSpace` already sent for this request.
    space_noted: bool,
}

#[derive(Debug)]
struct Recv {
    key: Key,
    total: u64,
    next: u64,
    since: u64,
    /// Bytes below this offset are in the part already (a new stream that
    /// began behind it): they are taken and not written again.
    skip: u64,
}

/// A `WantRange` in progress (requester side), one per (blob, offset).
#[derive(Debug)]
struct RangeReq {
    len: u64,
    /// Who was asked last.
    peer: String,
    /// Peers that said no (or went away) for this range.
    tried: BTreeSet<String>,
    /// Once the holder answered: its stream, the next offset expected, the
    /// end (`min(offset + len, total)`) and the file's length.
    stream: Option<u32>,
    next: u64,
    end: u64,
    total: u64,
    since: u64,
}

#[derive(Debug)]
struct Serve {
    stream: u32,
    key: Key,
    user: bool,
    total: u64,
    /// The last byte + 1 this stream sends: `total` for a whole-file stream,
    /// the end of the range for a range stream.
    limit: u64,
    /// A range stream (B'1): the offset it was asked for.
    range: Option<u64>,
    next: u64,
    reading: bool,
    started: bool,
}

#[derive(Debug)]
struct Held {
    stream: u32,
    offset: u64,
    data: Vec<u8>,
}

#[derive(Debug)]
struct FullIn {
    listing: Listing,
    asked: usize,
    answered: usize,
    fetched: Vec<Record>,
    since: u64,
    /// The sender's checksum with the listing.
    digest: String,
    /// A repair at equal vectors: the fetched versions are taken back
    /// (`restore_lost`), nothing is dropped (A7).
    union: bool,
}

/// A held blob being checked again (`VerifyBlob`): who to tell.
#[derive(Debug, Default)]
struct Check {
    tell: BTreeSet<String>,
    /// Every ready peer (an unverified original became verifiable).
    all: bool,
}

#[derive(Debug)]
struct Peer {
    device: String,
    kind: String,
    path: Path,
    role: Option<Role>,
    hello: bool,
    ignored: bool,
    /// Last vector the peer itself showed (hello, ack, delta `vs`).
    conf_v: VClock,
    /// `conf_v` plus what I sent since: the `for` of my next delta.
    opt_v: VClock,
    /// When to send it a delta (None: nothing pending).
    dirty_at: Option<u64>,
    /// My listing is out; deltas wait until an ack covers this.
    full_out: Option<VClock>,
    listing_due: bool,
    listing_again: bool,
    asm: Assembler,
    asm_since: Option<u64>,
    full_in: Option<FullIn>,
    owe_fetch: VecDeque<Vec<Dot>>,
    rehello_at: Option<u64>,
    /// The `digest` and `again` of the `full_end` being assembled.
    end_digest: String,
    end_again: bool,
    /// Repairs of a checksum mismatch: how many, when the next may start,
    /// one requested and its listing not here yet.
    repairs: u32,
    last_repair: u64,
    repair_at: Option<u64>,
    repairing: bool,
    diverged: bool,
    // serving blobs
    serve: Vec<Serve>,
    next_stream: u32,
    next_range_stream: u32,
    /// The peer's `hello` said it answers `blob_range`.
    range: bool,
    rr: usize,
    reads: usize,
    /// Chunks the transport did not take (window full), in order.
    held: VecDeque<Held>,
    blocked_until: u64,
    resent_at: u64,
    // requesting blobs
    w_user: usize,
    w_bf: usize,
    /// The focus original's own slot (0 or 1).
    w_focus: usize,
    offered: BTreeSet<String>,
    /// The peer's `hello` said `heard`: it answers `who_has` and may ask it.
    heard: bool,
    /// Ids asked of it with `who_has` this session (an answer is taken only
    /// for these; also what is not asked twice).
    asked: BTreeSet<String>,
    /// A `who_has` went out this session (the first one may carry no id: it
    /// still brings the archives' vector).
    who_sent: bool,
    // fetch_url served for this peer
    fetch_q: VecDeque<(u64, String, String)>,
    fetch_running: BTreeSet<u64>,
    bytes_in: u64,
    bytes_out: u64,
    // membership (§13)
    /// Only documents with this peer (it or this engine lingers here).
    docs_only: bool,
    epoch: EpochId,
    chain: Chain,
    /// `who()` of `device` and `chain`.
    who: String,
    docs_sent: BTreeSet<String>,
    admits_sent: BTreeSet<String>,
    /// Cards carried to this peer in this session (each once), and the cards
    /// this peer carried to us: the sender counts on the receiver keeping
    /// them for the session (bounded; only cards a document named).
    cards_sent: BTreeSet<CardHash>,
    cards_rx: BTreeMap<CardHash, Card>,
    admit_asked: bool,
    // catch-up (F2)
    /// A large first delta was put off once (its wait is over when due).
    catchup_waited: bool,
    /// The receiver asked to hold deltas until then (`ack.hold`).
    hold_until: Option<u64>,
    /// Receiver: this peer's concurrent catch-up is being dropped (its
    /// pieces ignored until its end); say hello again once mine is in.
    skip: bool,
    rehello_after: bool,
    /// A transfer from it outgrew the assembler (D3): no more replica sync
    /// with it this session.
    too_large: bool,
    /// The vector my last hello or ack to it showed.
    shown_v: VClock,
}

impl Peer {
    fn new(device: String, kind: String, path: Path) -> Peer {
        Peer {
            who: Peer::who_of(&device, &vec![]),
            device,
            kind,
            path,
            role: None,
            hello: false,
            ignored: false,
            conf_v: VClock::new(),
            opt_v: VClock::new(),
            dirty_at: None,
            full_out: None,
            listing_due: false,
            listing_again: false,
            asm: Assembler::new(),
            asm_since: None,
            full_in: None,
            owe_fetch: VecDeque::new(),
            rehello_at: None,
            end_digest: String::new(),
            end_again: false,
            repairs: 0,
            last_repair: 0,
            repair_at: None,
            repairing: false,
            diverged: false,
            serve: vec![],
            next_stream: 1,
            next_range_stream: RANGE_STREAM_BASE,
            range: false,
            rr: 0,
            reads: 0,
            held: VecDeque::new(),
            blocked_until: 0,
            resent_at: 0,
            w_user: 0,
            w_bf: 0,
            w_focus: 0,
            offered: BTreeSet::new(),
            heard: false,
            asked: BTreeSet::new(),
            who_sent: false,
            fetch_q: VecDeque::new(),
            fetch_running: BTreeSet::new(),
            bytes_in: 0,
            bytes_out: 0,
            docs_only: false,
            epoch: EpochId::default(),
            chain: vec![],
            docs_sent: BTreeSet::new(),
            admits_sent: BTreeSet::new(),
            cards_sent: BTreeSet::new(),
            cards_rx: BTreeMap::new(),
            admit_asked: false,
            catchup_waited: false,
            hold_until: None,
            skip: false,
            rehello_after: false,
            too_large: false,
            shown_v: VClock::new(),
        }
    }
    /// Ready for replica data and files.
    fn ready(&self) -> bool {
        self.hello && !self.ignored && !self.docs_only && !self.too_large
    }
    /// Who acknowledges (A12): its member id when it showed a chain, else
    /// its device id.
    ///
    /// Kept in `who`: the member id hashes a 2.6 KB key, and the
    /// engine asks for it per peer on every call. Change `device` and `chain`
    /// only through `set_device` and `set_chain`.
    fn who(&self) -> &str {
        debug_assert_eq!(self.who, Peer::who_of(&self.device, &self.chain), "who out of date");
        &self.who
    }
    fn who_of(device: &str, chain: &Chain) -> String {
        match chain.last() {
            Some(c) => format!("m:{}", c.id()),
            None => format!("d:{device}"),
        }
    }
    fn set_device(&mut self, device: String) {
        if self.chain.is_empty() {
            self.who = Peer::who_of(&device, &self.chain);
        }
        self.device = device;
    }
    fn set_chain(&mut self, chain: Chain) {
        if chain.last().map(|c| &c.sign) != self.chain.last().map(|c| &c.sign) {
            self.who = Peer::who_of(&self.device, &chain);
        }
        self.chain = chain;
    }
    fn archive(&self) -> bool {
        self.role == Some(Role::Archive)
    }
    /// The counter of one kind of request slot.
    fn slots(&mut self, s: Slot) -> &mut usize {
        match s {
            Slot::User => &mut self.w_user,
            Slot::Focus => &mut self.w_focus,
            Slot::Bg => &mut self.w_bf,
        }
    }
    fn take_slot(&mut self, s: Slot) {
        *self.slots(s) += 1;
    }
    fn free_slot(&mut self, s: Slot) {
        let n = self.slots(s);
        *n = n.saturating_sub(1);
    }
}

pub struct Machine {
    cfg: Config,
    now: u64,
    /// This device's wall clock at the last input ([`Host::wall_ms`], else
    /// `now`). Not made monotonic: a clock that went back must not keep an
    /// old sighting fresh.
    wall: u64,
    /// Who acknowledged any original (the keys of every `acks` entry).
    ack_whos: BTreeSet<String>,
    rng: u64,
    device: String,
    lib: String,
    out: Vec<Action>,
    peers: BTreeMap<String, Peer>,
    wants: BTreeMap<Key, Want>,
    user_q: VecDeque<Key>,
    bf_q: VecDeque<Key>,
    /// Back-fill originals of items the host cannot read ([`Host::readable`]):
    /// asked for once `bf_q` is empty. A rescan puts them back for another look.
    bf_later: VecDeque<Key>,
    /// The original the user looks at ([`Input::FocusOriginal`]).
    focus: Option<String>,
    next_unpark: Option<u64>,
    incoming: BTreeMap<(String, u32), Recv>,
    /// Ranges asked for with `WantRange` (B'1): memory-only, apart from the
    /// whole-file downloads (`wants`, `incoming`).
    ranges: BTreeMap<(Key, u64), RangeReq>,
    /// Who sent a blob being finished (for its `blob_have`).
    finishing: BTreeMap<Key, String>,
    /// Held blobs being checked again (`VerifyBlob`).
    checks: BTreeMap<Key, Check>,
    /// Held blobs whose last check said `Unknown` (this session).
    unverified: BTreeSet<Key>,
    /// Blobs this call told the host to drop (`DropBlob`): the host still
    /// has them until it carries out the actions, so they are not counted
    /// as held while wants are placed or dropped.
    dropped: BTreeSet<Key>,
    rescan_at: Option<u64>,
    state: SyncState,
    ///
    /// Direct knowledge only: what an archive told this device itself. It
    /// decides what is offered and served; what is shown is `shown_only`.
    local_only: BTreeSet<String>,
    /// What is shown as "only on this device" ([`Status::local_only`]):
    /// `local_only` minus what other devices say archives hold (`held_by`).
    shown_only: BTreeSet<String>,
    /// Of `shown_only`: items whose record itself has a version no archive
    /// has shown it has (the rest are there only for their original).
    local_records: BTreeSet<String>,
    /// Of `local_only`: items whose record has a version not covered by
    /// `safe_v` alone (hearsay left out): the direct counterpart of
    /// `local_records`, for the per-id recount.
    direct_records: BTreeSet<String>,
    /// [`Status::local_edits`] and [`Status::local_originals`].
    local_edits: BTreeSet<String>,
    local_originals: BTreeSet<String>,
    /// Own writes not on an archive (A13, `Status::local_writes`).
    local_writes: u64,
    /// The store refused a change for lack of space: wait for room, then
    /// hello every peer again.
    space_wait: bool,
    /// A file did not fit (or none fits now): no file is requested until
    /// [`Host::file_space_ok`] says there is room, and the wants parked for
    /// lack of room wake then. The replica keeps receiving.
    file_wait: bool,
    /// Own-edit log entries the host has not replayed after a follow (G6).
    pending_edits: u64,
    lo_at: Option<u64>,
    /// The next local-only recount is a full one (`lo_soon`); otherwise only
    /// `lo_acked` changed.
    lo_full: bool,
    /// Ids a verified acknowledgement was received for since the last
    /// recount: only they can leave the local-only set because of it.
    lo_acked: BTreeSet<String>,
    save_at: Option<u64>,
    /// Bytes of the last saved state (sets how long a growing save waits).
    save_len: u64,
    /// The device id the last save was made under (its `mine` holds it): an
    /// archive's acknowledgement under an id not saved yet waits for a save,
    /// or a crash would forget the id and hearsay about it would count here
    /// as another archive's word.
    saved_device: Option<String>,
    fetch_waiting: BTreeMap<u64, String>,
    flush_asked: bool,
    ticking: bool,
    /// When this engine rotated the device id for the relay's `dup` and for a
    /// peer's hello claiming more of its dots than it made, within the last
    /// [`Config::rotate_window_ms`] (memory only, each counted apart).
    rot_dup: VecDeque<u64>,
    rot_hello: VecDeque<u64>,
    /// Over the limit the main relay is left alone until this time (`dup`
    /// again would only repeat; the transport waits for a `Reconnect`).
    relay_rest_until: Option<u64>,
    /// Peers (transport peer ids and hello device ids) that claimed too many
    /// of this device's dots over the limit: not taken until the time.
    shunned: BTreeMap<String, u64>,
    /// Number of `handle` calls (starts at 1).
    calls: u64,
    stats: MachineStats,
    last_error: Option<String>,
    diverged: bool,
    // membership (§13)
    me: Option<(MemberId, Chain, EpochId)>,
    /// The user's answers at contested epochs ([`Input::Answers`]).
    answers: Answers,
    tree: Tree,
    rekeys: Vec<Rekey>,
    admits: Vec<Admit>,
    /// Documents already reported (valid or not), so a peer repeating them
    /// does not make the host verify them again.
    seen_docs: BTreeSet<String>,
    /// Documents from peers whose cards have not all arrived (bounded), and
    /// the cards received for them.
    pending_docs: Vec<Result<RekeyRef, AdmitRef>>,
    pending_cards: BTreeMap<CardHash, Card>,
    /// A valid rekey from this room's epoch is known: no more replica sync here.
    closed: bool,
    decision: Option<Decision>,
    base_cut: Option<VClock>,
    base_noted: bool,
    /// Join of the vectors applied and not acknowledged yet: the acks go
    /// out once the hello vector (durable) covers it (A1).
    ack_need: Option<VClock>,
    /// Receiver side of F2: the peer whose catch-up is being taken, and when
    /// the others were last asked to hold.
    catchup_from: Option<String>,
    hold_sent_at: u64,
    /// Bytes held for incomplete deltas and listings, at most (F2 bench).
    pub peak_assembled: usize,
}

impl Machine {
    /// `state`: the last [`Action::SaveState`] JSON, if any.
    pub fn new(mut cfg: Config, host: &dyn Host, state: Option<&str>) -> Machine {
        if cfg.serve_frozen {
            // A frozen replica is no archive (it takes nothing and is deleted
            // later) and fetches nothing for others.
            cfg.role = Role::Cache;
            cfg.can_fetch = false;
        }
        let h = host.hello();
        let save_len = state.map_or(0, |s| s.len() as u64);
        let state: SyncState = state.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        let rng = cfg.seed ^ 0x9e37_79b9_7f4a_7c15;
        let lib = h.lib.clone();
        let wall = host.wall_ms().unwrap_or(0);
        let ack_whos = state.acks.values().flat_map(|m| m.keys().cloned()).collect();
        let mut m = Machine {
            cfg,
            now: 0,
            wall,
            ack_whos,
            rng,
            device: h.device,
            out: vec![],
            peers: BTreeMap::new(),
            wants: BTreeMap::new(),
            user_q: VecDeque::new(),
            bf_q: VecDeque::new(),
            bf_later: VecDeque::new(),
            focus: None,
            next_unpark: None,
            incoming: BTreeMap::new(),
            ranges: BTreeMap::new(),
            finishing: BTreeMap::new(),
            checks: BTreeMap::new(),
            unverified: state.unverified.iter().map(|id| (id.clone(), true)).collect(),
            dropped: BTreeSet::new(),
            rescan_at: Some(0),
            state,
            local_only: BTreeSet::new(),
            shown_only: BTreeSet::new(),
            local_records: BTreeSet::new(),
            direct_records: BTreeSet::new(),
            local_edits: BTreeSet::new(),
            local_originals: BTreeSet::new(),
            local_writes: 0,
            space_wait: false,
            file_wait: false,
            pending_edits: 0,
            lo_at: Some(0),
            lo_full: true,
            lo_acked: BTreeSet::new(),
            save_at: None,
            save_len,
            saved_device: None,
            fetch_waiting: BTreeMap::new(),
            flush_asked: false,
            ticking: false,
            rot_dup: VecDeque::new(),
            rot_hello: VecDeque::new(),
            relay_rest_until: None,
            shunned: BTreeMap::new(),
            calls: 0,
            stats: MachineStats::default(),
            last_error: None,
            diverged: false,
            me: None,
            answers: Answers::new(),
            tree: Tree::build(&lib, &[], &[], &BTreeSet::new()),
            rekeys: vec![],
            admits: vec![],
            seen_docs: BTreeSet::new(),
            pending_docs: vec![],
            pending_cards: BTreeMap::new(),
            closed: false,
            decision: None,
            base_cut: None,
            base_noted: false,
            ack_need: None,
            catchup_from: None,
            hold_sent_at: 0,
            peak_assembled: 0,
            lib,
        };
        let d = m.device.clone();
        if m.state.mine.contains(&d) && save_len > 0 {
            m.saved_device = Some(d.clone());
        }
        if m.state.mine.insert(d) {
            m.save_soon();
        }
        if m.state.seen_since == 0 && wall > 0 {
            m.state.seen_since = wall;
            m.save_soon();
        }
        // Started as a cache after being an archive (the role changed while
        // the engine was down, or a crash came before the demotion's save).
        m.pin_on_demotion(host);
        m.forget_fetched();
        m
    }

    pub fn stats(&self) -> &MachineStats {
        &self.stats
    }
    pub fn config(&self) -> &Config {
        &self.cfg
    }
    pub fn device(&self) -> &str {
        &self.device
    }
    pub fn state(&self) -> &SyncState {
        &self.state
    }
    /// Items whose record or original no archive peer has acknowledged, as
    /// far as this device knows, what other devices passed on (`held_by`)
    /// included: the set [`Status::local_only`] shows.
    pub fn local_only(&self) -> &BTreeSet<String> {
        &self.shown_only
    }
    /// The items no archive told this device itself it has (hearsay left
    /// out): what is offered to archives and what `serve_ok` lets a cache push
    /// over the tunnel. A superset of [`Machine::local_only`].
    pub fn local_only_direct(&self) -> &BTreeSet<String> {
        &self.local_only
    }
    /// Writes of this device no archive has shown it has (A13, as in [`Status`]).
    pub fn local_writes(&self) -> u64 {
        self.local_writes
    }
    /// A `cache` device may drop its copy of this original (§6): an archive
    /// acknowledged it with a verified `blob_have` whose copy opened with
    /// `fk`, the identity (`file_key_id`) of the key this device's own
    /// record of the item has (BlobsKey.lean `keyed_evict_safe`). Arriving
    /// from an archive is not enough (A11: the key may lose the merge).
    ///
    /// And one of the archives that acknowledged it for `fk` was seen alive
    /// recently by this device (connected now, or a session within
    /// [`Config::archive_seen_ms`] by this device's wall clock), or two
    /// archives did (OBLIGATIONS N2: a cache cannot tell a dead archive from
    /// an absent one). Judged at the wall
    /// clock of the last input; [`Machine::may_evict_at`] takes it.
    pub fn may_evict(&self, id: &str, fk: &str) -> bool {
        self.may_evict_at(id, fk, self.wall)
    }
    /// [`Machine::may_evict`] at wall-clock time `wall` (ms, [`Host::wall_ms`]).
    pub fn may_evict_at(&self, id: &str, fk: &str, wall: u64) -> bool {
        if fk.is_empty() || self.state.vouched.contains(id) || self.demotion_pending() {
            return false;
        }
        let Some(m) = self.state.acks.get(id) else { return false };
        let by: Vec<&String> = m.iter().filter(|(_, k)| *k == fk).map(|(w, _)| w).collect();
        !by.is_empty() && (by.iter().any(|w| self.archive_fresh(w, wall)) || distinct_archives(&by) >= 2)
    }
    /// Has this device seen the archive `who` alive recently: a session with
    /// it now, or one that ended within the window, dated by this device's
    /// clock and not after it (a clock that went back does not make an old
    /// sighting fresh: it does not count until the archive is seen again).
    fn archive_fresh(&self, who: &str, wall: u64) -> bool {
        self.peers.values().any(|p| p.ready() && p.archive() && p.who() == who) || self.state.seen.get(who).is_some_and(|s| s.at <= wall && wall - s.at < self.cfg.archive_seen_ms)
    }
    /// A session with the archive `peer` is going on (or just ended): write
    /// down that it was seen now. While connected, again at least hourly.
    fn saw_archive(&mut self, peer: &str, force: bool) {
        let Some(p) = self.peers.get(peer).filter(|p| p.hello && !p.ignored && !p.docs_only && p.archive()) else { return };
        let (who, device) = (p.who().to_string(), p.device.clone());
        let wall = self.wall;
        let every = SEEN_REFRESH_MS.min(self.cfg.archive_seen_ms / 4);
        let due = match self.state.seen.get(&who) {
            Some(s) => force || s.at > wall || wall - s.at >= every || s.device != device,
            None => true,
        };
        if due {
            self.state.seen.insert(who, ArchiveSeen { at: wall, device });
            self.save_soon();
        }
    }
    /// Archives whose acknowledgements here no longer count, clearly stale
    /// by this device's clock (for the user: why originals are kept).
    fn unseen_archives(&self, wall: u64) -> Vec<UnseenArchive> {
        if self.cfg.role != Role::Cache {
            return vec![];
        }
        let w = self.cfg.archive_seen_ms;
        self.ack_whos
            .iter()
            .filter(|who| !self.archive_fresh(who, wall))
            .filter_map(|who| {
                let (since, device) = match self.state.seen.get(who) {
                    Some(s) => (s.at, s.device.clone()),
                    None => (self.state.seen_since, who.strip_prefix("d:").unwrap_or("").to_string()),
                };
                (since > 0 && since <= wall && wall - since >= w).then(|| UnseenArchive { who: who.clone(), device, days: (wall - since) / DAY_MS })
            })
            .collect()
    }
    /// Acknowledged for the key the host's record names (any key if the host
    /// cannot tell): not local-only, not offered.
    fn acked_for(acks: &BTreeMap<String, BTreeMap<String, String>>, host: &dyn Host, id: &str) -> bool {
        let Some(m) = acks.get(id).filter(|m| !m.is_empty()) else { return false };
        match host.file_key(id) {
            Some(k) => m.values().any(|x| *x == k),
            None => true,
        }
    }
    /// A verified acknowledgement is about to go out (as an archive): pin
    /// it (A6). The pin itself is saved lazily:
    /// what a crash may lose, a demotion pins anyway (every live original
    /// held then, [`Self::pin_on_demotion`]). Only the mark that this device may have
    /// vouched (`archived`) must be durable before the first acknowledgement
    /// leaves, and so must the device id it goes out under (in `mine`: this
    /// device never takes hearsay about its own ids): saved at once, once,
    /// and again after a rotation (the host carries out actions in order, so
    /// the save goes before the send).
    fn vouch(&mut self, id: &str, kind: BlobKind, verified: bool) {
        if !(verified && kind == BlobKind::Original && self.cfg.role == Role::Archive) {
            return;
        }
        let new = self.state.vouched.insert(id.to_string());
        if !self.state.archived || self.saved_device.as_deref() != Some(self.device.as_str()) {
            // The mark, and the id the acknowledgement goes out under (after
            // a rotation: once per id).
            self.state.archived = true;
            self.save_now();
        } else if new {
            self.save_later();
        }
    }
    /// Not an archive, but the saved mark says it was one and its originals
    /// are not pinned yet ([`Self::pin_on_demotion`]).
    fn demotion_pending(&self) -> bool {
        self.cfg.role != Role::Archive && self.state.archived
    }
    /// A cache that was an archive (`archived`): pin every original held
    /// here ([`Host::held_originals`]: also those whose record is dead or was
    /// lost in a crash), then forget the mark, in one save. Pins
    /// already in `vouched` stay. Until that save is durable the mark stays on
    /// disk, so a crash before it repeats this at the next start; meanwhile
    /// the pins are in memory and `may_evict` is false for them.
    /// While the host's file index is not known yet the demotion waits (tried
    /// again on every call) and `may_evict` is false for every original.
    fn pin_on_demotion(&mut self, host: &dyn Host) {
        if !self.demotion_pending() || !host.blob_index_known() {
            return;
        }
        self.state.vouched.extend(host.held_originals());
        self.state.archived = false;
        self.save_now();
    }
    /// An archive vouches for what it holds, so others may have dropped theirs: where an original came from says nothing about
    /// where it still is, also when this device is a `cache` again later.
    fn forget_fetched(&mut self) {
        if self.cfg.role == Role::Archive && !self.state.fetched.is_empty() {
            self.state.fetched.clear();
            self.lo_soon();
            self.save_soon();
        }
    }
    /// Save the whole state now.
    fn save_now(&mut self) {
        self.save_at = None;
        let json = serde_json::to_string(&self.state).unwrap_or_default();
        self.save_len = json.len() as u64;
        self.saved_device = self.state.mine.contains(&self.device).then(|| self.device.clone());
        self.out.push(Action::SaveState { json });
    }
    /// Withdraw every acknowledgement by `who` (A6, A12).
    fn withdraw(&mut self, who: &str) {
        let mut changed = false;
        for m in self.state.acks.values_mut() {
            changed |= m.remove(who).is_some();
        }
        for m in self.state.heard.acks.values_mut() {
            changed |= m.remove(who).is_some();
        }
        self.ack_whos.remove(who);
        if changed {
            self.state.acks.retain(|_, m| !m.is_empty());
            self.state.heard.acks.retain(|_, m| !m.is_empty());
            self.lo_soon();
            self.save_soon();
        }
    }
    /// Withdraw the acknowledgements of members no longer in my epoch (cut
    /// or disconnected, §13).
    fn withdraw_non_members(&mut self) {
        let Some((_, _, at)) = self.me.clone() else { return };
        if !self.tree.node(&at).is_some_and(|n| n.doc.is_some()) {
            return; // epoch 0, or its rekey not here yet: no member list to judge by
        }
        if self.state.safe_at != at.key() {
            // A new member list: what was safe on archives no longer members
            // is not safe any more (relearned from the hellos and acks of the
            // archives of this epoch).
            self.state.safe_at = at.key().to_string();
            // Shown until an archive of this epoch is heard from (display only).
            self.state.recheck = !self.state.safe_v.is_empty();
            self.state.safe_v = VClock::new();
            self.lo_soon();
            self.save_soon();
        }
        if self.state.heard.at != at.key() {
            // Hearsay about the archives of an older member list goes the same way.
            self.state.heard.at = at.key().to_string();
            self.state.heard.v = VClock::new();
            self.lo_soon();
            self.save_soon();
        }
        let gone: BTreeSet<String> = self
            .state
            .acks
            .values()
            .chain(self.state.heard.acks.values())
            .flat_map(|m| m.keys())
            .chain(self.state.fetched.values())
            .filter(|w| w.strip_prefix("m:").is_some_and(|mid| !self.tree.is_member(&at, &mid.to_string())))
            .cloned()
            .collect();
        if self.state.fetched.values().any(|w| gone.contains(w)) {
            self.state.fetched.retain(|_, w| !gone.contains(w));
            self.lo_soon();
            self.save_soon();
        }
        for w in gone {
            self.withdraw(&w);
        }
    }

    /// Feed one input at time `now_ms` (any monotonic-enough ms clock).
    pub fn handle(&mut self, host: &mut dyn Host, now_ms: u64, input: Input) -> Vec<Action> {
        self.now = self.now.max(now_ms);
        self.wall = host.wall_ms().unwrap_or(self.now);
        if self.state.seen_since == 0 && self.wall > 0 {
            self.state.seen_since = self.wall;
            self.save_soon();
        }
        self.calls += 1;
        self.dropped.clear(); // the host carried out the last call's drops
        // A demotion found at the start waits for the host's file index.
        self.pin_on_demotion(host);
        match input {
            Input::PeerUp { peer, device, kind, path } => self.peer_up(host, peer, device, kind, path),
            Input::PeerDown { peer } => self.peer_down(&peer),
            Input::Path { peer, path } => self.path(host, &peer, path),
            Input::Message { peer, msg } => {
                if self.peers.contains_key(&peer) {
                    self.message(host, &peer, msg);
                }
            }
            Input::Blob { peer, stream, offset, data } => self.blob_in(host, &peer, stream, offset, data),
            Input::Duplicate => {
                // The relay's `dup` is a safety net (a copy that kept the
                // device marker), not needed for correctness: a few times an
                // hour, then the relay is left alone (§2.2-1). The transport
                // is parked until a `Reconnect`.
                if rotation_allowed(&mut self.rot_dup, self.now, self.cfg.rotate_limit, self.cfg.rotate_window_ms) {
                    match host.rotate() {
                        Ok(_) => self.check_device(host),
                        Err(e) => self.error(format!("device id rotation failed: {e}")),
                    }
                } else {
                    self.relay_rest_until = Some(self.now + self.cfg.rotate_window_ms);
                    self.note(Note::Status);
                }
            }
            Input::Changed => {
                for p in self.peers.values_mut() {
                    if p.ready() {
                        p.dirty_at = Some(self.now);
                    }
                }
                self.lo_soon();
                self.rescan_soon();
                self.send_due(host);
            }
            Input::Durable => {
                self.flush_asked = false;
                self.durable(host);
            }
            Input::Rotated => self.check_device(host),
            Input::Tick => self.ticking = true,
            Input::BlobRead { peer, stream, offset, data } => self.blob_read(host, &peer, stream, offset, data),
            Input::BlobRefused { peer, stream, offset, data } => {
                if let Some(p) = self.peers.get_mut(&peer) {
                    // Only for a stream still served (a stopped one is gone).
                    if p.serve.iter().any(|s| s.stream == stream) {
                        p.bytes_out = p.bytes_out.saturating_sub(data.len() as u64);
                        p.held.push_back(Held { stream, offset, data });
                        p.blocked_until = self.now + BLOCKED_MS;
                    }
                }
            }
            Input::BlobStored { id, kind, result, verdict, fk } => self.blob_stored(host, &id, kind, result, verdict, fk),
            Input::BlobChecked { id, kind, verdict, fk } => self.blob_checked(host, &id, kind, verdict, fk),
            Input::Recheck => {
                let ks: Vec<Key> = self.unverified.iter().filter(|k| !self.checks.contains_key(*k)).cloned().collect();
                for k in ks {
                    self.checks.insert(k.clone(), Check { tell: BTreeSet::new(), all: true });
                    self.out.push(Action::VerifyBlob { id: k.0.clone(), kind: kind_of(&k) });
                }
            }
            Input::BlobWriteFailed { id, kind, error } => {
                let k = key(&id, kind);
                self.incoming.retain(|_, r| r.key != k);
                self.error(format!("writing {id}: {error}"));
                self.out.push(Action::AbortBlob { id, kind });
                self.release(&k);
                if host.file_space_ok() {
                    self.park(&k, false);
                } else {
                    self.park_no_space(&k);
                }
            }
            Input::WantOriginal { id } => self.want(host, &id, BlobKind::Original, true),
            Input::FocusOriginal { id } => self.focus_original(host, id),
            Input::WantRange { id, kind, offset, len } => self.want_range(host, id, kind, offset, len),
            Input::WantPreviews { ids } => {
                for id in ids {
                    self.want(host, &id, BlobKind::Thumb, true);
                }
            }
            Input::FetchUrl { req, url, id } => self.fetch_url(req, url, id),
            Input::FetchDone { peer, req, error } => {
                if let Some(p) = self.peers.get_mut(&peer) {
                    if p.fetch_running.remove(&req) {
                        self.out.push(Action::Send { peer: peer.clone(), msg: Msg::FetchUrlDone { req, error } });
                        self.fetch_next(&peer);
                    }
                }
            }
            Input::SetRole { role } => {
                if role != self.cfg.role {
                    self.cfg.role = role;
                    // No longer an archive: pin what it holds before anything
                    // may be dropped (A6).
                    self.pin_on_demotion(&*host);
                    self.forget_fetched();
                    let peers: Vec<String> = self.peers.keys().cloned().collect();
                    for p in peers {
                        self.send_hello(host, &p);
                    }
                    self.rescan_soon();
                    self.note(Note::Status);
                }
            }
            Input::Identity { member, chain, epoch } => {
                let was = self.lingering();
                self.me = Some((member, chain, epoch));
                if self.lingering() && !was {
                    self.close_room();
                } else {
                    let peers: Vec<String> = self.peers.keys().cloned().collect();
                    for p in peers {
                        self.send_hello(host, &p);
                    }
                }
                self.membership_changed();
            }
            Input::Docs { rekeys, admits, ok } => self.set_docs(host, rekeys, admits, ok),
            Input::Answers { answers } => {
                self.answers = answers;
                self.membership_changed();
                let peers: Vec<String> = self.peers.keys().cloned().collect();
                for p in peers {
                    self.admit_check(&p);
                }
            }
            Input::BaseCut { cut } => {
                self.base_cut = cut;
                self.base_noted = false;
                self.check_base(host);
                self.note(Note::Status);
            }
            Input::PendingEdits { n } => {
                if n != self.pending_edits {
                    self.pending_edits = n;
                    self.recompute_local_only(host);
                    self.note(Note::Status);
                }
            }
        }
        if self.space_wait && host.space_ok() {
            self.space_wait = false;
            let peers: Vec<String> = self.peers.keys().cloned().collect();
            for p in peers {
                self.send_hello(host, &p);
            }
            self.note(Note::Status);
        }
        if self.file_wait && host.file_space_ok() {
            // Room for files again: the wants that waited for it ask again.
            self.file_wait = false;
            let woken: Vec<Key> = self.wants.iter().filter(|(_, w)| w.no_space && matches!(w.at, WantAt::Parked(_))).map(|(k, _)| k.clone()).collect();
            for k in woken {
                self.unpark(&k);
            }
            self.note(Note::Status);
        }
        self.timers(host);
        self.ticking = false;
        self.dispatch(host);
        std::mem::take(&mut self.out)
    }

    /// Waiting for disk space (receiving paused).
    #[doc(hidden)]
    pub fn debug_wants(&self) -> String {
        format!("now {} next_unpark {:?} space_wait {} wants {:?}", self.now, self.next_unpark, self.space_wait, self.wants.iter().take(4).map(|(k, w)| (k.clone(), format!("{:?} fails {} tried {:?} offered {:?} tunnel {}", w.at, w.fails, w.tried, w.offered_by, w.tunnel))).collect::<Vec<_>>())
    }

    pub fn space_waiting(&self) -> bool {
        self.space_wait
    }

    /// Files wait for room (the replica does not).
    pub fn files_space_waiting(&self) -> bool {
        self.file_wait
    }

    /// A refused change: for lack of space, wait (no retry loop with the
    /// peer); otherwise the caller's usual answer.
    fn no_space(&mut self, host: &dyn Host, what: &str) -> bool {
        if host.space_ok() {
            return false;
        }
        if !self.space_wait {
            self.space_wait = true;
            self.error(format!("{what}: no space left; receiving paused until there is room"));
            self.note(Note::Status);
        }
        true
    }

    /// The earliest time something is due (forward, retry, rescan …).
    pub fn next_deadline(&self) -> Option<u64> {
        let mut t: Option<u64> = None;
        let mut at = |x: Option<u64>| {
            if let Some(x) = x {
                t = Some(t.map_or(x, |t| t.min(x)));
            }
        };
        for p in self.peers.values() {
            at(p.dirty_at);
            at(p.repair_at);
            if !p.held.is_empty() {
                at(Some(p.blocked_until));
            }
        }
        if self.catchup_from.is_some() {
            at(Some(self.hold_sent_at + self.cfg.catchup_hold_ms / 2));
        }
        at(self.next_unpark);
        at(self.relay_rest_until);
        at(self.rescan_at);
        if self.space_wait || self.file_wait {
            at(Some(self.now + SPACE_POLL_MS));
        }
        at(self.lo_at);
        at(self.save_at);
        t
    }

    // ------------------------------------------------------------ helpers

    fn rand(&mut self) -> u64 {
        self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn send(&mut self, peer: &str, msg: Msg) {
        self.out.push(Action::Send { peer: peer.to_string(), msg });
    }
    fn note(&mut self, n: Note) {
        if n == Note::Status && self.out.iter().any(|a| matches!(a, Action::Note { note: Note::Status })) {
            return;
        }
        self.out.push(Action::Note { note: n });
    }
    fn error(&mut self, text: String) {
        self.last_error = Some(text.clone());
        self.note(Note::Error { text });
    }
    fn ask_flush(&mut self) {
        if !self.flush_asked {
            self.flush_asked = true;
            self.out.push(Action::Flush);
        }
    }
    fn lo_soon(&mut self) {
        self.lo_full = true;
        if self.lo_at.is_none() {
            self.lo_at = Some(self.now + self.cfg.local_only_ms);
        }
    }
    /// A verified acknowledgement of `id` was recorded: at the next recount
    /// only `id` needs a look (unless something else asks for a full one).
    fn lo_acked(&mut self, id: &str) {
        if !self.lo_full {
            self.lo_acked.insert(id.to_string());
        }
        if self.lo_at.is_none() {
            self.lo_at = Some(self.now + self.cfg.local_only_ms);
        }
    }
    fn rescan_soon(&mut self) {
        if self.rescan_at.is_none() {
            self.rescan_at = Some(self.now + self.cfg.rescan_ms);
        }
    }
    fn save_soon(&mut self) {
        let t = self.now + self.cfg.save_ms;
        self.save_at = Some(self.save_at.map_or(t, |a| a.min(t)));
    }
    /// A save for a change that may wait longer (an acknowledgement
    /// received, a pin whose acknowledgement waits): after `save_ms`, or
    /// longer for a large state, at most `SAVE_MAX_MS`. A `save_soon` meanwhile
    /// brings it forward.
    fn save_later(&mut self) {
        if self.save_at.is_none() {
            let by_size = self.save_len.saturating_mul(1000) / SAVE_BYTES_PER_S;
            self.save_at = Some(self.now + by_size.clamp(self.cfg.save_ms, SAVE_MAX_MS.max(self.cfg.save_ms)));
        }
    }
    fn backfills(&self, kind: BlobKind) -> bool {
        self.cfg.role == Role::Archive || (kind == BlobKind::Thumb && self.cfg.backfill_previews)
    }
    fn learn_archive(&mut self, peer: &str, v: &VClock) {
        if self.state.recheck && self.peers.get(peer).is_some_and(|p| p.archive()) {
            self.state.recheck = false;
            self.lo_soon();
            self.save_soon();
        }
        if self.peers.get(peer).is_some_and(|p| p.archive()) && !self.state.safe_v.dominates(v) {
            self.state.safe_v.join(v);
            self.lo_soon();
            self.save_soon();
        }
    }

    // ------------------------------------------------------------ membership (§13)

    /// Documents only, here: the room's epoch is not mine, or it was closed.
    /// A frozen replica's engine instead lingers unless it hands the base out.
    fn lingering(&self) -> bool {
        if self.cfg.serve_frozen {
            return !self.serving();
        }
        self.closed || self.me.as_ref().is_some_and(|m| m.2 != self.cfg.room)
    }
    /// Handing out the base of an epoch this device left (§13.4): the room is
    /// that epoch, no rekey from it wins (a walk can end there) and it is not
    /// closed off. Send only.
    fn serving(&self) -> bool {
        self.cfg.serve_frozen
            && self.me.as_ref().is_some_and(|m| m.2 != self.cfg.room)
            && self.tree.node(&self.cfg.room).is_some()
            && !self.tree.closed_off(&self.cfg.room)
            && self.tree.winner_id(&self.cfg.room).is_none()
    }
    /// The engine of the host's own epoch (it reports decisions).
    fn is_main(&self) -> bool {
        self.me.as_ref().map_or(true, |m| m.2 == self.cfg.room)
    }

    fn set_docs(&mut self, host: &mut dyn Host, rekeys: Vec<Rekey>, admits: Vec<Admit>, ok: Vec<SigCheck>) {
        let ok: BTreeSet<SigCheck> = ok.into_iter().collect();
        let tree = Tree::build(&self.lib, &rekeys, &admits, &ok);
        // Keep only what validated: that is what is handed out.
        self.rekeys = rekeys.into_iter().filter(|d| tree.nodes.get(&d.id()).is_some_and(|n| n.doc.is_some())).collect();
        self.rekeys.sort_by_key(|d| d.id());
        self.rekeys.dedup_by_key(|d| d.id());
        self.admits = tree.admits.values().flat_map(|m| m.values().cloned()).collect();
        self.seen_docs.extend(self.rekeys.iter().map(|d| d.id()));
        self.seen_docs.extend(self.admits.iter().map(admit_key));
        let was = self.lingering();
        self.tree = tree;
        if self.cfg.serve_frozen {
            // Rekeys from the room's epoch close it only once one wins, or the
            // epoch is closed off (contested above it, it is still handed out).
            if !was && self.lingering() {
                self.close_room();
                self.stats.closed += 1;
            }
        } else if !self.closed && self.tree.node(&self.cfg.room).is_some_and(|n| !n.children.is_empty()) {
            self.closed = true;
            self.close_room();
            self.stats.closed += 1;
        }
        self.membership_changed();
        let peers: Vec<String> = self.peers.keys().cloned().collect();
        for p in peers {
            self.gossip(&p);
            self.admit_check(&p);
        }
        let _ = host;
        self.note(Note::Status);
    }

    /// Stop replica sync and files with every peer (§13.4): from now on
    /// only documents. Each peer hears so in a new hello.
    fn close_room(&mut self) {
        let peers: Vec<String> = self.peers.keys().cloned().collect();
        for peer in peers {
            let Some(p) = self.peers.get(&peer) else { continue };
            let mut np = Peer::new(p.device.clone(), p.kind.clone(), p.path);
            np.role = p.role;
            np.hello = p.hello;
            np.ignored = p.ignored;
            np.epoch = p.epoch.clone();
            np.set_chain(p.chain.clone());
            np.docs_sent = p.docs_sent.clone();
            np.admits_sent = p.admits_sent.clone();
            np.cards_sent = p.cards_sent.clone();
            np.cards_rx = p.cards_rx.clone();
            np.admit_asked = p.admit_asked;
            np.docs_only = true;
            self.peer_down(&peer);
            self.peers.insert(peer.clone(), np);
            self.send_linger_hello(&peer);
        }
        self.note(Note::Status);
    }

    fn membership_changed(&mut self) {
        self.withdraw_non_members();
        if !self.is_main() {
            return;
        }
        let Some((m, chain, at)) = self.me.clone() else { return };
        let d = decide_here(&self.tree, &m, &chain, &at, &self.answers);
        if self.decision.as_ref() != Some(&d) {
            self.decision = Some(d.clone());
            self.note(Note::Membership { decision: d });
        }
    }

    /// Hand the peer the documents it can use: rekeys from this room's epoch,
    /// from an epoch on the path to the peer's (it holds those keys) or from
    /// an epoch it is a member of (§13.6: whether a rekey is dominated shows
    /// in the rekeys below its siblings), and every admission. Each once per
    /// session.
    fn gossip(&mut self, peer: &str) {
        let Some(p) = self.peers.get(peer).filter(|p| p.hello && !p.ignored) else { return };
        let mut from: BTreeSet<EpochId> = self.tree.path_to(&p.epoch).into_iter().collect();
        from.insert(self.cfg.room.clone());
        if let Some(m) = p.chain.last().map(Card::id) {
            from.extend(self.tree.nodes.values().map(|n| &n.epoch).filter(|e| self.tree.is_member(e, &m)).cloned());
        }
        let rekeys: Vec<Rekey> = self.rekeys.iter().filter(|d| from.contains(&d.from) && !p.docs_sent.contains(&d.id())).cloned().collect();
        let admits: Vec<Admit> = self.admits.iter().filter(|a| !p.admits_sent.contains(&admit_key(a))).cloned().collect();
        if rekeys.is_empty() && admits.is_empty() {
            return;
        }
        let p = self.peers.get_mut(peer).unwrap();
        p.docs_sent.extend(rekeys.iter().map(|d| d.id()));
        p.admits_sent.extend(admits.iter().map(admit_key));
        self.stats.docs_out += (rekeys.len() + admits.len()) as u64;
        // Pieces under the message size. Documents travel with their cards
        // by hash; each piece carries the cards its documents name that this
        // session has not carried yet (in order: the receiver has them by the
        // time a later piece names them again).
        let limit = self.cfg.delta_bytes.max(1024);
        let mut sent = self.peers[peer].cards_sent.clone();
        let (mut set, mut size) = (DocSet::default(), 0usize);
        let items: Vec<Result<Rekey, Admit>> = rekeys.into_iter().map(Ok).chain(admits.into_iter().map(Err)).collect();
        for it in items {
            let piece = match &it {
                Ok(d) => DocSet::pack(std::slice::from_ref(d), &[], &sent),
                Err(x) => DocSet::pack(&[], std::slice::from_ref(x), &sent),
            };
            let n = serde_json::to_string(&piece).map(|s| s.len()).unwrap_or(0);
            if size + n > limit && size > 0 {
                let s = std::mem::take(&mut set);
                self.send(peer, Msg::Docs { cards: s.cards, rekeys: s.rekeys, admits: s.admits });
                size = 0;
            }
            size += n;
            sent.extend(piece.cards.iter().map(Card::hash));
            set.cards.extend(piece.cards);
            set.rekeys.extend(piece.rekeys);
            set.admits.extend(piece.admits);
        }
        if let Some(p) = self.peers.get_mut(peer) {
            p.cards_sent = sent;
        }
        self.send(peer, Msg::Docs { cards: set.cards, rekeys: set.rekeys, admits: set.admits });
    }

    /// Cards this engine has, by hash: those of the documents it knows, the
    /// chains of its peers and its own. Each distinct card is hashed once.
    fn card_store(&self) -> BTreeMap<CardHash, Card> {
        let chains = self
            .rekeys
            .iter()
            .flat_map(|d| d.members.iter())
            .chain(self.admits.iter().map(|a| &a.member))
            .chain(self.me.iter().map(|m| &m.1))
            .chain(self.peers.values().map(|p| &p.chain));
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut out = BTreeMap::new();
        for c in chains.flatten() {
            if seen.insert(c.cert.sig.as_str()) {
                out.insert(c.hash(), c.clone());
            }
        }
        out
    }

    /// Documents from a peer: resolve their cards, report the ones not seen
    /// before (bounded), hold the ones whose cards are still missing.
    fn got_docs(&mut self, peer: &str, cards: Vec<Card>, rekeys: Vec<RekeyRef>, admits: Vec<AdmitRef>) {
        let mut wanted: Vec<Result<RekeyRef, AdmitRef>> = std::mem::take(&mut self.pending_docs);
        wanted.extend(rekeys.into_iter().take(MAX_DOCS_MSG).filter(|d| d.lib == self.lib).map(Ok));
        wanted.extend(admits.into_iter().take(MAX_DOCS_MSG).filter(|a| a.lib == self.lib).map(Err));
        let named: BTreeSet<CardHash> = wanted
            .iter()
            .flat_map(|w| -> Vec<CardHash> {
                match w {
                    Ok(d) => d.card_hashes().cloned().collect(),
                    Err(a) => a.card_hashes().cloned().collect(),
                }
            })
            .collect();
        // The cards of this message, kept for the rest of the session with
        // this peer when a document names them (the sender sends each once).
        let fresh = card_index(cards.iter().take(MAX_PENDING_CARDS));
        if let Some(p) = self.peers.get_mut(peer) {
            for (h, c) in &fresh {
                if p.cards_rx.len() >= MAX_PENDING_CARDS {
                    break;
                }
                if named.contains(h) {
                    p.cards_rx.insert(h.clone(), c.clone());
                }
            }
        }
        let empty = BTreeMap::new();
        let rx = self.peers.get(peer).map_or(&empty, |p| &p.cards_rx);
        let need_store = named.iter().any(|h| !fresh.contains_key(h) && !rx.contains_key(h) && !self.pending_cards.contains_key(h));
        let store = if need_store { self.card_store() } else { BTreeMap::new() };
        let look = |h: &str| fresh.get(h).or_else(|| rx.get(h)).or_else(|| self.pending_cards.get(h)).or_else(|| store.get(h)).cloned();
        let mut nr = vec![];
        let mut na = vec![];
        let mut held: Vec<Result<RekeyRef, AdmitRef>> = vec![];
        let mut held_ids: BTreeSet<String> = BTreeSet::new();
        for w in wanted {
            let key = match &w {
                Ok(d) => d.id(),
                Err(a) => format!("admit:{}:{}", a.epoch.id, a.member.join(",")),
            };
            if self.seen_docs.contains(&key) {
                continue;
            }
            match &w {
                Ok(d) => match d.resolve(&look) {
                    Ok(r) => {
                        if self.seen_docs.len() < MAX_SEEN_DOCS && self.seen_docs.insert(key) {
                            nr.push(r);
                        }
                    }
                    Err(missing) if !missing.is_empty() && held.len() < MAX_PENDING_DOCS && held_ids.insert(key.clone()) => held.push(w),
                    Err(_) => {}
                },
                Err(a) => match a.resolve(&look) {
                    Ok(r) => {
                        if self.seen_docs.len() < MAX_SEEN_DOCS && self.seen_docs.insert(admit_key(&r)) {
                            na.push(r);
                        }
                    }
                    Err(missing) if !missing.is_empty() && held.len() < MAX_PENDING_DOCS && held_ids.insert(key.clone()) => held.push(w),
                    Err(_) => {}
                },
            }
        }
        // Keep the fresh cards that a held document still names.
        let still: BTreeSet<&CardHash> = held.iter().flat_map(|w| -> Vec<&CardHash> {
            match w {
                Ok(d) => d.card_hashes().collect(),
                Err(a) => a.card_hashes().collect(),
            }
        }).collect();
        let mut keep: BTreeMap<CardHash, Card> = self.pending_cards.iter().filter(|(h, _)| still.contains(h)).map(|(h, c)| (h.clone(), c.clone())).collect();
        for (h, c) in fresh {
            if keep.len() >= MAX_PENDING_CARDS {
                break;
            }
            if still.contains(&h) {
                keep.insert(h, c);
            }
        }
        self.pending_cards = keep;
        self.pending_docs = held;
        if !nr.is_empty() || !na.is_empty() {
            self.stats.docs_in += (nr.len() + na.len()) as u64;
            self.note(Note::DocsArrived { rekeys: nr, admits: na });
        }
    }

    /// A device the rekeys did not know, met by a member: ask the host to
    /// admit it (once per session). Only where the peer showed it holds the
    /// key of the epoch its card is for: this room's epoch or one before it
    /// A card for a later epoch is only a pairing code's
    /// worth of proof: a disconnected device that saw a code has one.
    fn admit_check(&mut self, peer: &str) {
        let Some((me, chain, at)) = self.me.clone() else { return };
        let Some(p) = self.peers.get(peer).filter(|p| p.hello && !p.admit_asked && !p.chain.is_empty()) else { return };
        let c = p.chain.clone();
        let m = c.last().map(Card::id).unwrap_or_default();
        if m == me || m.is_empty() || decide_here(&self.tree, &me, &chain, &at, &self.answers) != Decision::Stay || self.tree.is_member(&at, &m) {
            return;
        }
        let held = self.tree.path_to(&self.cfg.room);
        if !c.last().is_some_and(|x| held.contains(&x.cert.epoch)) {
            return;
        }
        // Judged from my epoch: at a contested epoch on my path, my side's
        // rekey says whether it (and its introducer) stays.
        if may_readmit(&self.tree, &at, &c) {
            self.peers.get_mut(peer).unwrap().admit_asked = true;
            self.note(Note::AdmitWanted { chain: c });
        }
    }

    fn check_base(&mut self, host: &dyn Host) {
        if self.base_noted {
            return;
        }
        if let Some(cut) = &self.base_cut {
            if host.hello().v.dominates(cut) {
                self.base_noted = true;
                self.note(Note::BaseReady);
            }
        }
    }

    /// The peer sent closed-epoch data the epoch guard refused (§13.4):
    /// honest members never do, so stop replica sync with it this session.
    fn screened(&mut self, peer: &str, n: usize) {
        let device = self.peers.get(peer).map(|p| p.device.clone()).unwrap_or_default();
        self.error(format!("device {device} sent {n} writes of a closed key epoch; not syncing with it"));
        if let Some(p) = self.peers.get_mut(peer) {
            p.docs_only = true;
        }
        self.note(Note::Status);
    }

    fn send_linger_hello(&mut self, peer: &str) {
        let (epoch, chain) = self.me.as_ref().map(|m| (m.2.clone(), m.1.clone())).unwrap_or((self.cfg.room.clone(), vec![]));
        let msg = Msg::Hello { lib: self.lib.clone(), device: self.device.clone(), v: VClock::new(), h: VClock::new(), digest: String::new(), role: self.cfg.role, proto: PROTO, epoch, linger: true, chain, range: false, heard: false };
        if let Some(p) = self.peers.get_mut(peer) {
            p.rehello_at = Some(self.now);
        }
        self.send(peer, msg);
    }

    // ------------------------------------------------------------ sessions

    fn peer_up(&mut self, host: &mut dyn Host, peer: String, device: String, kind: String, path: Path) {
        self.peer_down(&peer);
        if self.is_shunned(&[&peer, &device]) {
            // Its session is not taken (its messages find no peer): §2.2-2.
            return;
        }
        self.peers.insert(peer.clone(), Peer::new(device, kind, path));
        self.send_hello(host, &peer);
        // Peers are listening: do not let a commit wait for the timer (§2.5).
        if !self.lingering() && !host.hello().digest.is_some() {
            self.ask_flush();
        }
        self.note(Note::Status);
    }

    fn send_hello(&mut self, host: &dyn Host, peer: &str) {
        if self.lingering() {
            return self.send_linger_hello(peer);
        }
        let (mut epoch, chain) = self.me.as_ref().map(|m| (m.2.clone(), m.1.clone())).unwrap_or((self.cfg.room.clone(), vec![]));
        if self.cfg.serve_frozen {
            // The hello of the frozen replica: its epoch is the room's, and its
            // id carries that epoch's label (G3: a follower takes the base).
            epoch = self.cfg.room.clone();
        }
        let h = host.hello();
        if let Some(p) = self.peers.get_mut(peer) {
            p.rehello_at = Some(self.now);
            p.shown_v = h.v.clone();
        }
        let msg = Msg::Hello { lib: h.lib, device: h.device, v: h.v, h: h.h, digest: h.digest.unwrap_or_default(), role: self.cfg.role, proto: PROTO, epoch, linger: false, chain, range: true, heard: true };
        self.send(peer, msg);
    }

    fn rehello(&mut self, host: &dyn Host, peer: &str) {
        let recent = self.peers.get(peer).and_then(|p| p.rehello_at).is_some_and(|t| self.now < t + REHELLO_MS);
        if !recent {
            self.stats.rehellos += 1;
            self.send_hello(host, peer);
        }
    }

    fn peer_down(&mut self, peer: &str) {
        // The session with an archive lasted until now.
        self.saw_archive(peer, true);
        let Some(p) = self.peers.remove(peer) else { return };
        drop(p);
        self.incoming.retain(|(q, _), _| q != peer);
        self.ranges_of_peer(peer);
        let flight: Vec<Key> = self.wants.iter().filter(|(_, w)| w.at == WantAt::Flight(peer.to_string())).map(|(k, _)| k.clone()).collect();
        for k in flight {
            if let Some(w) = self.wants.get_mut(&k) {
                w.at = WantAt::Parked(0);
            }
            self.requeue(&k, true);
        }
        for w in self.wants.values_mut() {
            w.tried.remove(peer);
            w.offered_by.remove(peer);
        }
        for c in self.checks.values_mut() {
            c.tell.remove(peer);
        }
        let gone: Vec<u64> = self.fetch_waiting.iter().filter(|(_, p)| p.as_str() == peer).map(|(r, _)| *r).collect();
        for req in gone {
            self.fetch_waiting.remove(&req);
            self.note(Note::FetchDone { req, error: Some("the device went away".into()) });
        }
        self.note(Note::Status);
    }

    fn path(&mut self, host: &mut dyn Host, peer: &str, path: Path) {
        let Some(p) = self.peers.get_mut(peer) else { return };
        if p.path == path {
            return;
        }
        p.path = path;
        if path == Path::Tunnel {
            self.stop_disallowed(peer);
            // The requester side too: a holder must not keep feeding a
            // direct-only original after the path went down. What arrived
            // stays, as after a dropped connection: the download resumes from
            // there once a direct path is back (resuming is promise 20).
            let mut blocked: Vec<Key> = vec![];
            for ((q, _), r) in &self.incoming {
                if q == peer
                    && (r.total > RELAY_BLOB_CAP || host.relay_rule(&r.key.0, kind_of(&r.key)) == RelayRule::DirectOnly)
                    && !blocked.contains(&r.key)
                {
                    blocked.push(r.key.clone());
                }
            }
            for k in blocked {
                self.incoming.retain(|_, r| r.key != k);
                self.release(&k);
                self.note_waiting_direct(&k);
                self.park_policy(&k);
            }
            // Range previews are direct-only: stop them (B'1).
            self.ranges_of_peer(peer);
        } else {
            let wake: Vec<Key> = self.wants.iter().filter(|(_, w)| w.tunnel && matches!(w.at, WantAt::Parked(_))).map(|(k, _)| k.clone()).collect();
            for k in wake {
                self.unpark(&k);
            }
        }
        self.pump(host, peer);
        self.note(Note::Status);
    }

    fn check_device(&mut self, host: &mut dyn Host) {
        let h = host.hello();
        if h.device == self.device {
            return;
        }
        self.device = h.device.clone();
        // A new id: the relay's `dup` was about the old one.
        self.relay_rest_until = None;
        if self.state.mine.insert(h.device.clone()) {
            self.save_soon();
        }
        let peers: Vec<String> = self.peers.keys().cloned().collect();
        for p in peers {
            self.peer_down(&p);
        }
        self.out.push(Action::Reconnect { device: h.device.clone() });
        self.note(Note::Rotated { device: h.device });
    }

    fn message(&mut self, host: &mut dyn Host, peer: &str, msg: Msg) {
        if self.peers[peer].ignored {
            return;
        }
        // Replica data and files only with a peer in this room's open epoch.
        if !matches!(msg, Msg::Hello { .. } | Msg::Docs { .. }) && self.peers[peer].docs_only {
            return;
        }
        // A frozen replica is send only: what a peer pushes is dropped.
        if self.cfg.serve_frozen && !matches!(msg, Msg::Hello { .. } | Msg::Docs { .. } | Msg::Ack { .. } | Msg::FullReq {} | Msg::FullWant { .. } | Msg::BlobWant { .. } | Msg::BlobRange { .. } | Msg::FetchUrl { .. }) {
            return;
        }
        match msg {
            Msg::Docs { cards, rekeys, admits } => self.got_docs(peer, cards, rekeys, admits),
            Msg::Hello { lib, device, v, h: _, digest, role, proto: _, epoch, linger, chain, range, heard } => {
                if lib != self.lib {
                    self.peers.get_mut(peer).unwrap().ignored = true;
                    self.error(format!("device {device} belongs to another library"));
                    return;
                }
                if linger || epoch != self.cfg.room || self.lingering() {
                    let p = self.peers.get_mut(peer).unwrap();
                    let fresh = !p.hello;
                    p.set_device(device);
                    p.role = Some(role);
                    p.hello = true;
                    p.epoch = epoch;
                    p.set_chain(chain);
                    if !p.docs_only && !fresh {
                        // It closed the room: stop everything else with it.
                        p.docs_only = true;
                        let np = std::mem::replace(p, Peer::new(String::new(), String::new(), Path::Tunnel));
                        self.peer_down(peer);
                        let mut q = Peer::new(np.device.clone(), np.kind.clone(), np.path);
                        q.role = np.role;
                        q.hello = true;
                        q.epoch = np.epoch.clone();
                        q.set_chain(np.chain.clone());
                        q.docs_sent = np.docs_sent;
                        q.admits_sent = np.admits_sent;
                        q.admit_asked = np.admit_asked;
                        q.docs_only = true;
                        self.peers.insert(peer.to_string(), q);
                    }
                    self.peers.get_mut(peer).unwrap().docs_only = true;
                    self.gossip(peer);
                    self.admit_check(peer);
                    self.note(Note::Status);
                    return;
                }
                {
                    let p = self.peers.get_mut(peer).unwrap();
                    p.epoch = epoch;
                    p.set_chain(chain);
                }
                if role != Role::Archive {
                    // It is not (or no longer) an archive: what it acknowledged
                    // no longer protects anything (A6, A12).
                    let p = self.peers.get_mut(peer).unwrap();
                    let (old, new) = (p.who().to_string(), Peer::who_of(&device, &p.chain));
                    self.withdraw(&old);
                    self.withdraw(&new);
                }
                {
                    let p = self.peers.get_mut(peer).unwrap();
                    p.set_device(device);
                    p.role = Some(role);
                    p.range = range;
                    p.heard = heard;
                    p.hello = true;
                    p.catchup_waited = false;
                    p.hold_until = None;
                    p.conf_v = v.clone();
                    p.opt_v = v.clone();
                    p.full_out = None;
                    p.listing_due = false;
                    p.listing_again = false;
                    p.repairing = false;
                    p.dirty_at = Some(self.now);
                    p.offered.clear();
                    p.asked.clear();
                    p.who_sent = false;
                }
                // A session with an archive: seen alive now (§4.3, N2).
                self.saw_archive(peer, true);
                self.learn_archive(peer, &v);
                let me = host.hello();
                if v.get(&me.device) > me.counter && !self.cfg.serve_frozen {
                    // §2.6-2: this store was rolled back or copied. Only a
                    // claim: if it was true, one rotation ends it, and the
                    // new id was never seen. A few times an hour; over that
                    // the session ends and the peer is not taken for an hour
                    // (writes go on: the claimed dots are not in the store;
                    // a real one arriving in a delta rotates by C).
                    if !rotation_allowed(&mut self.rot_hello, self.now, self.cfg.rotate_limit, self.cfg.rotate_window_ms) {
                        let until = self.now + self.cfg.rotate_window_ms;
                        let dev = self.peers[peer].device.clone();
                        self.shunned.insert(peer.to_string(), until);
                        self.shunned.insert(dev, until);
                        self.peer_down(peer);
                        return self.note(Note::Status);
                    }
                    match host.rotate() {
                        Ok(_) => return self.check_device(host),
                        Err(e) => return self.error(format!("device id rotation failed: {e}")),
                    }
                }
                // My hello to it may be older than what I hold durably now (acks
                // went to ready peers only, and it was not ready yet): show it
                // (its safe_v learns only from hellos and acks, A1).
                if self.ack_need.is_none() && self.peers[peer].shown_v != me.v {
                    self.peers.get_mut(peer).unwrap().shown_v = me.v.clone();
                    self.send(peer, Msg::Ack { v: me.v.clone(), digest: me.digest.clone().unwrap_or_default(), hold: 0 });
                }
                self.send_due(host);
                self.compare(host, peer, &v, &digest);
                if self.peers[peer].archive() {
                    let ids: Vec<String> = self.local_only.iter().cloned().collect();
                    self.offer(host, peer, ids);
                } else {
                    self.ask_who(host, peer);
                }
                // Holders may have appeared.
                let parked: Vec<Key> = self.wants.iter().filter(|(_, w)| matches!(w.at, WantAt::Parked(_))).map(|(k, _)| k.clone()).collect();
                for k in parked {
                    self.unpark(&k);
                }
                self.gossip(peer);
                self.admit_check(peer);
                self.note(Note::Status);
            }
            m @ (Msg::Delta { .. } | Msg::DeltaEnd { .. } | Msg::Full { .. } | Msg::FullEnd { .. }) => {
                let p = self.peers.get_mut(peer).unwrap();
                if !p.hello {
                    return;
                }
                let end = matches!(m, Msg::DeltaEnd { .. } | Msg::FullEnd { .. });
                if let Msg::FullEnd { digest, again, .. } = &m {
                    p.end_digest = digest.clone();
                    p.end_again = *again;
                }
                let first = p.asm_since.is_none();
                p.asm_since = Some(self.now); // progress (stall detection)
                if first && !self.catchup_start(host, peer) {
                    self.peers.get_mut(peer).unwrap().skip = true;
                }
                let p = self.peers.get_mut(peer).unwrap();
                if p.skip {
                    // A second catch-up while one is taken (F2): dropped, so
                    // only one is held in memory; hello again afterwards.
                    if end {
                        p.skip = false;
                        p.asm_since = None;
                        p.rehello_after = true;
                    }
                    return;
                }
                let res = p.asm.push(m);
                self.peak_assembled = self.peak_assembled.max(self.peers.values().map(|p| p.asm.held_bytes()).sum());
                match res {
                    Assembled::Pending => {}
                    Assembled::Delta(d) => {
                        self.catchup_done(host, peer, true);
                        self.apply_delta(host, peer, d)
                    }
                    Assembled::Listing(l) => {
                        self.catchup_done(host, peer, true);
                        self.got_listing(host, peer, l)
                    }
                    Assembled::Broken => {
                        self.catchup_done(host, peer, false);
                        self.rehello(host, peer)
                    }
                    Assembled::TooLarge => {
                        // D3: sending it again would end the same way.
                        self.catchup_done(host, peer, false);
                        let device = self.peers[peer].device.clone();
                        self.error(format!("a transfer from device {device} is larger than {} MiB; not syncing with it until a restart", gleanash_core::wire::MAX_ASSEMBLED >> 20));
                        let p = self.peers.get_mut(peer).unwrap();
                        p.too_large = true;
                        p.asm = Assembler::new();
                        p.asm_since = None;
                        self.note(Note::Status);
                        return;
                    }
                }
                if end {
                    if let Some(p) = self.peers.get_mut(peer) {
                        p.asm_since = None;
                    }
                }
            }
            Msg::Ack { v, digest, hold } => {
                let p = self.peers.get_mut(peer).unwrap();
                p.conf_v.join(&v);
                p.opt_v.join(&v);
                // F2: it takes a catch-up from another peer; hold mine.
                p.hold_until = (hold > 0).then(|| self.now + hold.min(self.cfg.catchup_hold_ms.max(1) * 3));
                if p.hold_until.is_none() && p.dirty_at.is_some_and(|t| t > self.now) && p.catchup_waited {
                    p.dirty_at = Some(self.now);
                }
                if p.full_out.as_ref().is_some_and(|l| v.dominates(l)) {
                    p.full_out = None;
                }
                self.learn_archive(peer, &v);
                self.compare(host, peer, &v, &digest);
                self.send_due(host);
                self.note(Note::Status);
            }
            Msg::FullReq {} => self.send_listing(host, peer, false),
            Msg::FullWant { dots } => {
                // As the protocol says (≤ 4,000 dots each), and a bounded
                // backlog while own dots are being made durable.
                let p = self.peers.get_mut(peer).unwrap();
                if dots.len() > WANT_DOTS || p.owe_fetch.len() >= MAX_OWED {
                    self.send(peer, Msg::FullGone { dots });
                    return;
                }
                p.owe_fetch.push_back(dots);
                self.serve_fetches(host, peer);
            }
            Msg::FullData { records, last } => {
                let done = {
                    let p = self.peers.get_mut(peer).unwrap();
                    let Some(f) = p.full_in.as_mut() else { return };
                    f.fetched.extend(records);
                    f.since = self.now;
                    if last {
                        f.answered += 1;
                    }
                    // More answers than asked for: a broken exchange.
                    if f.answered > f.asked || f.fetched.len() > f.asked.saturating_mul(WANT_DOTS) {
                        p.full_in = None;
                        p.repairing = false;
                        return self.rehello(host, peer);
                    }
                    f.answered >= f.asked
                };
                if done {
                    self.finish_full(host, peer);
                }
            }
            Msg::FullGone { .. } => {
                self.peers.get_mut(peer).unwrap().full_in = None;
                self.send(peer, Msg::FullReq {});
            }
            Msg::BlobWant { id, kind, offset, user } => self.serve_want(host, peer, id, kind, offset, user),
            Msg::BlobStart { id, kind, stream, offset, total } => self.blob_start(host, peer, id, kind, stream, offset, total),
            Msg::BlobRange { id, kind, offset, len } => self.serve_range(host, peer, id, kind, offset, len),
            Msg::BlobRangeNone { id, kind, offset, reason: _ } => {
                let rk = (key(&id, kind), offset);
                if self.ranges.get(&rk).is_some_and(|r| r.peer == peer) {
                    self.range_retry(&rk, "refused");
                }
            }
            Msg::BlobNone { id, kind, reason } => {
                let k = key(&id, kind);
                self.incoming.retain(|(q, _), r| !(q == peer && r.key == k));
                let in_flight = self.wants.get(&k).is_some_and(|w| w.at == WantAt::Flight(peer.to_string()));
                if in_flight {
                    self.release(&k);
                    match reason.as_str() {
                        "missing" => {
                            self.wants.get_mut(&k).unwrap().tried.insert(peer.to_string());
                            self.wants.get_mut(&k).unwrap().at = WantAt::Parked(0);
                            self.requeue(&k, true);
                        }
                        "tunnel" => {
                            self.wants.get_mut(&k).unwrap().tunnel = true;
                            self.wants.get_mut(&k).unwrap().tried.insert(peer.to_string());
                            self.wants.get_mut(&k).unwrap().at = WantAt::Parked(0);
                            self.requeue(&k, true);
                            self.note_waiting_direct(&k);
                        }
                        _ => self.park_for(&k, 2000),
                    }
                }
            }
            Msg::BlobData { .. } => {} // bytes travel as transport blob chunks
            Msg::BlobHave { id, kind, verified, fk } => {
                let archive = self.peers[peer].archive();
                // Only a copy the archive could open counts (§6): an
                // unverified one may be damaged; and only for the key it
                // opened with, recorded with who said so (A11, A12).
                if archive && verified && !fk.is_empty() && kind == BlobKind::Original && valid_id(&id) {
                    let who = self.peers[peer].who().to_string();
                    let m = self.state.acks.entry(id.clone()).or_default();
                    if m.get(&who) != Some(&fk) {
                        self.ack_whos.insert(who.clone());
                        m.insert(who, fk);
                        // Only this id can leave the local-only set, and
                        // losing the entry in a crash only keeps a copy longer
                        // (it is acknowledged again after the next offer).
                        self.lo_acked(&id);
                        self.save_later();
                    }
                }
                let k = key(&id, kind);
                if let Some(w) = self.wants.get_mut(&k) {
                    w.tried.remove(peer);
                    if matches!(w.at, WantAt::Parked(_)) {
                        self.unpark(&k);
                    }
                }
            }
            Msg::BlobOffer { ids } => {
                let me_archive = self.cfg.role == Role::Archive;
                // At most one message's worth, of well-formed ids, and no more
                // wants than a library could need (a broken peer cannot grow
                // them without bound).
                // Offered wants that were already queued behind a back-fill backlog (the record came
                // first and the rescan queued its blob): an offer is news, ask for these first.
                let mut to_front: Vec<Key> = vec![];
                for id in ids.into_iter().take(OFFER_IDS).filter(|id| valid_id(id)) {
                    if self.wants.len() >= MAX_WANTS && !self.wants.contains_key(&key(&id, BlobKind::Original)) && !host.has_blob(&id, BlobKind::Original) {
                        continue;
                    }
                    if host.has_blob(&id, BlobKind::Original) {
                        if me_archive {
                            // Acknowledged only after this copy is checked again.
                            self.check(&key(&id, BlobKind::Original), Some(peer));
                        }
                    } else if me_archive {
                        let k = key(&id, BlobKind::Original);
                        let fresh = !self.wants.contains_key(&k);
                        let w = self.wants.entry(k.clone()).or_insert_with(|| Want::new(false));
                        w.backfill = true;
                        w.offered_by.insert(peer.to_string());
                        w.tried.remove(peer);
                        if fresh {
                            self.bf_q.push_front(k);
                        } else if matches!(w.at, WantAt::Parked(_)) {
                            w.fails = 0;
                            w.at = WantAt::Parked(0);
                            self.requeue(&k, true);
                        } else if w.at == WantAt::Queued && !w.user {
                            to_front.push(k);
                        }
                    }
                }
                if !to_front.is_empty() {
                    let front: BTreeSet<Key> = to_front.iter().cloned().collect();
                    self.bf_q.retain(|k| !front.contains(k));
                    self.bf_later.retain(|k| !front.contains(k));
                    for k in to_front.into_iter().rev() {
                        self.bf_q.push_front(k);
                    }
                }
            }
            Msg::WhoHas { ids } => self.answer_who_has(peer, ids),
            Msg::HeldBy { acks, v, epoch } => self.got_held_by(host, peer, acks, v, epoch),
            Msg::FetchUrl { req, url, id } => {
                let p = self.peers.get_mut(peer).unwrap();
                if !valid_id(&id) || url.len() > 8192 {
                    self.send(peer, Msg::FetchUrlDone { req, error: Some("bad request".into()) });
                } else if !self.cfg.can_fetch {
                    self.send(peer, Msg::FetchUrlDone { req, error: Some("this device cannot fetch web addresses".into()) });
                } else if p.fetch_q.len() >= self.cfg.fetch_queue {
                    self.send(peer, Msg::FetchUrlDone { req, error: Some("busy".into()) });
                } else {
                    p.fetch_q.push_back((req, url, id));
                    self.fetch_next(peer);
                }
            }
            Msg::FetchUrlDone { req, error } => {
                if self.fetch_waiting.get(&req).is_some_and(|p| p == peer) {
                    self.fetch_waiting.remove(&req);
                    self.note(Note::FetchDone { req, error });
                }
            }
        }
    }

    /// Equal vectors must have equal checksums (§2.4).
    fn compare(&mut self, host: &dyn Host, peer: &str, v: &VClock, digest: &str) {
        if self.cfg.serve_frozen {
            return; // nothing to repair here: the peer asks for a listing itself
        }
        let me = host.hello();
        let Some(mine) = me.digest else { return };
        if digest.is_empty() || &me.v != v {
            return;
        }
        let Some(p) = self.peers.get_mut(peer) else { return };
        if mine == digest || p.diverged || p.repairing || p.repair_at.is_some() || p.full_in.is_some() {
            return;
        }
        // A full reconcile repairs it (§2.4), every time it is seen, at most
        // once per back-off; `finish_full` decides whether it did.
        let wait = if p.repairs == 0 { 0 } else { REPAIR_MIN_MS.saturating_mul(1 << (p.repairs - 1).min(20)).min(REPAIR_MAX_MS) };
        p.repair_at = Some(self.now.max(p.last_repair + wait));
        self.repair_due(peer);
    }

    /// Ask for the peer's listing if a scheduled repair is due.
    fn repair_due(&mut self, peer: &str) {
        let now = self.now;
        let Some(p) = self.peers.get_mut(peer) else { return };
        if !p.repair_at.is_some_and(|t| t <= now) {
            return;
        }
        p.repair_at = None;
        if p.diverged || !p.ready() {
            return;
        }
        p.repairing = true;
        p.repairs += 1;
        p.last_repair = now;
        self.stats.repairs += 1;
        self.send(peer, Msg::FullReq {});
    }

    /// Report a peer whose copy differs although a full reconcile in both
    /// directions ended with equal vectors (loud until the connection to this
    /// peer is made again; the engine-wide `diverged` flag stays).
    fn diverged(&mut self, peer: &str, mine: &str, theirs: &str) {
        let Some(p) = self.peers.get_mut(peer) else { return };
        if p.diverged {
            return;
        }
        p.diverged = true;
        p.repair_at = None;
        let device = p.device.clone();
        self.diverged = true;
        self.error(format!("library copies differ with equal vectors after a full reconcile (device {device}, {mine} vs {theirs})"));
        self.note(Note::Diverged { device });
    }

    // ------------------------------------------------------------ deltas

    fn send_due(&mut self, host: &mut dyn Host) {
        let due: Vec<String> = self.peers.iter().filter(|(_, p)| p.ready() && p.dirty_at.is_some_and(|t| t <= self.now)).map(|(k, _)| k.clone()).collect();
        for peer in due {
            self.send_delta(host, &peer);
        }
    }

    fn send_delta(&mut self, host: &mut dyn Host, peer: &str) {
        let p = &self.peers[peer];
        if !p.ready() || p.full_out.is_some() {
            return; // the ack of my listing will bring it back
        }
        if let Some(t) = p.hold_until.filter(|t| *t > self.now) {
            // F2: the receiver takes a catch-up from another peer.
            self.peers.get_mut(peer).unwrap().dirty_at = Some(t);
            return;
        }
        match host.delta_for(&p.opt_v) {
            Ok(d) => {
                let wait = {
                    let p = &self.peers[peer];
                    (!p.catchup_waited && d.records.len() >= self.cfg.catchup_records.max(1)).then_some(p.path)
                };
                if let Some(path) = wait {
                    // F2: a large catch-up. A direct path goes first (after a
                    // short random wait: of several, the first one's pieces
                    // make the receiver hold the others); others wait longer
                    // and send only what the receiver's ack shows is missing.
                    let r = self.rand() % (self.cfg.catchup_direct_ms + 1);
                    let ms = if path == Path::Direct { r } else { self.cfg.catchup_wait_ms + r };
                    let p = self.peers.get_mut(peer).unwrap();
                    p.catchup_waited = true;
                    if ms > 0 {
                        p.dirty_at = Some(self.now + ms);
                        return;
                    }
                }
                let p = self.peers.get_mut(peer).unwrap();
                p.dirty_at = None;
                p.catchup_waited = true;
                if d.records.is_empty() && p.opt_v.dominates(&d.vs) {
                    return;
                }
                p.opt_v.join(&d.vs);
                self.stats.deltas_out += 1;
                for m in delta_messages_owned(d, self.cfg.delta_bytes) {
                    self.send(peer, m);
                }
                self.note(Note::Status);
            }
            Err(HostError::Core(CoreError::NotDurable)) => self.ask_flush(),
            Err(HostError::Core(CoreError::NeedFull)) => {
                self.peers.get_mut(peer).unwrap().dirty_at = None;
                self.send_listing(host, peer, false);
            }
            Err(e) => {
                self.peers.get_mut(peer).unwrap().dirty_at = None;
                self.error(format!("delta: {e}"));
            }
        }
    }

    /// My listing to the peer (full reconcile). `again`: the old answer to a
    /// full reconcile that ended unequal. No caller passes `true` any more
    /// (A7: the repair is a union); a received `again` is taken as a union too.
    fn send_listing(&mut self, host: &mut dyn Host, peer: &str, again: bool) {
        // Taken in the same call as the listing: the checksum of exactly it.
        let digest = host.hello().digest.unwrap_or_default();
        match host.listing() {
            Ok(l) => {
                let p = self.peers.get_mut(peer).unwrap();
                p.listing_due = false;
                p.listing_again = false;
                p.dirty_at = None;
                p.full_out = Some(l.vs.clone());
                p.opt_v = l.vs.clone();
                self.stats.listings_out += 1;
                for mut m in listing_messages_owned(l, self.cfg.delta_bytes) {
                    if let Msg::FullEnd { digest: d, again: a, .. } = &mut m {
                        *d = digest.clone();
                        *a = again;
                    }
                    self.send(peer, m);
                }
            }
            Err(HostError::Core(CoreError::NotDurable)) => {
                let p = self.peers.get_mut(peer).unwrap();
                p.listing_due = true;
                p.listing_again |= again;
                self.ask_flush();
            }
            Err(e) => self.error(format!("listing: {e}")),
        }
    }

    fn durable(&mut self, host: &mut dyn Host) {
        self.acks_due(host);
        self.check_base(host); // the hello vector moved (it shows only what is durable)
        let peers: Vec<String> = self.peers.keys().cloned().collect();
        for peer in peers {
            if let Some(again) = self.peers.get(&peer).filter(|p| p.listing_due).map(|p| p.listing_again) {
                self.send_listing(host, &peer, again);
            }
            self.serve_fetches(host, &peer);
        }
        self.send_due(host);
    }

    /// The acks of what was applied, once the hello vector (durable only)
    /// covers it (A1), to every peer (F1).
    fn acks_due(&mut self, host: &dyn Host) {
        let Some(need) = &self.ack_need else { return };
        let h = host.hello();
        if !h.v.dominates(need) {
            return self.ask_flush();
        }
        self.ack_need = None;
        let digest = h.digest.unwrap_or_default();
        let hold = self.cfg.catchup_hold_ms;
        let peers: Vec<(String, bool)> = self.peers.iter().filter(|(_, p)| p.ready()).map(|(k, _)| (k.clone(), self.catchup_from.as_ref().is_some_and(|c| c != k))).collect();
        for (p, held) in peers {
            if let Some(x) = self.peers.get_mut(&p) {
                x.shown_v = h.v.clone();
            }
            self.send(&p, Msg::Ack { v: h.v.clone(), digest: digest.clone(), hold: if held { hold } else { 0 } });
        }
    }

    /// F2, receiver: the first piece of a transfer from `peer`. A large one
    /// (its hello shows many dots I lack) while none is being taken becomes
    /// the catch-up and the others are asked to hold; while another is being
    /// taken, false: drop this one.
    fn catchup_start(&mut self, host: &dyn Host, peer: &str) -> bool {
        let me = host.hello().v;
        let behind = |v: &VClock| v.iter().map(|(d, n)| n.saturating_sub(me.get(d))).sum::<u64>();
        let big = behind(&self.peers[peer].conf_v) >= self.cfg.catchup_records.max(1) as u64;
        if !big {
            return true;
        }
        match &self.catchup_from {
            Some(c) if c != peer && self.peers.contains_key(c) => false,
            Some(_) => true,
            None => {
                self.catchup_from = Some(peer.to_string());
                self.send_holds(host);
                true
            }
        }
    }

    fn send_holds(&mut self, host: &dyn Host) {
        let Some(from) = self.catchup_from.clone() else { return };
        self.hold_sent_at = self.now;
        let h = host.hello();
        let digest = h.digest.unwrap_or_default();
        let hold = self.cfg.catchup_hold_ms;
        let others: Vec<String> = self.peers.iter().filter(|(k, p)| p.ready() && **k != from).map(|(k, _)| k.clone()).collect();
        for p in others {
            self.send(&p, Msg::Ack { v: h.v.clone(), digest: digest.clone(), hold });
        }
    }

    /// The catch-up from `peer` ended (applied, broken or gone): release the
    /// others. Those whose catch-up was dropped hear hello again (their
    /// belief resets to my vector: they send only what is still missing).
    fn catchup_done(&mut self, host: &dyn Host, peer: &str, applied: bool) {
        if self.catchup_from.as_deref() != Some(peer) {
            return;
        }
        self.catchup_from = None;
        if !applied {
            // Nothing applied to acknowledge (broken, gone): release the holds.
            // (Applied: its ack, to everyone, releases them with the new vector.)
            let h = host.hello();
            let digest = h.digest.unwrap_or_default();
            let others: Vec<String> = self.peers.iter().filter(|(k, p)| p.ready() && k.as_str() != peer).map(|(k, _)| k.clone()).collect();
            for p in others {
                self.send(&p, Msg::Ack { v: h.v.clone(), digest: digest.clone(), hold: 0 });
            }
        }
    }

    fn rehello_dropped(&mut self, host: &dyn Host) {
        if self.catchup_from.is_some() {
            return;
        }
        let again: Vec<String> = self.peers.iter().filter(|(_, p)| p.rehello_after && !p.skip).map(|(k, _)| k.clone()).collect();
        for p in again {
            self.peers.get_mut(&p).unwrap().rehello_after = false;
            self.send_hello(host, &p);
        }
    }

    fn after_apply(&mut self, host: &mut dyn Host, peer: &str, ap: &Applied, vs: &VClock) {
        if let Some(p) = self.peers.get_mut(peer) {
            p.conf_v.join(vs);
            p.opt_v.join(vs);
        }
        // An archive's delta `vs` may hold others' dots not durable there
        // (A1): only its own entry counts for `safe_v` (its own dots leave
        // only once durable, the gate); hello and acks count whole.
        if let Some(dev) = self.peers.get(peer).map(|p| p.device.clone()) {
            let mut own = VClock::new();
            own.raise(&dev, vs.get(&dev));
            self.learn_archive(peer, &own);
        }
        if ap.rotate && host.hello().device == self.device {
            if let Err(e) = host.rotate() {
                self.error(format!("device id rotation failed: {e}"));
            }
        }
        if host.hello().device != self.device {
            return self.check_device(host);
        }
        self.ack_need.get_or_insert_with(VClock::new).join(vs);
        self.acks_due(host);
        self.rehello_dropped(host);
        // Forward to everyone after a jitter (§4.4).
        let (lo, hi) = (self.cfg.forward_min_ms, self.cfg.forward_max_ms.max(self.cfg.forward_min_ms));
        let peers: Vec<String> = self.peers.keys().cloned().collect();
        for q in peers {
            let r = self.rand();
            let p = self.peers.get_mut(&q).unwrap();
            if p.ready() && p.dirty_at.is_none() {
                p.dirty_at = Some(self.now + lo + r % (hi - lo + 1));
            }
        }
        if !ap.changed.is_empty() {
            self.lo_soon();
            self.rescan_soon();
        }
        self.note(Note::Status);
    }

    fn apply_delta(&mut self, host: &mut dyn Host, peer: &str, d: Delta) {
        let vs = d.vs.clone();
        // G3: before this replica holds its base, closed-epoch writes come
        // only with the base, from a replica of this epoch that holds it.
        let from = self.peers.get(peer).map(|p| p.device.clone()).unwrap_or_default();
        if let Err(HostError::Core(CoreError::Screened(x))) = host.screen_sender(&from, &vs, &d.records, None) {
            return self.screened(peer, x.len());
        }
        match host.apply_delta_owned(d) {
            Ok(ap) => {
                self.stats.deltas_in += 1;
                self.after_apply(host, peer, &ap, &vs);
                self.check_base(host);
            }
            Err(HostError::Core(CoreError::Gap)) => {
                self.stats.gaps += 1;
                self.rehello(host, peer)
            }
            Err(HostError::Core(CoreError::Screened(d))) => self.screened(peer, d.len()),
            Err(_) if self.no_space(host, "delta") => {}
            Err(e) => {
                self.error(format!("delta from {}: {e}", self.peers[peer].device));
                self.rehello(host, peer);
            }
        }
    }

    fn got_listing(&mut self, host: &mut dyn Host, peer: &str, l: Listing) {
        let wants = host.full_wants(&l);
        let chunks: Vec<Vec<Dot>> = wants.chunks(WANT_DOTS).map(|c| c.to_vec()).collect();
        let p = self.peers.get_mut(peer).unwrap();
        let digest = std::mem::take(&mut p.end_digest);
        let again = std::mem::take(&mut p.end_again);
        p.repairing = false; // what a requested repair was waiting for
        if again || l.vs == host.vector() {
            // At equal vectors a join can only drop versions one side lost
            // (`converge`; `Y4.again_drops`), and an older peer's `again`
            // listing asks for exactly that. A union instead: take back what
            // I lack, drop nothing (A7). Lacking nothing, there is nothing to do:
            // the peer repairs itself from my listing.
            p.full_in = None;
            return self.repair_union(host, peer, l, digest);
        }
        p.full_in = Some(FullIn { listing: l, asked: chunks.len(), answered: 0, fetched: vec![], since: self.now, digest, union: false });
        if chunks.is_empty() {
            return self.finish_full(host, peer);
        }
        for c in chunks {
            self.send(peer, Msg::FullWant { dots: c });
        }
    }

    /// Equal vectors, other versions: fetch the ones lost here and take them
    /// back (`restore_lost`). If none are lost here, the peer lacks some of
    /// mine: it repairs itself the same way when it compares.
    fn repair_union(&mut self, host: &mut dyn Host, peer: &str, l: Listing, digest: String) {
        // The sender's deltas wait for an ack covering its listing: I hold
        // its vector already (equal vectors), so ack once that is durable.
        self.ack_need.get_or_insert_with(VClock::new).join(&l.vs);
        self.acks_due(host);
        let lost = host.lost_wants(&l);
        if lost.is_empty() {
            // Nothing lost here. The same versions with another checksum:
            // their contents differ somewhere (U1 broken or damage): loud.
            let me = host.hello();
            if let (Some(mine), Ok(my)) = (me.digest, host.listing()) {
                if !digest.is_empty() && mine != digest && me.v == l.vs && same_versions(&my, &l) {
                    self.diverged(peer, &mine, &digest);
                }
            }
            return;
        }
        let chunks: Vec<Vec<Dot>> = lost.chunks(WANT_DOTS).map(|c| c.to_vec()).collect();
        let Some(p) = self.peers.get_mut(peer) else { return };
        p.full_in = Some(FullIn { listing: l, asked: chunks.len(), answered: 0, fetched: vec![], since: self.now, digest, union: true });
        self.stats.restores += 1;
        for c in chunks {
            self.send(peer, Msg::FullWant { dots: c });
        }
    }

    fn finish_full(&mut self, host: &mut dyn Host, peer: &str) {
        let Some(f) = self.peers.get_mut(peer).and_then(|p| p.full_in.take()) else { return };
        let from = self.peers.get(peer).map(|p| p.device.clone()).unwrap_or_default();
        let l = (!f.union).then_some(&f.listing);
        if let Err(HostError::Core(CoreError::Screened(x))) = host.screen_sender(&from, &f.listing.vs, &f.fetched, l) {
            return self.screened(peer, x.len());
        }
        if f.union {
            match host.restore_lost(&f.listing, &f.fetched) {
                Ok(ap) => {
                    if !ap.changed.is_empty() {
                        self.after_apply(host, peer, &ap, &f.listing.vs);
                    }
                    let me = host.hello();
                    if let (Some(mine), Ok(l)) = (me.digest, host.listing()) {
                        if !f.digest.is_empty() && me.v == f.listing.vs && mine != f.digest && same_versions(&l, &f.listing) {
                            self.diverged(peer, &mine, &f.digest);
                        }
                    }
                }
                Err(HostError::Core(CoreError::Screened(d))) => self.screened(peer, d.len()),
                Err(e) => self.error(format!("restoring lost versions from {}: {e}", self.peers.get(peer).map_or("?", |p| p.device.as_str()))),
            }
            return;
        }
        match host.apply_full(&f.listing, &f.fetched) {
            Ok(ap) => {
                self.stats.fulls_in += 1;
                self.after_apply(host, peer, &ap, &f.listing.vs);
                self.check_base(host);
                if host.hello().device != self.device || !self.peers.contains_key(peer) {
                    return;
                }
                // Equal vectors after a full reconcile must mean equal
                // checksums (§2.4). With equal vectors I may lack versions the
                // listing has that my vector covers (lost here: the join
                // treated them as deleted): fetch them and take them back, a
                // union (A7; the old answer, my listing `again`, made the
                // healthy side drop them too: `Y4.again_drops`). If I hold
                // exactly the listing's versions and the checksum still
                // differs, the same versions have different contents
                // somewhere: diverged.
                let me = host.hello();
                let Some(mine) = me.digest else { return };
                if f.digest.is_empty() || me.v != f.listing.vs || mine == f.digest {
                    return;
                }
                match host.listing() {
                    Ok(l) if same_versions(&l, &f.listing) => self.diverged(peer, &mine, &f.digest),
                    Ok(_) => self.repair_union(host, peer, f.listing, f.digest),
                    Err(_) => {} // own dots not durable: the next hello or ack compares again
                }
            }
            Err(HostError::Core(CoreError::Missing(_))) => self.send(peer, Msg::FullReq {}),
            Err(HostError::Core(CoreError::Screened(d))) => self.screened(peer, d.len()),
            Err(_) if self.no_space(host, "full reconcile") => {}
            Err(e) => {
                self.error(format!("full reconcile with {}: {e}", self.peers[peer].device));
            }
        }
    }

    fn serve_fetches(&mut self, host: &mut dyn Host, peer: &str) {
        while let Some(dots) = self.peers.get_mut(peer).and_then(|p| p.owe_fetch.pop_front()) {
            match host.fetch(&dots) {
                Ok(recs) => {
                    let d = Delta { records: recs, ..Default::default() };
                    let msgs = delta_messages_owned(d, self.cfg.delta_bytes);
                    let n = msgs.len().saturating_sub(1).max(1);
                    let mut parts: Vec<Vec<Record>> = msgs
                        .into_iter()
                        .filter_map(|m| match m {
                            Msg::Delta { records, .. } => Some(records),
                            _ => None,
                        })
                        .collect();
                    parts.resize(n, vec![]);
                    let last = parts.len() - 1;
                    for (i, records) in parts.into_iter().enumerate() {
                        self.send(peer, Msg::FullData { records, last: i == last });
                    }
                }
                Err(HostError::Core(CoreError::Missing(dots))) => self.send(peer, Msg::FullGone { dots }),
                Err(HostError::Core(CoreError::NotDurable)) => {
                    self.peers.get_mut(peer).unwrap().owe_fetch.push_front(dots);
                    self.ask_flush();
                    return;
                }
                Err(e) => {
                    self.error(format!("fetch: {e}"));
                    self.send(peer, Msg::FullGone { dots });
                }
            }
        }
    }

    // ------------------------------------------------------------ timers

    fn timers(&mut self, host: &mut dyn Host) {
        let now = self.now;
        // The relay's rest is over: connect again under the same id.
        if self.relay_rest_until.is_some_and(|t| now >= t) {
            self.relay_rest_until = None;
            self.out.push(Action::Reconnect { device: host.hello().device });
            self.note(Note::Status);
        }
        self.shunned.retain(|_, t| now < *t);
        // F2: the catch-up being taken stopped (peer gone, stalled): release
        // the others; still going: renew their hold.
        if let Some(c) = self.catchup_from.clone() {
            if !self.peers.get(&c).is_some_and(|p| p.asm_since.is_some() || p.full_in.is_some()) {
                self.catchup_done(host, &c, false);
                self.rehello_dropped(host);
            } else if now >= self.hold_sent_at + self.cfg.catchup_hold_ms / 2 {
                self.send_holds(host);
            }
        }
        self.send_due(host);
        // Refused chunks, stalled transfers and exchanges.
        let peers: Vec<String> = self.peers.keys().cloned().collect();
        for peer in &peers {
            let Some(p) = self.peers.get_mut(peer) else { continue };
            let stalled_asm = p.asm_since.is_some_and(|t| now >= t + self.cfg.stall_ms);
            let stalled_full = p.full_in.as_ref().is_some_and(|f| now >= f.since + self.cfg.stall_ms);
            if stalled_asm || stalled_full {
                p.rehello_at = None;
                p.asm = Assembler::new();
                p.asm_since = None;
                p.full_in = None;
                p.repairing = false;
                self.send_hello(host, peer);
            }
            self.repair_due(peer);
            self.pump(host, peer);
            self.saw_archive(peer, false);
        }
        let stall = self.cfg.stall_ms;
        let dead: Vec<(String, u32)> = self.incoming.iter().filter(|(_, r)| now >= r.since + stall).map(|(k, _)| k.clone()).collect();
        for k in dead {
            if let Some(r) = self.incoming.remove(&k) {
                self.release(&r.key);
                self.requeue(&r.key, true);
            }
        }
        let slow: Vec<(Key, u64)> = self.ranges.iter().filter(|(_, r)| now >= r.since + stall).map(|(k, _)| k.clone()).collect();
        for rk in slow {
            self.range_retry(&rk, "lost");
        }
        let silent: Vec<Key> = self
            .wants
            .iter()
            .filter(|(k, w)| matches!(w.at, WantAt::Flight(_)) && now >= w.since + stall && !self.incoming.values().any(|r| &r.key == *k))
            .map(|(k, _)| k.clone())
            .collect();
        for k in silent {
            self.release(&k);
            self.park_for(&k, 1000);
        }
        if self.next_unpark.is_some_and(|t| now >= t) {
            self.next_unpark = None;
            let due: Vec<(Key, Option<u64>)> = self
                .wants
                .iter()
                .filter_map(|(k, w)| match w.at {
                    WantAt::Parked(t) => Some((k.clone(), Some(t))),
                    _ => None,
                })
                .collect();
            for (k, t) in due {
                let t = t.unwrap_or(0);
                if now >= t {
                    self.unpark(&k);
                } else {
                    self.next_unpark = Some(self.next_unpark.map_or(t, |n| n.min(t)));
                }
            }
        }
        if self.rescan_at.is_some_and(|t| now >= t) {
            self.rescan_at = None;
            self.rescan(host);
        }
        if self.lo_at.is_some_and(|t| now >= t) {
            self.lo_at = None;
            if self.lo_full {
                self.recompute_local_only(host);
            } else {
                self.recount_acked(host);
            }
        }
        if self.save_at.is_some_and(|t| now >= t) {
            self.save_now();
        }
    }

    /// The recount when only acknowledgements arrived: an id
    /// leaves the local-only set when its record is on an archive and its
    /// original is now acknowledged, as the full recount would decide. (Its
    /// other work, such as forgetting the acknowledgements of dead records,
    /// waits for the next full one: any change of records asks for it.)
    fn recount_acked(&mut self, host: &mut dyn Host) {
        let mut changed = false;
        for id in std::mem::take(&mut self.lo_acked) {
            if !Machine::acked_for(&self.state.acks, host, &id) {
                continue;
            }
            // Direct set: its record must be covered by `safe_v` itself.
            if self.local_only.contains(&id) && !self.direct_records.contains(&id) {
                self.local_only.remove(&id);
                for p in self.peers.values_mut() {
                    p.offered.remove(&id);
                    p.asked.remove(&id);
                }
                changed = true;
            }
            changed |= self.local_originals.remove(&id);
            // Shown set: its record may be covered by what was heard too.
            if self.shown_only.contains(&id) && !self.local_records.contains(&id) {
                self.shown_only.remove(&id);
                changed = true;
            }
        }
        if changed {
            self.note(Note::Status);
        }
    }

    fn recompute_local_only(&mut self, host: &mut dyn Host) {
        self.lo_full = false;
        self.lo_acked.clear();
        // Hearsay only for archives this device's own records still call
        // archives (a host that cannot tell leaves it as filtered on arrival).
        if let Some(roles) = host.archive_whos() {
            let before = self.state.heard.acks.values().map(|m| m.len()).sum::<usize>();
            for m in self.state.heard.acks.values_mut() {
                m.retain(|w, _| roles.contains(w));
            }
            self.state.heard.acks.retain(|_, m| !m.is_empty());
            if self.state.heard.acks.values().map(|m| m.len()).sum::<usize>() != before {
                self.save_soon();
            }
        }
        let heard_now = self.state.heard.at == self.my_epoch().key();
        let safe = &self.state.safe_v;
        // What is shown also counts what other devices passed on (held_by).
        let mut shown_safe = safe.clone();
        if heard_now {
            shown_safe.join(&self.state.heard.v);
        }
        let acks = &self.state.acks;
        let heard = &self.state.heard.acks;
        let mut lo = BTreeSet::new();
        let mut shown = BTreeSet::new();
        let mut lr = BTreeSet::new();
        let mut dr = BTreeSet::new();
        let mut le = BTreeSet::new();
        let mut og = BTreeSet::new();
        let mut live = BTreeSet::new();
        host.items(&mut |r: &Record| {
            live.insert(r.id.clone());
            let rec_safe = r.vers.iter().all(|x| safe.covers(&x.dot));
            if !rec_safe {
                dr.insert(r.id.clone());
            }
            let shown_rec_safe = rec_safe || r.vers.iter().all(|x| shown_safe.covers(&x.dot));
            if !shown_rec_safe {
                lr.insert(r.id.clone());
                if r.vers.iter().any(|x| self.state.mine.contains(&x.dot.dev)) {
                    le.insert(r.id.clone());
                }
            }
            let acked = Machine::acked_for(acks, host, &r.id);
            let unacked_here = !acked && host.has_blob(&r.id, BlobKind::Original);
            if !rec_safe || unacked_here {
                lo.insert(r.id.clone());
            }
            let unknown_elsewhere = unacked_here && !Machine::acked_for(heard, host, &r.id);
            if !shown_rec_safe || unknown_elsewhere {
                shown.insert(r.id.clone());
            }
            if unknown_elsewhere && !self.state.fetched.contains_key(&r.id) {
                og.insert(r.id.clone());
            }
        });
        // A13: every write of this device (any record, deletes too) no
        // archive has shown it has.
        let me = host.hello();
        // G6: after a follow, own edits still in the log are in no replica
        // of this epoch (no dot yet): no archive here can have them.
        let writes: u64 = self.state.mine.iter().map(|d| if *d == me.device { me.counter } else { me.v.get(d) }.saturating_sub(shown_safe.get(d))).sum::<u64>() + self.pending_edits;
        let writes_changed = writes != self.local_writes;
        self.local_writes = writes;
        let kept = |s: &SyncState| s.acks.len() + s.heard.acks.len() + s.unverified.len() + s.vouched.len() + s.fetched.len();
        let before = kept(&self.state);
        // A record that died loses its acknowledgements: if it comes back
        // (another device's concurrent edit), its original must be
        // acknowledged again before it may be dropped (A5).
        self.state.acks.retain(|id, _| live.contains(id));
        self.state.heard.acks.retain(|id, _| live.contains(id));
        self.ack_whos = self.state.acks.values().flat_map(|m| m.keys().cloned()).collect();
        // Pins stay while the copy does (a peer may still see the item alive).
        self.state.vouched.retain(|id| host.has_blob(id, BlobKind::Original));
        self.state.fetched.retain(|id, _| host.has_blob(id, BlobKind::Original));
        // Unverified copies are forgotten only when they are gone (a dead
        // item's files stay for a while, and the item may come back).
        self.state.unverified.retain(|id| host.has_blob(id, BlobKind::Original));
        self.unverified.retain(|k| host.has_blob(&k.0, kind_of(k)));
        if kept(&self.state) != before {
            self.save_soon();
        }
        // Ids that left the set may come back (an edit revives a deleted
        // item): offer and ask for them again then.
        for p in self.peers.values_mut() {
            p.offered.retain(|id| lo.contains(id));
            p.asked.retain(|id| lo.contains(id));
        }
        let changed = lo != self.local_only || shown != self.shown_only || lr != self.local_records || le != self.local_edits || og != self.local_originals || writes_changed;
        self.local_only = lo;
        self.shown_only = shown;
        self.local_records = lr;
        self.direct_records = dr;
        self.local_edits = le;
        self.local_originals = og;
        // Offer what is new, or newly held (an item can be local-only for its
        // record before its original arrives).
        let archives: Vec<String> = self.peers.iter().filter(|(_, p)| p.ready() && p.archive()).map(|(k, _)| k.clone()).collect();
        for p in archives {
            let ids: Vec<String> = self.local_only.iter().filter(|id| !self.peers[&p].offered.contains(*id)).cloned().collect();
            self.offer(host, &p, ids);
        }
        // Ask the others what they heard of archives.
        let others: Vec<String> = self.peers.iter().filter(|(_, p)| p.ready() && p.heard && !p.archive()).map(|(k, _)| k.clone()).collect();
        for p in others {
            self.ask_who(host, &p);
        }
        if changed {
            self.note(Note::Status);
        }
    }

    /// The key epoch this device is in (the room's before a member list).
    fn my_epoch(&self) -> EpochId {
        self.me.as_ref().map(|m| m.2.clone()).unwrap_or_else(|| self.cfg.room.clone())
    }

    /// Ask a peer that is not an archive which archives acknowledged my
    /// local-only originals, as far as it heard (`who_has`, display only).
    /// The first question of a session goes out even with nothing to ask
    /// about when records or writes are local-only: the answer brings the
    /// archives' vector.
    fn ask_who(&mut self, host: &dyn Host, peer: &str) {
        if self.cfg.serve_frozen {
            return;
        }
        let Some(p) = self.peers.get(peer).filter(|p| p.ready() && p.heard && !p.archive()) else { return };
        let (acks, heard) = (&self.state.acks, &self.state.heard.acks);
        let ids: Vec<String> = self
            .local_only
            .iter()
            .filter(|id| !p.asked.contains(*id) && !Machine::acked_for(acks, host, id) && !Machine::acked_for(heard, host, id) && host.has_blob(id, BlobKind::Original))
            .cloned()
            .collect();
        let first = !p.who_sent && (self.local_writes > 0 || !self.local_records.is_empty());
        if ids.is_empty() && !first {
            return;
        }
        let p = self.peers.get_mut(peer).unwrap();
        p.who_sent = true;
        p.asked.extend(ids.iter().cloned());
        if ids.is_empty() {
            return self.send(peer, Msg::WhoHas { ids });
        }
        for c in ids.chunks(WHO_HAS_IDS) {
            self.send(peer, Msg::WhoHas { ids: c.to_vec() });
        }
    }

    /// `who_has`: pass on what this device knows of archive acknowledgements
    /// for those ids (its own, then what it heard) and of the archives' vector.
    fn answer_who_has(&mut self, peer: &str, ids: Vec<String>) {
        if !self.peers.get(peer).is_some_and(|p| p.ready() && p.heard) {
            return;
        }
        let epoch = self.my_epoch();
        let heard_now = self.state.heard.at == epoch.key();
        let mut acks = vec![];
        for id in ids.into_iter().take(WHO_HAS_IDS).filter(|id| valid_id(id)) {
            let mut by: BTreeMap<&String, &String> = BTreeMap::new();
            if let Some(m) = heard_now.then(|| self.state.heard.acks.get(&id)).flatten() {
                by.extend(m.iter());
            }
            if let Some(m) = self.state.acks.get(&id) {
                by.extend(m.iter());
            }
            acks.extend(by.into_iter().filter(|(_, fk)| !fk.is_empty()).map(|(who, fk)| HeldAck { id: id.clone(), who: who.clone(), fk: fk.clone() }));
        }
        let mut v = if self.state.safe_at == epoch.key() { self.state.safe_v.clone() } else { VClock::new() };
        if heard_now {
            v.join(&self.state.heard.v);
        }
        self.send(peer, Msg::HeldBy { acks, v, epoch });
    }

    /// May hearsay about `who` count here: a member of this epoch (when the
    /// member list is known), and an archive by this device's own records
    /// (when the host can read them)?
    fn heard_who_ok(&self, who: &str, roles: Option<&BTreeSet<String>>) -> bool {
        if who.len() > 200 || !(who.starts_with("m:") || who.starts_with("d:")) {
            return false;
        }
        // Never this device itself (any id it had): another device's "I have
        // it" says nothing of whether another archive does.
        if who.strip_prefix("d:").is_some_and(|d| self.state.mine.contains(d)) {
            return false;
        }
        if let (Some(mid), Some((me, _, at))) = (who.strip_prefix("m:"), &self.me) {
            if mid == me.as_str() || (self.tree.node(at).is_some_and(|n| n.doc.is_some()) && !self.tree.is_member(at, mid)) {
                return false;
            }
        }
        roles.is_none_or(|r| r.contains(who))
    }

    /// `held_by`: keep what this device asked for, from a member of its own
    /// epoch, about archives it knows as members (display only: `acks` and
    /// `safe_v` are untouched, so nothing is offered less and nothing dropped).
    fn got_held_by(&mut self, host: &dyn Host, peer: &str, acks: Vec<HeldAck>, v: VClock, epoch: EpochId) {
        let my = self.my_epoch();
        let Some(p) = self.peers.get(peer).filter(|p| p.ready() && p.heard && p.who_sent) else { return };
        if epoch != my {
            return;
        }
        let roles = host.archive_whos();
        let mut changed = false;
        if self.state.heard.at != my.key() {
            self.state.heard.at = my.key().to_string();
            self.state.heard.v = VClock::new();
            changed = true;
        }
        let ok: Vec<HeldAck> = acks.into_iter().take(HELD_ACKS_MAX).filter(|a| !a.fk.is_empty() && valid_id(&a.id) && p.asked.contains(&a.id) && self.heard_who_ok(&a.who, roles.as_ref())).collect();
        for a in ok {
            let m = self.state.heard.acks.entry(a.id).or_default();
            if m.get(&a.who) != Some(&a.fk) {
                m.insert(a.who, a.fk);
                changed = true;
            }
        }
        if v.iter().count() <= HELD_V_MAX && !self.state.heard.v.dominates(&v) {
            self.state.heard.v.join(&v);
            changed = true;
        }
        if changed {
            self.lo_soon();
            self.save_soon();
        }
    }

    /// Tell an archive which originals are only here (it fetches or acks them).
    fn offer(&mut self, host: &dyn Host, peer: &str, ids: Vec<String>) {
        if self.cfg.hold_originals {
            return; // nothing is sent while paused
        }
        let Some(p) = self.peers.get_mut(peer) else { return };
        let acks = &self.state.acks;
        let ids: Vec<String> = ids.into_iter().filter(|id| !Machine::acked_for(acks, host, id) && !p.offered.contains(id) && host.has_blob(id, BlobKind::Original)).collect();
        for id in &ids {
            p.offered.insert(id.clone());
        }
        for c in ids.chunks(OFFER_IDS) {
            self.send(peer, Msg::BlobOffer { ids: c.to_vec() });
        }
    }

    fn rescan(&mut self, host: &mut dyn Host) {
        // What was set aside as unreadable may be readable by now (a folder opened).
        self.bf_q.append(&mut self.bf_later);
        let mut fresh: Vec<Key> = vec![];
        for kind in [BlobKind::Thumb, BlobKind::Original] {
            let missing: BTreeSet<String> = if self.backfills(kind) { host.missing_blobs(kind).into_iter().collect() } else { BTreeSet::new() };
            // Back-fill wants of blobs no longer missing (arrived, item gone).
            let drop: Vec<Key> = self
                .wants
                .iter()
                .filter(|(k, w)| {
                    k.1 == (kind == BlobKind::Original)
                        && !w.user
                        && !matches!(w.at, WantAt::Flight(_) | WantAt::Finishing)
                        && !missing.contains(&k.0)
                        && !self.dropped.contains(k)
                        // Offered ones may come before their record.
                        && (w.offered_by.is_empty() || host.has_blob(&k.0, kind))
                })
                .map(|(k, _)| k.clone())
                .collect();
            for k in drop {
                self.wants.remove(&k);
            }
            for id in missing.into_iter().filter(|id| valid_id(id)) {
                let k = (id, kind == BlobKind::Original);
                if !self.wants.contains_key(&k) {
                    self.wants.insert(k.clone(), Want::new(false));
                    fresh.push(k);
                } else if let Some(w) = self.wants.get_mut(&k) {
                    w.backfill = true;
                }
            }
        }
        // Newly missing blobs: a few are news (ahead of the backlog), many are a backlog (behind it).
        if fresh.len() <= FRESH_FRONT {
            for k in fresh.into_iter().rev() {
                self.bf_q.push_front(k);
            }
        } else {
            self.bf_q.extend(fresh);
        }
        self.user_q.retain(|k| self.wants.contains_key(k));
        self.bf_q.retain(|k| self.wants.contains_key(k));
    }

    // ------------------------------------------------------------ blobs: requesting

    fn want(&mut self, host: &mut dyn Host, id: &str, kind: BlobKind, user: bool) {
        if !valid_id(id) {
            return;
        }
        if host.has_blob(id, kind) {
            self.note(Note::BlobReady { id: id.to_string(), kind });
            return;
        }
        let k = key(id, kind);
        let focus = user && self.is_focus(&k);
        let w = self.wants.entry(k.clone()).or_insert_with(|| Want::new(user));
        let was_user = w.user;
        w.user |= user;
        w.noted = false;
        if user {
            w.direct_noted = false;
            w.space_noted = false;
        }
        match w.at {
            WantAt::Queued if !was_user && user => self.user_q.push_front(k),
            WantAt::Queued if self.user_q.contains(&k) || self.bf_q.contains(&k) => {}
            WantAt::Queued => {
                if user {
                    self.user_q.push_front(k)
                } else {
                    self.bf_q.push_back(k)
                }
            }
            WantAt::Parked(_) => {
                w.tried.clear();
                w.fails = 0;
                self.unpark(&k);
            }
            _ => {}
        }
        // The one looked at is asked for again at once when it was in the background.
        if focus {
            let k = key(id, kind);
            self.promote_focus(host, &k);
        }
    }

    fn is_focus(&self, k: &Key) -> bool {
        k.1 && self.focus.as_deref() == Some(k.0.as_str())
    }

    /// `Input::FocusOriginal`: the original
    /// the user looks at goes first. Every other original that was asked for
    /// as a user request is taken to the background: queued ones to the front
    /// of the back-fill queue (in their order), ones in flight on a direct
    /// path are asked for again from what is here with `user: false`, which
    /// the holder answers as it answers any repeated request (it replaces the
    /// stream, user streams first), so nothing changes on its side. They keep
    /// downloading. Looking at nothing (`None`) only lets go of the focus: the
    /// ones in the background stay there (the viewer is closed, nobody waits
    /// for them), and a new request is a user request as before.
    fn focus_original(&mut self, host: &mut dyn Host, id: Option<String>) {
        let id = id.filter(|i| valid_id(i));
        if self.focus == id {
            return;
        }
        self.focus = id;
        let Some(fid) = self.focus.clone() else { return };
        let fk = (fid, true);
        // Queued: in their queue order.
        let mut seen: BTreeSet<Key> = BTreeSet::new();
        let queued: Vec<Key> = self
            .user_q
            .iter()
            .filter(|k| k.1 && **k != fk && self.wants.get(*k).is_some_and(|w| w.user && w.at == WantAt::Queued))
            .filter(|k| seen.insert((*k).clone()))
            .cloned()
            .collect();
        for k in &queued {
            if let Some(w) = self.wants.get_mut(k) {
                w.user = false;
                w.kept = true;
            }
        }
        self.user_q.retain(|k| !seen.contains(k));
        for k in queued.into_iter().rev() {
            self.bf_q.push_front(k);
        }
        // The rest (in flight, parked).
        let rest: Vec<Key> = self.wants.iter().filter(|(k, w)| k.1 && **k != fk && w.user && !matches!(w.at, WantAt::Finishing)).map(|(k, _)| k.clone()).collect();
        for k in rest {
            self.demote(host, &k);
        }
        // The one now looked at, when it was asked for before.
        if self.wants.get(&fk).is_some_and(|w| w.user || w.kept) {
            self.promote_focus(host, &fk);
        }
    }

    /// A user request that is not looked at: in the background (see
    /// [`Machine::focus_original`]). Not a want in flight through a tunnel:
    /// the holder lets a user request cross it and no other (it is small
    /// then, and will end soon).
    fn demote(&mut self, host: &mut dyn Host, k: &Key) {
        let Some(w) = self.wants.get_mut(k) else { return };
        match w.at.clone() {
            WantAt::Flight(peer) => {
                if !self.peers.get(&peer).is_some_and(|p| p.path == Path::Direct) {
                    return;
                }
                let was = w.slot;
                w.user = false;
                w.kept = true;
                w.slot = Slot::Bg;
                if was != Slot::Bg {
                    if let Some(p) = self.peers.get_mut(&peer) {
                        p.free_slot(was);
                        p.take_slot(Slot::Bg);
                    }
                    self.reask(host, k, false);
                }
            }
            WantAt::Finishing => {}
            at => {
                // Parked: it is queued in the background when it wakes.
                w.user = false;
                w.kept = true;
                if at == WantAt::Queued && !self.bf_q.contains(k) {
                    self.bf_q.push_front(k.clone());
                }
            }
        }
    }

    /// The focus original is a user request, with the focus slot when it is
    /// in flight in the background and the slot is free.
    fn promote_focus(&mut self, host: &mut dyn Host, k: &Key) {
        let Some(w) = self.wants.get_mut(k) else { return };
        w.user = true;
        match w.at.clone() {
            WantAt::Queued => {
                if !self.user_q.contains(k) {
                    self.bf_q.retain(|x| x != k);
                    self.user_q.push_front(k.clone());
                }
            }
            WantAt::Flight(peer) if w.slot == Slot::Bg => {
                let Some(p) = self.peers.get_mut(&peer) else { return };
                let to = if p.w_focus == 0 { Slot::Focus } else { Slot::User };
                p.free_slot(Slot::Bg);
                p.take_slot(to);
                w.slot = to;
                self.reask(host, k, true);
            }
            _ => {}
        }
    }

    /// Ask the peer a want is in flight with again, from what is here, with
    /// another priority. The holder replaces the stream. The old stream's
    /// chunks still on the way are dropped here (no `incoming` entry takes
    /// them): kept, they would grow the part past the offset the new stream
    /// starts at, and its `blob_start` would find the part and the offset
    /// apart and drop the part (`blob_start`).
    fn reask(&mut self, host: &mut dyn Host, k: &Key, user: bool) {
        let Some(WantAt::Flight(peer)) = self.wants.get(k).map(|w| w.at.clone()) else { return };
        // What the part holds now: the old stream's `next` is what its chunks wrote.
        let offset = self.incoming.iter().find(|((q, _), r)| *q == peer && r.key == *k).map(|(_, r)| r.next.max(r.skip)).unwrap_or_else(|| host.blob_partial(&k.0, kind_of(k)));
        self.incoming.retain(|_, r| r.key != *k);
        if let Some(w) = self.wants.get_mut(k) {
            w.since = self.now;
            w.renew = Some(offset);
        }
        self.send(&peer, Msg::BlobWant { id: k.0.clone(), kind: kind_of(k), offset, user });
    }

    fn requeue(&mut self, k: &Key, front: bool) {
        let Some(w) = self.wants.get_mut(k) else { return };
        if w.at == WantAt::Queued || w.at == WantAt::Finishing {
            return;
        }
        w.at = WantAt::Queued;
        let q = if w.user { &mut self.user_q } else { &mut self.bf_q };
        if front {
            q.push_front(k.clone());
        } else {
            q.push_back(k.clone());
        }
    }

    fn unpark(&mut self, k: &Key) {
        if let Some(w) = self.wants.get_mut(k) {
            if matches!(w.at, WantAt::Parked(_)) {
                w.tunnel = false;
                w.direct_noted = false;
                w.no_space = false;
                self.requeue(k, false);
            }
        }
    }

    /// A file did not fit: this want waits for room (no retry timer, no
    /// request until `Host::file_space_ok` says so), not for a back-off.
    fn park_no_space(&mut self, k: &Key) {
        self.file_wait = true;
        let Some(w) = self.wants.get_mut(k) else { return };
        w.at = WantAt::Parked(0);
        w.no_space = true;
        w.tried.clear();
        self.tell_no_space();
    }

    /// Tell the user of each original still waiting for room, once.
    fn tell_no_space(&mut self) {
        let mut told = vec![];
        for (k, w) in self.wants.iter_mut() {
            if w.user && k.1 && !w.space_noted {
                w.space_noted = true;
                told.push(k.clone());
            }
        }
        for k in told {
            self.out.push(Action::Note { note: Note::BlobNoSpace { id: k.0.clone(), kind: BlobKind::Original } });
        }
    }

    fn park(&mut self, k: &Key, tunnel: bool) {
        let Some(w) = self.wants.get(k) else { return };
        let d = (self.cfg.retry_ms.saturating_mul(1u64 << w.fails.min(16))).min(self.cfg.retry_max_ms);
        self.park_for(k, d);
        if let Some(w) = self.wants.get_mut(k) {
            w.fails += 1;
            w.tunnel |= tunnel;
        }
    }

    /// A policy wait (direct-only, or a holder's `blob_none tunnel`): retry
    /// soon, because the peer may finish its handshake or change path at any
    /// moment. A direct path also unparks it at once (`unpark`).
    fn park_policy(&mut self, k: &Key) {
        self.park_for(k, 1000);
        if let Some(w) = self.wants.get_mut(k) {
            w.tunnel = true;
        }
    }

    fn park_for(&mut self, k: &Key, ms: u64) {
        let until = self.now + ms;
        if let Some(w) = self.wants.get_mut(k) {
            w.at = WantAt::Parked(until);
            w.tried.clear();
            self.next_unpark = Some(self.next_unpark.map_or(until, |n| n.min(until)));
        }
    }

    fn release(&mut self, k: &Key) {
        let Some(w) = self.wants.get_mut(k) else { return };
        if let WantAt::Flight(peer) = &w.at {
            if let Some(p) = self.peers.get_mut(peer) {
                p.free_slot(w.slot);
            }
            w.at = WantAt::Parked(0);
            w.renew = None;
        }
    }

    /// May this peer be asked for this blob (requester side)?
    fn ask_ok(&self, p: &Peer, peer: &str, k: &Key, w: &Want) -> bool {
        !k.1 || w.user || w.kept || p.path == Path::Direct || (w.offered_by.contains(peer) && p.role == Some(Role::Cache))
    }

    /// A back-fill original that goes behind the others: this host cannot
    /// read its item (a locked folder not opened here), so it cannot be shown.
    /// Not one the user asked for before, nor one a cache offered (it may be
    /// the only copy). An archive's offer does not count: the only archive of
    /// a library offers a new one every original it has.
    fn waits_behind(&self, host: &dyn Host, k: &Key) -> bool {
        let urgent = |w: &Want| w.kept || w.offered_by.iter().any(|p| self.peers.get(p).is_some_and(|p| p.role == Some(Role::Cache)));
        k.1 && self.wants.get(k).is_some_and(|w| !urgent(w)) && !host.readable(&k.0)
    }

    /// Send queued blob requests to peers with free slots: user requests
    /// first (their own slots), then back-fill (originals of readable items
    /// before the rest). Preference: direct path, peers that offered the
    /// blob, archives.
    fn dispatch(&mut self, host: &mut dyn Host) {
        if !host.space_ok() {
            // Nothing new is requested while there is no room; wants stay
            // queued and go out once there is (F1 unchanged: nothing is
            // evicted to make room).
            self.space_wait |= !self.peers.is_empty();
            self.tell_no_space();
            return;
        }
        if !host.file_space_ok() {
            // The replica has room, files have none: keep receiving records,
            // request no file (a download would only fail again). The wants
            // stay queued; users waiting for an original are told.
            self.file_wait = true;
            self.tell_no_space();
            return;
        }
        for user in [true, false] {
            let mut deferred = vec![];
            let mut scanned = 0;
            // The focus original is asked for first, with a slot of its own
            // when the user slots are taken.
            let mut focus_open = user && self.focus_queued();
            if focus_open {
                let fk = (self.focus.clone().unwrap_or_default(), true);
                self.user_q.retain(|k| *k != fk);
                self.user_q.push_front(fk);
            }
            loop {
                let free = self.peers.values().any(|p| p.ready() && if user { p.w_user < self.cfg.user_slots || (focus_open && p.w_focus == 0) } else { p.w_bf < self.cfg.backfill_slots });
                if !free || scanned >= SCAN {
                    break;
                }
                let next = if user {
                    self.user_q.pop_front()
                } else if let Some(k) = self.bf_q.pop_front() {
                    // Judged here, not when queued: the host's index may lag
                    // behind the records, and retries queue in any order.
                    if self.waits_behind(host, &k) {
                        self.bf_later.push_back(k);
                        continue;
                    }
                    Some(k)
                } else {
                    self.bf_later.pop_front()
                };
                let Some(k) = next else { break };
                let Some(w) = self.wants.get(&k) else { continue };
                if w.at != WantAt::Queued || w.user != user {
                    continue;
                }
                let is_focus = user && focus_open && self.is_focus(&k);
                if is_focus {
                    focus_open = false;
                }
                if self.dropped.contains(&k) {
                    deferred.push(k); // still on disk until this call's actions run
                    scanned += 1;
                    continue;
                }
                if host.has_blob(&k.0, kind_of(&k)) || !valid_id(&k.0) {
                    self.wants.remove(&k);
                    continue;
                }
                let mut best: Option<(u32, String)> = None;
                let mut any = false;
                let rule = host.relay_rule(&k.0, kind_of(&k));
                // A direct-only original waits for a direct path even while
                // the only peer is still handshaking; with no peer at all it
                // is simply unavailable.
                let mut policy = rule == RelayRule::DirectOnly && !self.peers.is_empty();
                for (name, p) in &self.peers {
                    if !p.ready() || w.tried.contains(name) {
                        continue;
                    }
                    if p.path == Path::Tunnel && rule == RelayRule::DirectOnly {
                        continue;
                    }
                    if !self.ask_ok(p, name, &k, w) {
                        policy = true;
                        continue;
                    }
                    any = true;
                    let has_slot = if user { p.w_user < self.cfg.user_slots || (is_focus && p.w_focus == 0) } else { p.w_bf < self.cfg.backfill_slots };
                    if !has_slot {
                        continue;
                    }
                    let rank = (p.path == Path::Direct) as u32 * 4 + w.offered_by.contains(name) as u32 * 2 + p.archive() as u32;
                    if best.as_ref().map_or(true, |(r, _)| rank > *r) {
                        best = Some((rank, name.clone()));
                    }
                }
                match best {
                    Some((_, peer)) => {
                        let offset = host.blob_partial(&k.0, kind_of(&k));
                        let p = self.peers.get_mut(&peer).unwrap();
                        let slot = if !user {
                            Slot::Bg
                        } else if is_focus && p.w_focus == 0 {
                            Slot::Focus
                        } else {
                            Slot::User
                        };
                        p.take_slot(slot);
                        let tunnel = p.path == Path::Tunnel;
                        let w = self.wants.get_mut(&k).unwrap();
                        w.at = WantAt::Flight(peer.clone());
                        w.slot = slot;
                        w.renew = None;
                        w.since = self.now;
                        // Behind a tunnel the holder lets a user request cross and no other.
                        let wire_user = user || (w.kept && tunnel);
                        self.send(&peer, Msg::BlobWant { id: k.0.clone(), kind: kind_of(&k), offset, user: wire_user });
                    }
                    None if any => {
                        scanned += 1;
                        deferred.push(k);
                    }
                    None => {
                        scanned += 1;
                        self.no_holder(k, policy);
                    }
                }
            }
            let q = if user { &mut self.user_q } else { &mut self.bf_q };
            for k in deferred.into_iter().rev() {
                q.push_front(k);
            }
        }
    }

    /// The focus original is a queued user request.
    fn focus_queued(&self) -> bool {
        self.focus.as_ref().is_some_and(|id| self.wants.get(&(id.clone(), true)).is_some_and(|w| w.user && w.at == WantAt::Queued))
    }

    fn note_waiting_direct(&mut self, k: &Key) {
        if !self.wants.get(k).is_some_and(|w| w.user && !w.direct_noted) {
            return;
        }
        if let Some(w) = self.wants.get_mut(k) {
            w.direct_noted = true;
        }
        self.out.push(Action::Note { note: Note::BlobWaitingDirect { id: k.0.clone(), kind: kind_of(k) } });
    }

    fn no_holder(&mut self, k: Key, policy: bool) {
        // A holder that refused with `blob_none tunnel` (or an earlier policy
        // park) makes this a direct-only wait even when the peer is now in
        // `tried` and ask_ok is not consulted again. With no peer at all it
        // is simply offline, not a policy wait.
        let policy = policy || (!self.peers.is_empty() && self.wants.get(&k).is_some_and(|w| w.tunnel));
        if policy {
            self.note_waiting_direct(&k);
        }
        let w = self.wants.get_mut(&k).unwrap();
        if w.user {
            if !policy && !w.noted {
                w.noted = true;
                self.out.push(Action::Note { note: Note::BlobUnavailable { id: k.0.clone(), kind: kind_of(&k) } });
            }
            if !w.backfill {
                if policy {
                    // Held behind a tunnel by someone who will not send: keep
                    // it for a direct path (and retry soon: the peer may be
                    // finishing its handshake).
                    w.at = WantAt::Parked(0);
                    return self.park_policy(&k);
                }
                self.wants.remove(&k);
                return;
            }
            w.user = false;
        }
        w.at = WantAt::Parked(0);
        if policy {
            self.park_policy(&k);
        } else {
            self.park(&k, false);
        }
    }

    fn blob_start(&mut self, host: &mut dyn Host, peer: &str, id: String, kind: BlobKind, stream: u32, offset: u64, total: u64) {
        if stream >= RANGE_STREAM_BASE {
            return self.range_start(peer, id, kind, stream, offset, total);
        }
        let k = key(&id, kind);
        if !self.wants.get(&k).is_some_and(|w| w.at == WantAt::Flight(peer.to_string())) {
            return; // not asked (any more): its chunks are ignored
        }
        // Larger than any file of this kind may be: refused like a holder
        // that does not have it (a broken peer cannot fill the disk).
        let max = if kind == BlobKind::Original { MAX_ORIGINAL } else { MAX_PREVIEW };
        if total > max {
            self.error(format!("{} of {id} from {} claims {total} bytes; refused", kind_name(kind), self.peers.get(peer).map_or("?", |p| p.device.as_str())));
            self.release(&k);
            if let Some(w) = self.wants.get_mut(&k) {
                w.tried.insert(peer.to_string());
            }
            self.requeue(&k, false);
            return;
        }
        if self.peers.get(peer).is_some_and(|p| p.path == Path::Tunnel)
            && (total > RELAY_BLOB_CAP || host.relay_rule(&id, kind) == RelayRule::DirectOnly)
        {
            // The holder must not have sent this on a tunnel. Do not write a
            // byte; wait for a direct path (or another holder on one).
            self.release(&k);
            self.note_waiting_direct(&k);
            self.park_policy(&k);
            return;
        }
        let partial = host.blob_partial(&id, kind);
        let mut skip = 0;
        if offset != partial {
            // The request was sent again (`reask`) from this offset and the
            // old stream's start came first: its bytes are in the part
            // already. The new stream re-sends them; they are taken, not written.
            let twin = offset < partial && partial <= total && self.wants.get(&k).is_some_and(|w| w.renew == Some(offset));
            if twin {
                skip = partial;
            } else {
                self.out.push(Action::AbortBlob { id: id.clone(), kind });
                if offset != 0 {
                    // It did not resume where asked: ask again from the start.
                    self.release(&k);
                    self.requeue(&k, true);
                    return;
                }
            }
        }
        if let Some(w) = self.wants.get_mut(&k) {
            w.since = self.now;
            if skip > 0 {
                w.renew = None;
            }
        }
        self.incoming.retain(|_, r| r.key != k);
        if offset >= total {
            self.finish_blob(peer, k, total);
            return;
        }
        self.incoming.insert((peer.to_string(), stream), Recv { key: k, total, next: offset, since: self.now, skip });
    }

    fn finish_blob(&mut self, peer: &str, k: Key, total: u64) {
        if let Some(w) = self.wants.get_mut(&k) {
            if let WantAt::Flight(_) = w.at {
                let p = self.peers.get_mut(peer);
                if let Some(p) = p {
                    p.free_slot(w.slot);
                }
            }
            w.at = WantAt::Finishing;
        }
        self.finishing.insert(k.clone(), peer.to_string());
        self.out.push(Action::FinishBlob { id: k.0.clone(), kind: kind_of(&k), total });
    }

    fn blob_in(&mut self, host: &mut dyn Host, peer: &str, stream: u32, offset: u64, data: Vec<u8>) {
        let sk = (peer.to_string(), stream);
        if data.is_empty() {
            return; // no progress (and no stall timer reset)
        }
        if stream >= RANGE_STREAM_BASE {
            return self.range_in(peer, stream, offset, data);
        }
        if self.peers.get(peer).is_some_and(|p| p.path == Path::Tunnel)
            && self.incoming.get(&sk).is_some_and(|r| r.total > RELAY_BLOB_CAP || host.relay_rule(&r.key.0, kind_of(&r.key)) == RelayRule::DirectOnly)
        {
            // Its part stays: resumed on a direct path.
            let r = self.incoming.remove(&sk).unwrap();
            self.release(&r.key);
            self.note_waiting_direct(&r.key);
            self.park_policy(&r.key);
            return;
        }
        let Some(r) = self.incoming.get_mut(&sk) else { return };
        if offset != r.next || offset + data.len() as u64 > r.total {
            let r = self.incoming.remove(&sk).unwrap();
            self.out.push(Action::AbortBlob { id: r.key.0.clone(), kind: kind_of(&r.key) });
            self.error(format!("blob {} from {peer}: chunk at {offset}, expected {}", r.key.0, r.next));
            self.release(&r.key);
            self.requeue(&r.key, false);
            return;
        }
        r.next += data.len() as u64;
        r.since = self.now;
        let (k, done, total, skip) = (r.key.clone(), r.next == r.total, r.total, r.skip);
        if let Some(p) = self.peers.get_mut(peer) {
            p.bytes_in += data.len() as u64;
        }
        if let Some(w) = self.wants.get_mut(&k) {
            w.since = self.now;
        }
        // Bytes the part holds already (below `skip`) are taken, not written again.
        let cut = (skip.saturating_sub(offset) as usize).min(data.len());
        if cut < data.len() {
            self.out.push(Action::WriteBlob { id: k.0.clone(), kind: kind_of(&k), offset: offset + cut as u64, total, data: data[cut..].to_vec() });
        }
        if done {
            self.incoming.remove(&sk);
            self.finish_blob(peer, k, total);
        }
    }

    // ------------------------------------------------------------ range previews: requesting (B'1)

    /// The best peer to ask for a range, or why there is none: a direct path
    /// that said `range` in its hello, not asked already; the one feeding the
    /// whole-file download first (it surely holds the file), then peers that
    /// offered it, then archives.
    fn pick_range_peer(&self, k: &Key, tried: &BTreeSet<String>) -> Result<String, &'static str> {
        let (mut ready, mut direct) = (false, false);
        let mut best: Option<(u32, &String)> = None;
        for (name, p) in &self.peers {
            if !p.ready() {
                continue;
            }
            ready = true;
            if p.path != Path::Direct {
                continue;
            }
            direct = true;
            if !p.range || tried.contains(name) {
                continue;
            }
            let w = self.wants.get(k);
            let rank = w.is_some_and(|w| w.at == WantAt::Flight(name.clone())) as u32 * 4 + w.is_some_and(|w| w.offered_by.contains(name)) as u32 * 2 + p.archive() as u32;
            if best.map_or(true, |(r, _)| rank > r) {
                best = Some((rank, name));
            }
        }
        match best {
            Some((_, name)) => Ok(name.clone()),
            None if !ready => Err("offline"),
            None if !direct => Err("no_direct"),
            None => Err("no_range"),
        }
    }

    fn range_fail(&mut self, rk: &(Key, u64), reason: &str) {
        if self.ranges.remove(rk).is_some() {
            self.out.push(Action::RangeFailed { id: rk.0 .0.clone(), kind: kind_of(&rk.0), offset: rk.1, reason: reason.to_string() });
        }
    }

    /// The peer this range was asked of cannot give it: ask the next one, or
    /// report failure. Once its stream started the bytes are already partly
    /// out, so it ends as `lost` instead.
    fn range_retry(&mut self, rk: &(Key, u64), why: &str) {
        let Some(r) = self.ranges.get(rk) else { return };
        if r.stream.is_some() {
            return self.range_fail(rk, "lost");
        }
        let mut tried = r.tried.clone();
        tried.insert(r.peer.clone());
        let len = r.len;
        match self.pick_range_peer(&rk.0, &tried) {
            Ok(peer) => {
                let r = self.ranges.get_mut(rk).unwrap();
                r.tried = tried;
                r.peer = peer.clone();
                r.since = self.now;
                self.send(&peer, Msg::BlobRange { id: rk.0 .0.clone(), kind: kind_of(&rk.0), offset: rk.1, len });
            }
            Err(_) => {
                self.ranges.get_mut(rk).unwrap().tried = tried;
                self.range_fail(rk, why);
            }
        }
    }

    /// Every range asked of this peer (it went away or its path is no longer direct).
    fn ranges_of_peer(&mut self, peer: &str) {
        let rks: Vec<(Key, u64)> = self.ranges.iter().filter(|(_, r)| r.peer == peer).map(|(k, _)| k.clone()).collect();
        for rk in rks {
            self.range_retry(&rk, "lost");
        }
    }

    fn want_range(&mut self, host: &mut dyn Host, id: String, kind: BlobKind, offset: u64, len: u64) {
        let k = key(&id, kind);
        let rk = (k.clone(), offset);
        let why = if !valid_id(&id) || len == 0 || len > MAX_RANGE_LEN || offset.checked_add(len).is_none() {
            Some("invalid")
        } else if host.has_blob(&id, kind) {
            Some("held")
        } else {
            None
        };
        if let Some(why) = why {
            self.out.push(Action::RangeFailed { id, kind, offset, reason: why.to_string() });
            return;
        }
        if self.ranges.contains_key(&rk) {
            return; // the same range is on its way
        }
        match self.pick_range_peer(&k, &BTreeSet::new()) {
            Ok(peer) => {
                self.ranges.insert(rk, RangeReq { len, peer: peer.clone(), tried: BTreeSet::new(), stream: None, next: offset, end: offset, total: 0, since: self.now });
                self.send(&peer, Msg::BlobRange { id, kind, offset, len });
            }
            Err(why) => self.out.push(Action::RangeFailed { id, kind, offset, reason: why.to_string() }),
        }
    }

    /// The holder's `blob_start` for a range stream.
    fn range_start(&mut self, peer: &str, id: String, kind: BlobKind, stream: u32, offset: u64, total: u64) {
        let rk = (key(&id, kind), offset);
        let direct = self.peers.get(peer).is_some_and(|p| p.path == Path::Direct);
        let Some(r) = self.ranges.get_mut(&rk) else { return };
        if r.peer != peer || r.stream.is_some() {
            return; // not asked (any more) or already started
        }
        let max = if kind == BlobKind::Original { MAX_ORIGINAL } else { MAX_PREVIEW };
        if !direct || total > max || offset >= total {
            // As a holder that does not have it (the tunnel check mirrors a
            // holder that ignored the direct-only rule: no byte is taken).
            return self.range_retry(&rk, "refused");
        }
        r.stream = Some(stream);
        r.next = offset;
        r.end = (offset + r.len).min(total);
        r.total = total;
        r.since = self.now;
    }

    /// A chunk of a range stream: handed to the host, never written.
    fn range_in(&mut self, peer: &str, stream: u32, offset: u64, data: Vec<u8>) {
        let Some(rk) = self.ranges.iter().find(|(_, r)| r.peer == peer && r.stream == Some(stream)).map(|(k, _)| k.clone()) else { return };
        if self.peers.get(peer).is_some_and(|p| p.path == Path::Tunnel) {
            return self.range_fail(&rk, "lost");
        }
        let r = self.ranges.get_mut(&rk).unwrap();
        if offset != r.next || offset + data.len() as u64 > r.end {
            let expected = r.next;
            self.error(format!("range of {} from {peer}: chunk at {offset}, expected {expected}", rk.0 .0));
            return self.range_fail(&rk, "lost");
        }
        r.next += data.len() as u64;
        r.since = self.now;
        let (total, done) = (r.total, r.next == r.end);
        if let Some(p) = self.peers.get_mut(peer) {
            p.bytes_in += data.len() as u64;
        }
        self.out.push(Action::RangeData { id: rk.0 .0.clone(), kind: kind_of(&rk.0), offset, total, data });
        if done {
            self.ranges.remove(&rk);
        }
    }

    fn blob_stored(&mut self, host: &mut dyn Host, id: &str, kind: BlobKind, result: Result<(), String>, verdict: Verdict, fk: String) {
        let k = key(id, kind);
        let from = self.finishing.remove(&k);
        match result {
            Ok(()) if verdict == Verdict::Bad => {
                // The bytes arrived intact (every chunk is authenticated) but
                // do not open with the item's key: the holder's copy, or the
                // write here, is damaged. The host did not keep it; ask
                // another holder first (this one again after the back-off).
                self.stats.bad_blobs += 1;
                self.error(format!("{} of {id} from {} does not open with the item's key; fetching it again", kind_name(kind), from.as_deref().and_then(|p| self.peers.get(p)).map_or("?", |p| p.device.as_str())));
                if let Some(w) = self.wants.get_mut(&k) {
                    w.at = WantAt::Parked(0);
                    if let Some(src) = &from {
                        w.tried.insert(src.clone());
                    }
                    self.requeue(&k, true);
                }
            }
            Ok(()) => {
                self.wants.remove(&k);
                // The host may have evicted the copy between storing it and this
                // action (a cache does so on an archive's acknowledgement). Never
                // vouch for a copy that is gone: the acknowledgement would let a
                // peer drop its own copy on the word of a device that no longer
                // has one (found by web/tests/sync_sim.mjs seed 28).
                if !host.has_blob(id, kind) {
                    self.set_unverified(&k, false);
                    self.state.vouched.remove(id);
                    self.lo_soon();
                    return;
                }
                if kind == BlobKind::Original && self.cfg.note_fetched && self.cfg.role == Role::Cache {
                    if let Some(who) = from.as_deref().and_then(|p| self.peers.get(p)).map(|p| p.who().to_string()) {
                        self.state.fetched.insert(id.to_string(), who);
                        self.save_soon();
                    }
                }
                self.note(Note::BlobReady { id: id.to_string(), kind });
                let verified = verdict == Verdict::Good && !fk.is_empty();
                self.set_unverified(&k, !verified);
                // (No "it came from an archive and opened here" shortcut: the
                // key it opened with may lose the merge, A11. The archive's
                // own blob_have with its key is what counts.)
                let fk = if verified { fk } else { String::new() };
                // "I have it on disk" (§6): to every peer for originals (any
                // of them may be waiting to drop its copy), to the sender for
                // previews. Unverified: says where it is, permits no eviction.
                let to: Vec<String> = if kind == BlobKind::Original { self.peers.iter().filter(|(_, p)| p.ready()).map(|(k, _)| k.clone()).collect() } else { from.into_iter().filter(|p| self.peers.contains_key(p)).collect() };
                self.vouch(id, kind, verified);
                for p in to {
                    self.send(&p, Msg::BlobHave { id: id.to_string(), kind, verified, fk: fk.clone() });
                }
                self.lo_soon();
            }
            Err(e) => {
                self.error(format!("storing {id}: {e}"));
                if let Some(w) = self.wants.get_mut(&k) {
                    w.at = WantAt::Parked(0);
                }
                if host.file_space_ok() {
                    self.park(&k, false);
                } else {
                    // No room to put it in place: drop what arrived (it frees
                    // the room) and wait; asking again would only fill it again.
                    self.out.push(Action::AbortBlob { id: id.to_string(), kind });
                    self.park_no_space(&k);
                }
            }
        }
    }

    /// Track a held blob whose check said `Unknown` (originals are kept in
    /// [`SyncState`]: after a restart they are checked again on `Recheck`).
    fn set_unverified(&mut self, k: &Key, on: bool) {
        let changed = if on { self.unverified.insert(k.clone()) } else { self.unverified.remove(k) };
        if changed && k.1 {
            if on {
                self.state.unverified.insert(k.0.clone());
            } else {
                self.state.unverified.remove(&k.0);
            }
            self.save_soon();
        }
    }

    /// Check a held blob again before acknowledging it (`peer`: who asked;
    /// several askers share one check).
    fn check(&mut self, k: &Key, peer: Option<&str>) {
        let fresh = !self.checks.contains_key(k);
        let c = self.checks.entry(k.clone()).or_default();
        if let Some(p) = peer {
            c.tell.insert(p.to_string());
        }
        if fresh {
            self.out.push(Action::VerifyBlob { id: k.0.clone(), kind: kind_of(k) });
        }
    }

    fn blob_checked(&mut self, host: &mut dyn Host, id: &str, kind: BlobKind, verdict: Verdict, fk: String) {
        let k = key(id, kind);
        let c = self.checks.remove(&k).unwrap_or_default();
        if !host.has_blob(id, kind) {
            return; // gone meanwhile (evicted, deleted): nothing to acknowledge
        }
        let mut to = c.tell;
        to.retain(|p| self.peers.get(p).is_some_and(|p| p.ready()));
        match verdict {
            Verdict::Good | Verdict::Unknown => {
                let verified = verdict == Verdict::Good && !fk.is_empty();
                let fk = if verified { fk } else { String::new() };
                let was = self.unverified.contains(&k);
                self.set_unverified(&k, !verified);
                // Became verifiable: everyone may be waiting for it. Still
                // unknown: only who asked hears it again (no repeats).
                if verified && (was || c.all) {
                    to.extend(self.peers.iter().filter(|(_, p)| p.ready()).map(|(n, _)| n.clone()));
                }
                if !to.is_empty() {
                    self.vouch(id, kind, verified);
                }
                for p in to {
                    self.send(&p, Msg::BlobHave { id: id.to_string(), kind, verified, fk: fk.clone() });
                }
            }
            Verdict::Bad => {
                // Damaged here (at rest): drop it and fetch it again, first
                // from whoever offered it.
                self.stats.bad_blobs += 1;
                self.set_unverified(&k, false);
                self.error(format!("the {} of {id} held here does not open with the item's key; fetching it again", kind_name(kind)));
                self.out.push(Action::DropBlob { id: id.to_string(), kind });
                self.dropped.insert(k.clone());
                if self.backfills(kind) || !to.is_empty() {
                    let fresh = !self.wants.contains_key(&k);
                    let w = self.wants.entry(k.clone()).or_insert_with(|| Want::new(false));
                    w.backfill = true;
                    w.offered_by.extend(to);
                    if fresh {
                        self.bf_q.push_front(k);
                    } else if matches!(w.at, WantAt::Parked(_)) {
                        self.requeue(&k, true);
                    }
                }
                self.lo_soon();
                self.rescan_soon();
            }
        }
    }

    // ------------------------------------------------------------ blobs: serving

    fn serve_want(&mut self, host: &mut dyn Host, peer: &str, id: String, kind: BlobKind, offset: u64, user: bool) {
        let held = if valid_id(&id) { host.blob_len(&id, kind) } else { None };
        let Some(total) = held else {
            return self.send(peer, Msg::BlobNone { id, kind, reason: "missing".into() });
        };
        let k = key(&id, kind);
        if !serve_ok(&self.cfg, &self.local_only, self.peers[peer].path, &k, user, total) {
            return self.send(peer, Msg::BlobNone { id, kind, reason: "tunnel".into() });
        }
        let p = self.peers.get_mut(peer).unwrap();
        // A repeated request replaces the stream (the requester restarted it).
        if let Some(old) = p.serve.iter().find(|s| s.key == k && s.range.is_none()).map(|s| s.stream) {
            p.held.retain(|h| h.stream != old);
            p.serve.retain(|s| s.stream != old);
        }
        if p.serve.iter().filter(|s| s.range.is_none()).count() >= self.cfg.serve_streams + self.cfg.serve_queue {
            return self.send(peer, Msg::BlobNone { id, kind, reason: "busy".into() });
        }
        let stream = p.next_stream;
        p.next_stream = if p.next_stream + 1 >= RANGE_STREAM_BASE { 1 } else { p.next_stream + 1 };
        let next = if offset > total { 0 } else { offset };
        p.serve.push(Serve { stream, key: k, user, total, limit: total, range: None, next, reading: false, started: false });
        // Range streams first, then user requests (stable: arrival order otherwise).
        p.serve.sort_by_key(|s| (s.range.is_none(), !s.user));
        self.pump(host, peer);
    }

    /// `blob_range` (B'1): send only `offset..offset+len` of a held blob, as a
    /// stream of its own that goes out before every whole-file stream and
    /// leaves them untouched. Direct paths only: a relay must not see a
    /// seeking pattern in plaintext offsets.
    fn serve_range(&mut self, host: &mut dyn Host, peer: &str, id: String, kind: BlobKind, offset: u64, len: u64) {
        let none = |reason: &str| Msg::BlobRangeNone { id: id.clone(), kind, offset, reason: reason.to_string() };
        let held = if valid_id(&id) { host.blob_len(&id, kind) } else { None };
        let Some(total) = held else {
            return self.send(peer, none("missing"));
        };
        if len == 0 || len > MAX_RANGE_LEN || offset >= total {
            return self.send(peer, none("range"));
        }
        let k = key(&id, kind);
        let p = self.peers.get_mut(peer).unwrap();
        if p.path != Path::Direct || !serve_ok(&self.cfg, &self.local_only, p.path, &k, false, total) {
            return self.send(peer, none("tunnel"));
        }
        // The same range asked again replaces its stream.
        if let Some(old) = p.serve.iter().find(|s| s.key == k && s.range == Some(offset)).map(|s| s.stream) {
            p.held.retain(|h| h.stream != old);
            p.serve.retain(|s| s.stream != old);
        }
        if p.serve.iter().filter(|s| s.range.is_some()).count() >= RANGE_SERVE_MAX {
            return self.send(peer, none("busy"));
        }
        let stream = p.next_range_stream;
        p.next_range_stream = if stream == u32::MAX { RANGE_STREAM_BASE } else { stream + 1 };
        let limit = (offset + len).min(total);
        p.serve.push(Serve { stream, key: k, user: false, total, limit, range: Some(offset), next: offset, reading: false, started: false });
        p.serve.sort_by_key(|s| (s.range.is_none(), !s.user));
        self.pump(host, peer);
    }

    /// Sender side, after a path change: stop what may not
    /// cross the tunnel now (the requester asks again on a direct path).
    fn stop_disallowed(&mut self, peer: &str) {
        let Some(p) = self.peers.get(peer) else { return };
        let stop: Vec<(u32, Key, Option<u64>)> = p.serve.iter().filter(|s| !serve_allowed(&self.cfg, &self.local_only, p.path, s)).map(|s| (s.stream, s.key.clone(), s.range)).collect();
        let p = self.peers.get_mut(peer).unwrap();
        p.held.retain(|h| !stop.iter().any(|(s, _, _)| *s == h.stream));
        p.serve.retain(|s| !stop.iter().any(|(x, _, _)| *x == s.stream));
        for (_, k, range) in stop {
            self.send(peer, none_msg(&k, range, "tunnel"));
        }
    }

    /// Re-offer refused chunks (in order), start streams (≤ `serve_streams`,
    /// user first) and read the next chunks (≤ `reads_per_peer` reads). A
    /// stream is dropped once every chunk was handed over and taken.
    fn pump(&mut self, _host: &mut dyn Host, peer: &str) {
        // What may no longer go out (path or local-only set changed) stops.
        self.stop_disallowed(peer);
        let now = self.now;
        let chunk = self.cfg.chunk as u64;
        let (streams, reads) = (self.cfg.serve_streams, self.cfg.reads_per_peer);
        let Some(p) = self.peers.get_mut(peer) else { return };
        if !p.held.is_empty() {
            if now < p.blocked_until {
                return;
            }
            for h in std::mem::take(&mut p.held) {
                p.bytes_out += h.data.len() as u64;
                self.out.push(Action::SendBlob { peer: peer.to_string(), stream: h.stream, offset: h.offset, data: h.data });
            }
            p.resent_at = self.calls;
        }
        // No new reads in the call that re-offered held chunks: whether they
        // were taken shows only afterwards (bounds what is held to the reads
        // in flight plus one).
        let resent = p.resent_at == self.calls;
        // A stream whose chunks were all handed over is forgotten on the next
        // tick: a refusal (answered before the next tick) may still need it.
        // Not in a call that re-offered held chunks: they were taken out of
        // `held` just now, and their refusal (answered before the next tick)
        // would find the stream gone and drop the chunk (the last chunk of a
        // stream would never arrive).
        if self.ticking && !resent {
            let held = &p.held;
            p.serve.retain(|s| !(s.started && s.next >= s.limit && !s.reading && !held.iter().any(|h| h.stream == s.stream)));
        }
        let mut out = vec![];
        let active: Vec<usize> = (0..p.serve.len()).filter(|&i| !(p.serve[i].started && p.serve[i].next >= p.serve[i].limit)).take(streams).collect();
        for &i in &active {
            let s = &mut p.serve[i];
            if !s.started {
                s.started = true;
                out.push(Action::Send { peer: peer.to_string(), msg: Msg::BlobStart { id: s.key.0.clone(), kind: kind_of(&s.key), stream: s.stream, offset: s.next, total: s.total } });
            }
        }
        let n = active.len();
        let mut tries = 0;
        while !resent && p.reads < reads && n > 0 && tries < n {
            // Range streams strictly first, then user streams, then round robin.
            let idx = match active.iter().copied().find(|&i| p.serve[i].range.is_some() && !p.serve[i].reading && p.serve[i].next < p.serve[i].limit).or_else(|| active.iter().copied().find(|&i| p.serve[i].user && !p.serve[i].reading && p.serve[i].next < p.serve[i].limit)) {
                Some(i) => i,
                None => {
                    let i = active[p.rr % n];
                    p.rr += 1;
                    tries += 1;
                    if p.serve[i].reading || p.serve[i].next >= p.serve[i].limit {
                        continue;
                    }
                    i
                }
            };
            let s = &mut p.serve[idx];
            let len = (s.limit - s.next).min(chunk) as usize;
            s.reading = true;
            p.reads += 1;
            out.push(Action::ReadBlob { peer: peer.to_string(), stream: s.stream, id: s.key.0.clone(), kind: kind_of(&s.key), offset: s.next, len });
        }
        self.out.extend(out);
    }

    fn blob_read(&mut self, host: &mut dyn Host, peer: &str, stream: u32, offset: u64, data: Result<Vec<u8>, String>) {
        let Some(p) = self.peers.get_mut(peer) else { return };
        p.reads = p.reads.saturating_sub(1);
        let Some(i) = p.serve.iter().position(|s| s.stream == stream) else { return self.pump(host, peer) };
        p.serve[i].reading = false;
        if p.serve[i].next != offset {
            return self.pump(host, peer); // the stream was restarted meanwhile
        }
        let s = &p.serve[i];
        let k = s.key.clone();
        let data = match data {
            Ok(d) if !d.is_empty() && d.len() as u64 <= s.limit - s.next => d,
            _ => {
                let range = s.range;
                p.serve.remove(i);
                p.held.retain(|h| h.stream != stream);
                self.send(peer, none_msg(&k, range, "missing"));
                return self.pump(host, peer);
            }
        };
        if !serve_allowed(&self.cfg, &self.local_only, p.path, s) {
            // Its refused chunks go with it (D10, BlobsTunnel.lean f4_emit).
            let range = s.range;
            p.serve.remove(i);
            p.held.retain(|h| h.stream != stream);
            self.send(peer, none_msg(&k, range, "tunnel"));
            return self.pump(host, peer);
        }
        p.serve[i].next += data.len() as u64;
        if p.held.is_empty() {
            p.bytes_out += data.len() as u64;
            self.out.push(Action::SendBlob { peer: peer.to_string(), stream, offset, data });
        } else {
            // Behind refused chunks: keep the order.
            p.held.push_back(Held { stream, offset, data });
        }
        self.pump(host, peer);
    }

    // ------------------------------------------------------------ fetch_url (§7)

    fn fetch_url(&mut self, req: u64, url: String, id: String) {
        let best = self
            .peers
            .iter()
            .filter(|(_, p)| p.ready() && p.kind != "web")
            .max_by_key(|(_, p)| (p.path == Path::Direct, p.fetch_running.len() == 0))
            .map(|(k, _)| k.clone());
        match best {
            Some(peer) => {
                self.fetch_waiting.insert(req, peer.clone());
                self.send(&peer, Msg::FetchUrl { req, url, id });
            }
            None => self.note(Note::FetchDone { req, error: Some("no desktop connected".into()) }),
        }
    }

    fn fetch_next(&mut self, peer: &str) {
        let slots = self.cfg.fetch_slots;
        let Some(p) = self.peers.get_mut(peer) else { return };
        while p.fetch_running.len() < slots {
            let Some((req, url, id)) = p.fetch_q.pop_front() else { break };
            p.fetch_running.insert(req);
            self.out.push(Action::Fetch { peer: peer.to_string(), req, url, id });
        }
    }

    // ------------------------------------------------------------ status

    pub fn status(&self, host: &dyn Host) -> Status {
        let me = host.hello();
        let peers = self
            .peers
            .iter()
            .map(|(name, p)| {
                let sync = if p.diverged {
                    PeerSync::Diverged
                } else if !p.hello {
                    PeerSync::Hello
                } else if p.full_in.is_some() || p.full_out.is_some() || p.asm_since.is_some() || p.listing_due {
                    PeerSync::Syncing
                } else if p.conf_v == me.v {
                    PeerSync::InSync
                } else if !me.v.dominates(&p.conf_v) {
                    PeerSync::Behind
                } else {
                    PeerSync::Syncing
                };
                let mut transfers: Vec<Transfer> = p.serve.iter().filter(|s| s.started && s.range.is_none()).map(|s| Transfer { id: s.key.0.clone(), kind: kind_of(&s.key), out: true, done: s.next, total: s.total }).collect();
                transfers.extend(self.incoming.iter().filter(|((q, _), _)| q == name).map(|(_, r)| Transfer { id: r.key.0.clone(), kind: kind_of(&r.key), out: false, done: r.next.max(r.skip), total: r.total }));
                PeerStatus { peer: name.clone(), device: p.device.clone(), kind: p.kind.clone(), role: p.role, path: p.path, sync, transfers, bytes_in: p.bytes_in, bytes_out: p.bytes_out, linger: p.docs_only, epoch: p.epoch.clone() }
            })
            .collect();
        Status {
            device: me.device,
            role: self.cfg.role,
            peers,
            local_only: self.shown_only.iter().cloned().collect(),
            local_only_blocked: self.local_only_blocked(host),
            local_records: self.local_records.iter().cloned().collect(),
            local_edits: self.local_edits.iter().cloned().collect(),
            local_originals: self.local_originals.iter().cloned().collect(),
            heard_clear: self.local_only.difference(&self.shown_only).cloned().collect(),
            local_writes: self.local_writes,
            wanted: self.wants.len(),
            parked: self.wants.values().filter(|w| matches!(w.at, WantAt::Parked(_))).count(),
            last_error: self.last_error.clone(),
            diverged: self.diverged,
            linger: self.lingering(),
            base: self.base_cut.as_ref().map(|c| (c.iter().map(|(d, n)| me.v.get(d).min(*n)).sum(), c.iter().map(|(_, n)| *n).sum())),
            archives_unseen: self.unseen_archives(host.wall_ms().unwrap_or(self.wall)),
            recheck: self.state.recheck,
            relay_resting: self.relay_rest_until.is_some(),
            caught_up: self.peers.values().any(|p| p.hello && !p.ignored && !p.diverged && p.full_in.is_none() && p.asm_since.is_none() && !p.listing_due && me.v.dominates(&p.conf_v)),
        }
    }

    /// A peer (by transport id or hello device id) that is not taken now.
    fn is_shunned(&self, ids: &[&str]) -> bool {
        ids.iter().any(|id| self.shunned.get(*id).is_some_and(|t| self.now < *t))
    }

    /// Originals only on this device that an archive could take but for the
    /// tunnel's size limit. Counted only
    /// while an archive is ready and every path to one is the tunnel: with no
    /// archive connected the person needs to start one; with a direct path the
    /// size limit does not apply. The size test is `serve_ok`'s own
    /// (`original_fits_tunnel`). Reads state only: no transfer rule changes.
    fn local_only_blocked(&self, host: &dyn Host) -> LocalOnlyBlocked {
        let mut archives = self.peers.values().filter(|p| p.ready() && p.archive()).peekable();
        if archives.peek().is_none() || archives.any(|p| p.path == Path::Direct) {
            return LocalOnlyBlocked::default();
        }
        let mut out = LocalOnlyBlocked::default();
        // What is not shown as only here (an archive holds it, by hearsay) is not blocked.
        for id in self.local_only.iter().filter(|id| self.shown_only.contains(*id)) {
            if Machine::acked_for(&self.state.acks, host, id) || self.state.fetched.contains_key(id) {
                continue;
            }
            // `blob_len`: the sealed original held here (what `serve_ok` sees).
            let Some(total) = host.blob_len(id, BlobKind::Original) else { continue };
            if !original_fits_tunnel(&self.cfg, total) {
                out.n += 1;
                out.bytes += total;
            }
        }
        out
    }

    /// Current queue sizes (maximum over peers).
    pub fn sizes(&self) -> Sizes {
        let mut s = Sizes { incoming_streams: self.incoming.len(), pending_docs: self.pending_docs.len(), pending_cards: self.pending_cards.len(), ..Default::default() };
        for p in self.peers.values() {
            s.serve_per_peer = s.serve_per_peer.max(p.serve.len());
            s.reads_per_peer = s.reads_per_peer.max(p.reads);
            s.held_per_peer = s.held_per_peer.max(p.held.len());
            s.wants_in_flight_per_peer = s.wants_in_flight_per_peer.max(p.w_user + p.w_bf + p.w_focus);
            s.fetch_queue_per_peer = s.fetch_queue_per_peer.max(p.fetch_q.len() + p.fetch_running.len());
            s.owe_fetch_per_peer = s.owe_fetch_per_peer.max(p.owe_fetch.len());
        }
        s
    }

    /// Is this outgoing stream an original (drivers count tunnel bytes)?
    pub fn serving_original(&self, peer: &str, stream: u32) -> bool {
        self.peers.get(peer).and_then(|p| p.serve.iter().find(|s| s.stream == stream)).is_some_and(|s| s.key.1)
    }

    /// Blobs wanted and not in flight or finishing (tests: back-fill done?).
    pub fn pending_wants(&self) -> usize {
        self.wants.values().filter(|w| !matches!(w.at, WantAt::Finishing)).count()
    }
}

impl Want {
    fn new(user: bool) -> Want {
        Want { user, backfill: !user, at: WantAt::Queued, since: 0, tried: BTreeSet::new(), offered_by: BTreeSet::new(), fails: 0, slot: Slot::Bg, kept: false, renew: None, tunnel: false, noted: false, direct_noted: false, no_space: false, space_noted: false }
    }
}

/// Sender side of the tunnel policy: may this blob go out on `path`?
///
/// The relay cannot tell a video from an image, so the hard rule is
/// media-blind: a sealed BLOB stream over RELAY_BLOB_CAP never crosses the
/// tunnel. Within that cap, previews and originals the user opened may cross;
/// a small original that is only here may also be pushed by a cache (or by an
/// archive when `tunnel_push_from_archive` is set). `user` is no longer an
/// override for a large original: it only prioritises one within the cap.
fn serve_ok(cfg: &Config, local_only: &BTreeSet<String>, path: Path, k: &Key, user: bool, total: u64) -> bool {
    if k.1 && cfg.hold_originals {
        return false; // paused by the person: answered like a tunnel refusal, the requester waits
    }
    if path == Path::Direct {
        return true;
    }
    if total > RELAY_BLOB_CAP {
        return false;
    }
    if !k.1 {
        return true;
    }
    user || (original_fits_tunnel(cfg, total) && local_only.contains(&k.0) && (cfg.role == Role::Cache || cfg.tunnel_push_from_archive))
}

/// Is a sealed original of `total` bytes small enough to be pushed through the
/// tunnel (the size part of `serve_ok` for a local-only original)? One rule for
/// `serve_ok` and for [`Status::local_only_blocked`], so they cannot drift.
fn original_fits_tunnel(cfg: &Config, total: u64) -> bool {
    total <= RELAY_BLOB_CAP && total <= cfg.tunnel_original_limit.min(RELAY_ORIGINAL_LIMIT)
}

/// May this stream go on now? A range stream (B'1) only on a direct path, and
/// like a whole-file stream everything `serve_ok` says.
fn serve_allowed(cfg: &Config, local_only: &BTreeSet<String>, path: Path, s: &Serve) -> bool {
    (s.range.is_none() || path == Path::Direct) && serve_ok(cfg, local_only, path, &s.key, s.user, s.total)
}

/// The message that ends a stream the holder stops: `blob_none` for a
/// whole-file stream, `blob_range_none` (naming the range) for a range stream.
fn none_msg(k: &Key, range: Option<u64>, reason: &str) -> Msg {
    match range {
        None => Msg::BlobNone { id: k.0.clone(), kind: kind_of(k), reason: reason.into() },
        Some(offset) => Msg::BlobRangeNone { id: k.0.clone(), kind: kind_of(k), offset, reason: reason.into() },
    }
}

/// Counters for tests and diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachineStats {
    pub deltas_out: u64,
    pub deltas_in: u64,
    pub listings_out: u64,
    pub fulls_in: u64,
    pub gaps: u64,
    pub rehellos: u64,
    /// Full reconciles asked for to repair a checksum mismatch.
    pub repairs: u64,
    /// Blobs that did not open with their item's key (arrived or held).
    pub bad_blobs: u64,
    /// Membership documents sent and newly received; rooms closed by a rekey.
    pub docs_out: u64,
    pub docs_in: u64,
    pub closed: u64,
    /// Repairs at equal vectors that fetched versions lost here (A7).
    pub restores: u64,
}

/// How many different archives these acknowledgers surely are: member ids
/// (`m:`) name devices that hold their own identity key; device ids (`d:`,
/// a peer that showed no chain) may be one archive under several ids (a
/// rotation keeps the device), or the same archive as an `m:` entry, so
/// they count once and only when there is no member id.
fn distinct_archives(by: &[&String]) -> usize {
    let members = by.iter().filter(|w| w.starts_with("m:")).count();
    if members > 0 {
        members
    } else {
        by.len().min(1)
    }
}

/// Do two listings name the same live versions (tombs aside)?
fn same_versions(a: &Listing, b: &Listing) -> bool {
    let set = |l: &Listing| -> BTreeMap<String, BTreeSet<Dot>> { l.entries.iter().filter(|e| !e.vers.is_empty()).map(|e| (e.id.clone(), e.vers.iter().cloned().collect())).collect() };
    set(a) == set(b)
}

fn kind_name(k: BlobKind) -> &'static str {
    match k {
        BlobKind::Thumb => "preview",
        BlobKind::Original => "original",
    }
}

/// Ids are made by the apps: 4–40 lowercase letters and digits (the store's
/// rule). File requests for anything else are neither sent nor served, so a
/// peer cannot make a host touch a file name it chose.
pub fn valid_id(id: &str) -> bool {
    (4..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// One rotation of a limited cause (the relay's `dup`, a peer's hello claim):
/// true and counted while fewer than `limit` happened in the last `window` ms.
fn rotation_allowed(log: &mut VecDeque<u64>, now: u64, limit: u32, window: u64) -> bool {
    while log.front().is_some_and(|t| now >= t.saturating_add(window)) {
        log.pop_front();
    }
    if log.len() >= limit as usize {
        return false;
    }
    log.push_back(now);
    true
}
