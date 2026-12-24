//! Gleanash sync engine.
//!
//! [`Machine`] is a sans-I/O state machine. The host (desktop driver in
//! [`native`], later the PWA through WASM) feeds it [`Input`]s with the
//! current time and carries out the [`Action`]s it returns. Storage is reached
//! synchronously through the small [`Host`] trait (the replica lives in memory
//! on both platforms; persistence is the host's business and reported back
//! with [`Input::Durable`]); file bytes are read and written through actions
//! and their completion inputs, so a host with asynchronous files (OPFS) fits.
//!
//! Peer roles: every device announces its own role (`archive` / `cache`) in
//! its `Hello`. The host sets this device's role from its own device record
//! (§5.3) with [`Config::role`] / [`Input::SetRole`]; the engine cannot read
//! sealed device records and does not need to.
//!
//! Default build: no I/O, builds for `wasm32-unknown-unknown`.

mod contest;
mod machine;
#[cfg(feature = "native")]
pub mod native;

pub use gleanash_core as core;
pub use gleanash_core::wire::{BlobKind, Msg, Role};
pub use contest::{decide_here, overruled, repaired, Repaired};
pub use machine::{Machine, MachineStats, MAX_ORIGINAL};

use gleanash_core::member::{Admit, Answers, Chain, Decision, EpochId, MemberId, Rekey, SigCheck};
use gleanash_core::{Applied, Delta, Dot, Listing, Record, Replica, VClock};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Which way a peer's traffic goes (from the transport's `Path` events).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Tunnel,
    Direct,
}

/// Product policy: originals at or above this plaintext size never cross the
/// relay tunnel. The relay cannot tell a video from an image, so the rule is
/// media-blind; `RELAY_BLOB_CAP` is the matching hard backstop on the sealed
/// bytes the relay can actually see.
pub const RELAY_ORIGINAL_LIMIT: u64 = 10 * 1024 * 1024;
pub use gleanash_core::wire::RELAY_BLOB_CAP;

/// Longest range one [`Input::WantRange`] may ask for (sealed bytes): the
/// desktop's `MAX_CHUNK`. A longer one is refused with [`Action::RangeFailed`].
pub const MAX_RANGE_LEN: u64 = 2 << 20;

/// Whether a blob may cross the relay tunnel at all. The holder enforces it
/// again with the sealed length it is about to serve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayRule {
    Allowed,
    DirectOnly,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// This device's role (from its own device record).
    pub role: Role,
    /// Local-only originals larger than this are not pushed through the tunnel
    /// by a cache (a user-opened original may still cross within the hard
    /// cap). Kept for tests and older callers, but clamped to
    /// RELAY_ORIGINAL_LIMIT: a client cannot raise it to bypass the policy.
    pub tunnel_original_limit: u64,
    /// Let an `archive` push its local-only originals (≤ the limit) through
    /// the tunnel too. Off: only `cache` devices do (a phone's new photos);
    /// archive ↔ archive back-fill waits for a direct path.
    pub tunnel_push_from_archive: bool,
    /// "원본 보내기 잠시 멈춤" (the web app's setting, for cellular
    /// data): no original held here is served to another device on any path,
    /// and none is offered. Previews and records still go. A front end turns
    /// it off by restarting the engine: the new sessions offer them again.
    pub hold_originals: bool,
    /// Fetch previews of every item (archives always do).
    pub backfill_previews: bool,
    /// This device can fetch web addresses for peers (§7; desktop).
    pub can_fetch: bool,
    /// Blob chunk size (the transport's maximum is 64 KiB).
    pub chunk: usize,
    /// Records per `Delta` / `Full` message, in JSON bytes.
    pub delta_bytes: usize,
    /// Forwarding delay range (§4.4), ms.
    pub forward_min_ms: u64,
    pub forward_max_ms: u64,
    /// Blob requests in flight per peer: user-requested and back-fill.
    pub user_slots: usize,
    pub backfill_slots: usize,
    /// Streams served at once per peer, and further requests queued.
    pub serve_streams: usize,
    pub serve_queue: usize,
    /// Chunk reads in flight per peer.
    pub reads_per_peer: usize,
    /// First retry of a blob no peer had (doubles up to `retry_max_ms`).
    pub retry_ms: u64,
    pub retry_max_ms: u64,
    /// Remember which originals came from other devices ([`SyncState::fetched`]), for a host that keeps no mark of its own on
    /// what was added there (the web app does): [`Status::local_originals`] is right only with it.
    pub note_fetched: bool,
    /// Rescan for missing blobs at most this often after changes.
    pub rescan_ms: u64,
    /// Recompute the local-only set at most this often after changes.
    pub local_only_ms: u64,
    /// Ask the host to persist [`SyncState`] at most this often.
    pub save_ms: u64,
    /// A full reconcile, delta or blob stream without progress for this long
    /// is restarted (hello again / request again).
    pub stall_ms: u64,
    /// F2: a first delta to a peer (right after its hello) of at least this
    /// many records is a catch-up: a peer on a direct path sends it after
    /// up to `catchup_direct_ms` (random), others after `catchup_wait_ms`
    /// more; meanwhile the receiver's ack (to everyone, F1) or its `hold`
    /// makes it smaller or holds it. The receiver takes one catch-up at a
    /// time and holds the others for `catchup_hold_ms` (renewed).
    pub catchup_records: usize,
    pub catchup_wait_ms: u64,
    pub catchup_direct_ms: u64,
    pub catchup_hold_ms: u64,
    /// Web fetches run at once for one peer, and queued.
    pub fetch_slots: usize,
    pub fetch_queue: usize,
    /// Seed of the forwarding jitter.
    pub seed: u64,
    /// The key epoch of the room this engine runs in (§13). An engine whose
    /// room is not the host's epoch ([`Input::Identity`]), or that learns a
    /// rekey from its room's epoch, only hands out documents there
    /// (lingering): no replica data, no files.
    pub room: EpochId,
    /// An engine for the room of an epoch this device left, with the replica
    /// it froze there as its host ([`FrozenHost`], §13.4). While no rekey
    /// from that epoch wins and the epoch is not closed off it hands the base
    /// out (send only); otherwise it lingers, documents only.
    pub serve_frozen: bool,
    /// An archive's acknowledgement lets this device drop its copy of an
    /// original only while this device has seen that archive alive within
    /// this long (a session with it, by this device's own wall clock,
    /// [`Host::wall_ms`]), unless two archives acknowledged it
    /// (OBLIGATIONS N2). Default 7 days.
    pub archive_seen_ms: u64,
    /// How often the engine rotates the device id for the two causes that are
    /// not needed for correctness, each counted apart: the relay's `dup`
    /// ([`Input::Duplicate`]) and a peer's hello that claims more of this
    /// device's dots than it has made. Past this many in
    /// [`Config::rotate_window_ms`] it does not rotate (default 3). The third
    /// cause, a received delta that holds a larger dot of this device, always
    /// rotates (invariant 1).
    pub rotate_limit: u32,
    /// The window of [`Config::rotate_limit`], and how long the relay (a `dup`
    /// over the limit) or the peer (a hello over the limit) is left alone
    /// after the limit is passed. Default 1 hour.
    pub rotate_window_ms: u64,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            role: Role::Cache,
            tunnel_original_limit: RELAY_ORIGINAL_LIMIT,
            tunnel_push_from_archive: false,
            hold_originals: false,
            backfill_previews: false,
            can_fetch: false,
            chunk: 64 * 1024,
            delta_bytes: 192 * 1024,
            forward_min_ms: 100,
            forward_max_ms: 300,
            user_slots: 4,
            backfill_slots: 2,
            serve_streams: 4,
            serve_queue: 64,
            reads_per_peer: 2,
            retry_ms: 30_000,
            retry_max_ms: 3_600_000,
            note_fetched: false,
            rescan_ms: 1_000,
            local_only_ms: 1000,
            save_ms: 2_000,
            stall_ms: 60_000,
            catchup_records: 2_000,
            catchup_wait_ms: 1_500,
            catchup_direct_ms: 300,
            catchup_hold_ms: 20_000,
            fetch_slots: 2,
            fetch_queue: 32,
            seed: 0x5eed,
            room: EpochId::default(),
            serve_frozen: false,
            archive_seen_ms: ARCHIVE_SEEN_MS,
            rotate_limit: 3,
            rotate_window_ms: 3_600_000,
        }
    }
}

/// [`Config::archive_seen_ms`] by default: 7 days.
pub const ARCHIVE_SEEN_MS: u64 = 7 * 24 * 3600 * 1000;

/// When this device last had a session with an archive (its own wall clock).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveSeen {
    /// Wall-clock ms ([`Host::wall_ms`]) of the last moment of a session.
    pub at: u64,
    /// The archive's device id then (for naming it).
    pub device: String,
}

/// An archive whose acknowledgements no longer let this device drop
/// originals: not seen for [`Config::archive_seen_ms`] or longer (by this
/// device's clock). Its acknowledged originals are kept here; disconnecting
/// it (연결 끊기) withdraws them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnseenArchive {
    /// `m:<member>` or `d:<device>` (as in [`SyncState::acks`]).
    pub who: String,
    /// Its device id when last seen ("" if never seen by this device).
    pub device: String,
    /// Whole days since then (since this device started keeping sightings,
    /// if it never saw it).
    pub days: u64,
}

/// What the engine keeps across restarts (the host stores the JSON of
/// [`Action::SaveState`] and passes it back to [`Machine::new`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncState {
    /// Join of every vector an `archive` peer has shown in a hello or an ack
    /// (both advertise only what it has on disk, VERIFY_FINDINGS A1): a dot
    /// covered here is safe on an archive.
    pub safe_v: VClock,
    /// The key epoch `safe_v` was learned in ("" = epoch 0). When the epoch
    /// changes (a device was disconnected: perhaps a dead archive, after its
    /// replacement was restored from an older backup), `safe_v` is forgotten
    /// and learned again from the archives of the new epoch: an archive
    /// restored from an older copy shows a smaller vector under a new id,
    /// and what only the lost archive had must count as "only here" again
    /// (f2_full in verify/notes/refresh-fixes.md).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub safe_at: String,
    /// `safe_v` was forgotten at an epoch change while it covered something,
    /// and no archive of the new epoch has shown its vector yet:
    /// "only on this device" counts everything written here until one does.
    /// Display only ([`Status::recheck`]); nothing reads it to keep or drop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recheck: bool,
    /// Before key-bound acknowledgements: read and dropped (it named neither
    /// the key nor the archive; such originals are acknowledged again).
    #[serde(skip_serializing)]
    pub acked: BTreeSet<String>,
    /// Originals archives acknowledged with a verified `blob_have`: item id
    /// → who (`m:<member>` or `d:<device>`) → the identity of the file key
    /// that copy opened with (VERIFY_FINDINGS A11, A12; BlobsKey.lean). A
    /// `cache` may drop its copy only if one of them names the key its own
    /// record has; an archive's entries go when it says it is no longer an
    /// archive or when it is no longer a member.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub acks: BTreeMap<String, BTreeMap<String, String>>,
    /// This device's ids, the current one and earlier ones (a rotation
    /// keeps the device): its writes under any of them count as local-only
    /// until an archive covers them (A13).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub mine: BTreeSet<String>,
    /// Originals this device acknowledged as verified while an archive, and
    /// every original it held when it stopped being one (see `archived`):
    /// others may have dropped theirs on its word, so it never drops these
    /// itself (`may_evict` is false), even after it became a cache and
    /// before every peer heard so (A6, A12). Kept while the copy is here.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub vouched: BTreeSet<String>,
    /// This device may have acknowledged originals as verified as an archive
    /// Saved before its first such
    /// acknowledgement leaves; later pins in `vouched` are saved lazily and
    /// may be lost in a crash. When the device is a cache while this is set
    /// (a role change, also one found at start), every live original it holds
    /// is pinned and this is cleared, in one save.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// Originals held here whose last check could not tell (locked folder
    /// not opened, record not here): checked again on `Recheck`, also after
    /// a restart, and acknowledged as verified once they open.
    pub unverified: BTreeSet<String>,
    /// Originals a `cache` holds that came from another device: item id → who sent it (`m:<member>` or `d:<device>`), kept
    /// while the copy is here and the sender is a member ([`Config::note_fetched`]). Display only
    /// ([`Status::local_originals`]); nothing reads it to keep or drop a file.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fetched: BTreeMap<String, String>,
    /// Archives this device had a session with, and when it last did (its
    /// own wall clock; never synced, never taken from another device or from
    /// the archive's clock). An acknowledgement counts for dropping a copy
    /// only while its archive was seen within [`Config::archive_seen_ms`]
    /// (or two archives acknowledged it): a cache cannot tell a dead archive
    /// from an absent one (OBLIGATIONS N2). A sighting dated after the clock
    /// now (the clock went back) does not count.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub seen: BTreeMap<String, ArchiveSeen>,
    /// When this device started keeping `seen` (wall ms; 0: not yet).
    #[serde(skip_serializing_if = "is_zero")]
    pub seen_since: u64,
    /// What other devices told this one archives hold (`held_by`):
    /// shown, never trusted to drop a file.
    #[serde(skip_serializing_if = "Heard::is_empty")]
    pub heard: Heard,
}

/// Archive acknowledgements and the archives' vector as other devices passed
/// them on (`held_by`). Kept apart from [`SyncState::acks`] and
/// [`SyncState::safe_v`]: [`Machine::may_evict`], the offers and the pins read
/// only those two, so hearsay changes what "only on this device" shows and
/// nothing a device does with a file (VERIFY_FINDINGS F2, invariant 6).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Heard {
    /// Item id → who (`m:<member>` or `d:<device>`) → file key identity, as
    /// in [`SyncState::acks`]; only members that are archives here.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub acks: BTreeMap<String, BTreeMap<String, String>>,
    /// The archives' vector as heard, in the key epoch `at`.
    #[serde(skip_serializing_if = "VClock::is_empty")]
    pub v: VClock,
    /// The key epoch `v` was heard in (as [`SyncState::safe_at`]); `v` is
    /// forgotten when the epoch changes.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub at: String,
}

impl Heard {
    fn is_empty(&self) -> bool {
        self.acks.is_empty() && self.v.is_empty() && self.at.is_empty()
    }
}

fn is_zero(x: &u64) -> bool {
    *x == 0
}

/// What a hello or ack advertises (only durable own dots, the checksum only
/// when it covers nothing else: `Replica::hello_vector`, `exposed_digest`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelloInfo {
    pub lib: String,
    pub device: String,
    /// Last own dot issued (`Replica::counter`), for `peer_saw_more`.
    pub counter: u64,
    pub v: VClock,
    pub h: VClock,
    pub digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    Core(gleanash_core::Error),
    Other(String),
}

impl From<gleanash_core::Error> for HostError {
    fn from(e: gleanash_core::Error) -> HostError {
        HostError::Core(e)
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostError::Core(e) => write!(f, "{e}"),
            HostError::Other(s) => f.write_str(s),
        }
    }
}

/// The local store as the engine sees it: the operations of
/// `gleanash_core::Replica` (behind its durability gate) and an index of the
/// blobs held. `gleanash_store::Store` implements it natively
/// ([`native::StoreHost`]); a browser store (replica in WASM memory, IndexedDB
/// for the journal, OPFS for files) implements it for the PWA.
///
/// Calls that expose state (`delta_for`, `listing`, `fetch`) may return
/// `Core(NotDurable)`: the engine then emits [`Action::Flush`] and tries
/// again on [`Input::Durable`].
pub trait Host {
    fn hello(&self) -> HelloInfo;
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError>;
    /// Apply and journal a complete delta. A host may rotate the device id by
    /// itself when `Applied::rotate` is set (the store does).
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError>;
    /// The same, taking the delta by value (a host may move the records in
    /// instead of copying them; the store does).
    fn apply_delta_owned(&mut self, d: Delta) -> Result<Applied, HostError> {
        self.apply_delta(&d)
    }
    fn listing(&self) -> Result<Listing, HostError>;
    fn full_wants(&self, l: &Listing) -> Vec<Dot>;
    fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, HostError>;
    fn apply_full(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError>;
    /// Continue under a fresh device id (made durable at once). Returns it.
    fn rotate(&mut self) -> Result<String, HostError>;
    /// Every live item record (kind `i`). `f` calls only `has_blob`.
    fn items(&self, f: &mut dyn FnMut(&Record));
    /// The ids of every complete original held here, whatever its record
    /// (live, dead, or not here: a crash may have lost a record whose file
    /// stayed). A demoted archive pins them all. The default lists
    /// only live items' originals; a host that can list its files should.
    /// [`Host::held_originals`] lists everything held (false while the host
    /// is still loading its file index: a demotion then waits, and nothing
    /// may be dropped meanwhile).
    fn blob_index_known(&self) -> bool {
        true
    }
    fn held_originals(&self) -> Vec<String> {
        let mut ids = Vec::new();
        self.items(&mut |r| {
            if self.has_blob(&r.id, BlobKind::Original) {
                ids.push(r.id.clone());
            }
        });
        ids
    }
    fn has_blob(&self, id: &str, kind: BlobKind) -> bool;
    /// Size of a complete blob held here.
    fn blob_len(&self, id: &str, kind: BlobKind) -> Option<u64>;
    /// Bytes of an unfinished download kept from earlier (resume offset).
    fn blob_partial(&self, id: &str, kind: BlobKind) -> u64;
    /// Live items lacking this blob here (back-fill candidates). A host that
    /// can read records should leave out items that have none (address-only
    /// items, no preview).
    fn missing_blobs(&self, kind: BlobKind) -> Vec<String>;
    /// Can this host read item `id`'s record? Back-fill asks for the
    /// originals of the items it can read first. The default (a host that
    /// cannot tell): all alike.
    fn readable(&self, _id: &str) -> bool {
        true
    }
    /// The identity (`gleanash_core::file_key_id`) of the file key this
    /// host's merged record of item `id` names, if it can tell (A11: an
    /// original counts as on an archive only if acknowledged for that key).
    /// None (cannot read records): any verified acknowledgement counts.
    fn file_key(&self, _id: &str) -> Option<String> {
        None
    }
    /// May this blob cross the relay tunnel? Used by the requester before it
    /// asks; the holder checks the sealed length again in `serve_ok`. Hosts
    /// that can read the item record should return `DirectOnly` for an
    /// original whose plaintext size is at least RELAY_ORIGINAL_LIMIT. The
    /// default (a host without records) leaves the decision to the holder.
    fn relay_rule(&self, _id: &str, _kind: BlobKind) -> RelayRule {
        RelayRule::Allowed
    }
    /// The whole vector (not only what is durable, as `hello`): a listing
    /// at exactly this vector is a repair, taken as a union (A7).
    fn vector(&self) -> VClock {
        self.hello().v
    }
    /// Versions of a peer's listing lost here at equal vectors
    /// (`Replica::lost_wants`). A host without it repairs nothing.
    fn lost_wants(&self, _l: &Listing) -> Vec<Dot> {
        vec![]
    }
    /// Take them back (`Replica::restore_lost`: a union, nothing dropped).
    fn restore_lost(&mut self, _l: &Listing, _fetched: &[Record]) -> Result<Applied, HostError> {
        Err(HostError::Other("this host cannot restore lost versions".into()))
    }
    /// The source check before replica data from the peer whose replica id
    /// (its hello `device`) is `from` is applied (VERIFY_FINDINGS G3,
    /// `Replica::screen_sender`): `vs` the sending's vector, `recs` its
    /// records (a delta's, or the fetched versions), `l` the listing of a
    /// full reconcile. `Core(Screened)` refuses the sending whole. A host
    /// without an epoch guard checks nothing.
    /// Is there room to store what arrives?
    /// While not, the engine starts no blob request and does not retry a
    /// delta or full reconcile the store refused; it says hello again to
    /// every peer once there is.
    fn space_ok(&self) -> bool {
        true
    }
    /// Is there room to store a **file** (preview, original, download)?
    /// Separate from [`Host::space_ok`] (the replica: journal and snapshot):
    /// while only files do not fit, deltas and full reconciles go on and the
    /// engine just requests no file; a want that failed for lack of room
    /// waits until there is again. It
    /// must be false whenever `space_ok` is. The default is `space_ok`:
    /// a host that does not tell them apart pauses everything, as before.
    fn file_space_ok(&self) -> bool {
        self.space_ok()
    }
    /// This device's wall clock, ms since 1970 (the clock of the file grace,
    /// VERIFY_FINDINGS A14): when archives were last seen is kept in it
    /// across restarts ([`SyncState::seen`]). None: the host has none, and
    /// the machine's own ms clock (the `now` of [`Machine::handle`]) stands
    /// in; a host whose `now` restarts at 0 must give one, or sightings
    /// from an earlier run never count (they look later than now).
    fn wall_ms(&self) -> Option<u64> {
        None
    }
    fn screen_sender(&self, _from: &str, _vs: &VClock, _recs: &[Record], _l: Option<&Listing>) -> Result<(), HostError> {
        Ok(())
    }
    /// The devices that are archives in this host's device records, named as
    /// acknowledgements name them (`m:<member>` for a device record with a
    /// member, else `d:<device>`). Hearsay (`held_by`) counts only for these.
    /// None: the host cannot tell; the engine then checks membership only.
    fn archive_whos(&self) -> Option<BTreeSet<String>> {
        None
    }
}

/// The host of an engine that only lingers in an older epoch's room
/// (§13.5): no replica (every replica call fails), no files.
#[derive(Clone, Debug, Default)]
pub struct NullHost {
    pub lib: String,
    pub device: String,
}

impl Host for NullHost {
    fn hello(&self) -> HelloInfo {
        HelloInfo { lib: self.lib.clone(), device: self.device.clone(), counter: 0, v: VClock::new(), h: VClock::new(), digest: None }
    }
    fn delta_for(&self, _: &VClock) -> Result<Delta, HostError> {
        Err(HostError::Other("lingering: no replica".into()))
    }
    fn apply_delta(&mut self, _: &Delta) -> Result<Applied, HostError> {
        Err(HostError::Other("lingering: no replica".into()))
    }
    fn listing(&self) -> Result<Listing, HostError> {
        Err(HostError::Other("lingering: no replica".into()))
    }
    fn full_wants(&self, _: &Listing) -> Vec<Dot> {
        vec![]
    }
    fn fetch(&self, _: &[Dot]) -> Result<Vec<Record>, HostError> {
        Err(HostError::Other("lingering: no replica".into()))
    }
    fn apply_full(&mut self, _: &Listing, _: &[Record]) -> Result<Applied, HostError> {
        Err(HostError::Other("lingering: no replica".into()))
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        Err(HostError::Other("lingering: no replica".into()))
    }
    fn items(&self, _: &mut dyn FnMut(&Record)) {}
    fn has_blob(&self, _: &str, _: BlobKind) -> bool {
        false
    }
    fn blob_len(&self, _: &str, _: BlobKind) -> Option<u64> {
        None
    }
    fn blob_partial(&self, _: &str, _: BlobKind) -> u64 {
        0
    }
    fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
        vec![]
    }
}

/// The host of an engine that hands out the base of an epoch this device left
/// ([`Config::serve_frozen`]): the replica frozen there, read only. Nothing is
/// applied to it and it never takes another id; no files.
pub struct FrozenHost {
    pub rep: Replica,
}

fn frozen_refuses<T>() -> Result<T, HostError> {
    Err(HostError::Other("frozen: this replica takes nothing".into()))
}

impl Host for FrozenHost {
    fn hello(&self) -> HelloInfo {
        let r = &self.rep;
        HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() }
    }
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError> {
        Ok(self.rep.delta_for(peer)?)
    }
    fn listing(&self) -> Result<Listing, HostError> {
        Ok(self.rep.listing()?)
    }
    fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, HostError> {
        Ok(self.rep.fetch(dots)?)
    }
    fn apply_delta(&mut self, _: &Delta) -> Result<Applied, HostError> {
        frozen_refuses()
    }
    fn full_wants(&self, _: &Listing) -> Vec<Dot> {
        vec![]
    }
    fn apply_full(&mut self, _: &Listing, _: &[Record]) -> Result<Applied, HostError> {
        frozen_refuses()
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        frozen_refuses()
    }
    fn items(&self, _: &mut dyn FnMut(&Record)) {}
    fn has_blob(&self, _: &str, _: BlobKind) -> bool {
        false
    }
    fn blob_len(&self, _: &str, _: BlobKind) -> Option<u64> {
        None
    }
    fn blob_partial(&self, _: &str, _: BlobKind) -> u64 {
        0
    }
    fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
        vec![]
    }
}

/// The host's check of a blob's bytes: AES-GCM over the whole file with the
/// file key from the item's sealed record (the only content check there is).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// It opens: this copy is good.
    Good,
    /// It does not open with the item's current key: damaged (or sealed for
    /// another key); not kept.
    Bad,
    /// Cannot tell here: the item is in a locked folder this device has not
    /// opened, its record has not arrived yet, or the host has no keys. The
    /// file is kept, but it is acknowledged only as "stored, unverified",
    /// which lets no device drop its copy.
    #[default]
    Unknown,
}

/// Everything that happens to the engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "in", rename_all = "snake_case")]
pub enum Input {
    /// Transport: an authenticated peer (`kind`: "desktop" / "web").
    PeerUp { peer: String, device: String, kind: String, path: Path },
    PeerDown { peer: String },
    Path { peer: String, path: Path },
    Message { peer: String, msg: Msg },
    Blob { peer: String, stream: u32, offset: u64, data: Vec<u8> },
    /// Transport: another running copy holds this device id (§2.6-3).
    Duplicate,
    /// A local commit (send it now; refresh local-only and back-fill).
    Changed,
    /// Own dots were made durable (a flush finished).
    Durable,
    /// The host rotated the device id by itself.
    Rotated,
    /// Timers. Call every 20–100 ms, or at [`Machine::next_deadline`].
    Tick,
    /// Answer to [`Action::ReadBlob`].
    BlobRead { peer: String, stream: u32, offset: u64, data: Result<Vec<u8>, String> },
    /// The transport did not take a chunk of [`Action::SendBlob`] (window
    /// full): the engine holds it and offers it again later. Feed it before
    /// any other input, and give back every later chunk for the same peer of
    /// the same batch too: then no chunk overtakes a refused one.
    BlobRefused { peer: String, stream: u32, offset: u64, data: Vec<u8> },
    /// Answer to [`Action::FinishBlob`]. `verdict`: what the host's check of
    /// the complete bytes found (on `Bad` the host did not keep the file).
    BlobStored {
        id: String,
        kind: BlobKind,
        result: Result<(), String>,
        #[serde(default)]
        verdict: Verdict,
        /// With `Good`: the identity (`gleanash_core::file_key_id`) of the
        /// file key the copy opened with. Empty: acknowledged as unverified.
        #[serde(default)]
        fk: String,
    },
    /// Answer to [`Action::VerifyBlob`] (a blob held here, checked again).
    BlobChecked {
        id: String,
        kind: BlobKind,
        verdict: Verdict,
        #[serde(default)]
        fk: String,
    },
    /// The host can open more than before (a folder password was entered,
    /// records arrived): check again the blobs whose verdict was `Unknown`.
    Recheck,
    /// A [`Action::WriteBlob`] failed (the partial file is dropped).
    BlobWriteFailed { id: String, kind: BlobKind, error: String },
    /// The user opened an original / scrolled to previews: fetch first.
    WantOriginal { id: String },
    /// The original the user is looking at now (`None`: none, the viewer was
    /// closed). It goes first: every other original asked for as a user
    /// request is taken to the background and
    /// goes on downloading there. The focus original has a download slot of
    /// its own besides the user slots.
    FocusOriginal { id: Option<String> },
    WantPreviews { ids: Vec<String> },
    /// Fetch the sealed bytes `offset..offset+len` of a blob **this device
    /// does not hold**, ahead of its whole-file download and apart from it
    /// `offset` is the host's to align to a
    /// segment boundary; `len` is 1..=[`MAX_RANGE_LEN`]. The bytes come back as
    /// [`Action::RangeData`]; when they cannot, as [`Action::RangeFailed`]
    /// (always one of the two, never silence). Starts, changes and counts for
    /// nothing in the whole-file download.
    WantRange { id: String, kind: BlobKind, offset: u64, len: u64 },
    /// Ask a connected desktop to fetch `url` as item `id` (§7). The answer
    /// is [`Note::FetchDone`] with the same `req`.
    FetchUrl { req: u64, url: String, id: String },
    /// Answer to [`Action::Fetch`].
    FetchDone { peer: String, req: u64, error: Option<String> },
    SetRole { role: Role },
    /// Who this device is (§13): its member id, its chain of cards and the
    /// key epoch it lives in. Set at start and after every follow.
    Identity { member: MemberId, chain: Chain, epoch: EpochId },
    /// Every membership document the host holds and the signatures among
    /// their [`gleanash_core::member::Tree::checks`] that verified (the
    /// host checks them, after [`Note::DocsArrived`] or its own changes).
    Docs { rekeys: Vec<Rekey>, admits: Vec<Admit>, ok: Vec<SigCheck> },
    /// The user's answers at contested epochs (§13.6), all of them: the host
    /// stores them. Set at start and after every change; never sent.
    Answers { answers: Answers },
    /// Following (§13.4): the cut this fresh replica must cover before the
    /// host replays its own-edit log ([`Note::BaseReady`]); None: not following.
    BaseCut { cut: Option<VClock> },
    /// After a follow (§13.4): own-edit log entries not replayed yet (all of
    /// them before the base is in; then the pending ones, waiting for their
    /// record or a locked folder's key). They are in no replica of this
    /// epoch, so no archive can have them: counted in
    /// [`Status::local_writes`] until replayed (VERIFY_FINDINGS G6). 0 when
    /// the follow is over.
    PendingEdits { n: u64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Action {
    Send { peer: String, msg: Msg },
    /// One chunk through the transport's blob path (`send_blob`); if it does
    /// not fit, give it back with [`Input::BlobRefused`].
    SendBlob { peer: String, stream: u32, offset: u64, data: Vec<u8> },
    /// Read `len` bytes of a held blob; answer [`Input::BlobRead`].
    ReadBlob { peer: String, stream: u32, id: String, kind: BlobKind, offset: u64, len: usize },
    /// Append to the partial download (`offset` = its current length).
    /// `total` is the sealed length the finished file will have (the same in
    /// every chunk of a download; a host that lets the part be read while it
    /// grows needs it as the file's size).
    WriteBlob { id: String, kind: BlobKind, offset: u64, total: u64, data: Vec<u8> },
    /// A chunk of a [`Input::WantRange`]: sealed bytes `offset..offset+len(data)`
    /// of a file of `total` sealed bytes, in order. For memory only: it is not
    /// part of any download, not written, not durable, not advertised
    /// (AGENTS.md invariant 2 is untouched). The range is complete when the
    /// bytes up to `min(offset_asked + len_asked, total)` have arrived.
    RangeData { id: String, kind: BlobKind, offset: u64, total: u64, data: Vec<u8> },
    /// The range asked for with [`Input::WantRange`] (`offset` as asked) will
    /// not come, or not all of it: no holder, no direct path, the peer does
    /// not know `range`, refused, lost. Chunks already given stay valid.
    /// `reason`: `"invalid"` (empty or too long range, bad id), `"held"` (the
    /// blob is here), `"offline"` (no connected device), `"no_direct"` (only
    /// devices behind the tunnel), `"no_range"` (only devices that do not
    /// know `range`), `"refused"` (every candidate said missing, busy or no),
    /// `"lost"` (the stream broke off, stalled, or its path or peer went away).
    RangeFailed { id: String, kind: BlobKind, offset: u64, reason: String },
    /// All `total` bytes are in: make them durable, check them with the
    /// item's file key ([`Verdict`]), and put the file in place unless the
    /// check failed (then drop it); answer [`Input::BlobStored`].
    FinishBlob { id: String, kind: BlobKind, total: u64 },
    /// Check a blob held here with the item's file key; answer
    /// [`Input::BlobChecked`]. May take a while (reads the whole file).
    VerifyBlob { id: String, kind: BlobKind },
    /// Delete a held blob that failed its check (it is fetched again).
    DropBlob { id: String, kind: BlobKind },
    /// Drop the partial download.
    AbortBlob { id: String, kind: BlobKind },
    /// Make own dots durable soon; answer [`Input::Durable`].
    Flush,
    /// The device id changed: drop the transport and connect again under it.
    Reconnect { device: String },
    /// Fetch a web address as item `id` for a peer; answer [`Input::FetchDone`].
    Fetch { peer: String, req: u64, url: String, id: String },
    /// Persist this [`SyncState`] JSON.
    SaveState { json: String },
    Note { note: Note },
}

/// For the user interface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "note", rename_all = "snake_case")]
pub enum Note {
    /// Something in [`Status`] changed.
    Status,
    BlobReady { id: String, kind: BlobKind },
    /// A requested blob is on no connected device.
    BlobUnavailable { id: String, kind: BlobKind },
    /// A requested original may only cross a direct path; the engine is
    /// waiting for one. The UI must not offer a relay override.
    BlobWaitingDirect { id: String, kind: BlobKind },
    /// A requested original cannot be stored here for lack of room
    /// ([`Host::file_space_ok`]): it is not requested again until there is.
    /// Said once per request, for originals only.
    BlobNoSpace { id: String, kind: BlobKind },
    FetchDone { req: u64, error: Option<String> },
    /// Equal vectors, different checksums even after the two passes of a
    /// full reconcile: a bug or damage the reconcile cannot repair. Logged
    /// and shown until the engine restarts, never silent (§2.4).
    Diverged { device: String },
    Error { text: String },
    Rotated { device: String },
    /// A peer sent membership documents this engine did not have. The host
    /// keeps them, verifies their signatures and gives everything back with
    /// [`Input::Docs`].
    DocsArrived { rekeys: Vec<Rekey>, admits: Vec<Admit> },
    /// What the documents mean for this device ([`crate::decide_here`]):
    /// stay, follow a rekey, removed, waiting for admission, or a contested
    /// epoch to ask the user about. Sent by the engine of the host's own
    /// epoch whenever it changes.
    Membership { decision: Decision },
    /// A device the rekeys did not know is here (its chain says it was
    /// admitted to an epoch on my path after the cut): admit it
    /// (§13.7, [`gleanash_core::member::Admit`]) and give the admission
    /// back with [`Input::Docs`]. The host checks the chain's signatures.
    AdmitWanted { chain: Chain },
    /// The fresh replica covers the cut ([`Input::BaseCut`]): replay now.
    BaseReady,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerSync {
    /// Waiting for the peer's hello.
    Hello,
    /// Deltas or a full reconcile in flight.
    Syncing,
    /// Same vector (and checksum) as this device.
    InSync,
    /// The peer has seen versions this device lacks (its deltas are due).
    Behind,
    Diverged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub id: String,
    pub kind: BlobKind,
    /// true: this device sends.
    pub out: bool,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerStatus {
    pub peer: String,
    pub device: String,
    pub kind: String,
    pub role: Option<Role>,
    pub path: Path,
    pub sync: PeerSync,
    pub transfers: Vec<Transfer>,
    pub bytes_in: u64,
    pub bytes_out: u64,
    /// The peer only exchanges documents with this engine (§13).
    #[serde(default)]
    pub linger: bool,
    /// The peer's key epoch (its hello).
    #[serde(default)]
    pub epoch: EpochId,
}

/// How many local-only originals the tunnel's size limit holds back, and their
/// sealed size together ([`Status::local_only_blocked`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalOnlyBlocked {
    pub n: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub device: String,
    pub role: Role,
    pub peers: Vec<PeerStatus>,
    /// Items whose record or original no archive peer has acknowledged
    /// ("이 기기에만 있음"), sorted.
    pub local_only: Vec<String>,
    /// Of those, the originals no archive can take over the relay tunnel
    /// because they are over its size limit ([`RELAY_ORIGINAL_LIMIT`]): counted
    /// only while an archive is connected and every path to an archive is the
    /// tunnel (they move once a direct path opens). Zero with no archive
    /// connected (that is "turn the PC on") or with any direct archive.
    #[serde(default)]
    pub local_only_blocked: LocalOnlyBlocked,
    /// Of `local_only`: items whose record has a version no archive has
    /// shown it has, sorted. The others are there only because a copy of
    /// their original here is not acknowledged (perhaps one fetched from an
    /// archive that cannot check it now: its locked folder closed there);
    /// an edit made here is not "only here" for that.
    #[serde(default)]
    pub local_records: Vec<String>,
    /// Of `local_records`: the items with a current version this device wrote, under any of its ids, sorted: what was added or
    /// edited here, not what another device brought. Not in the JSON: a front end in the browser asks the replica.
    #[serde(skip)]
    pub local_edits: Vec<String>,
    /// Of `local_only`: the items whose original is here and nowhere else as far as this device knows, sorted: no archive has
    /// acknowledged it (hearsay counts too), and it did not come from a device that is still a member
    /// ([`SyncState::fetched`]). Not in the JSON, as `local_edits`.
    #[serde(skip)]
    pub local_originals: Vec<String>,
    /// Items the direct acknowledgements alone would still list as only here
    /// but that `local_only` leaves out because other devices passed on that
    /// an archive has them (`held_by`), sorted.
    /// Display only: a front end that keeps its own marks of such originals
    /// (the web app's `localonly`) drops one from "only here" only when it is
    /// listed here, never because `local_only` lacks it (it may lack it for
    /// another reason: an acknowledged original this device may not free yet).
    #[serde(default)]
    pub heard_clear: Vec<String>,
    /// Writes of this device (any record: items, deletes, folders, devices,
    /// the library; in folders this device cannot open too) no archive has
    /// shown it has (A13), plus, after a follow, the own-edit log entries
    /// not replayed yet ([`Input::PendingEdits`], G6). Zero means losing
    /// this device loses nothing.
    #[serde(default)]
    pub local_writes: u64,
    /// Blobs still to fetch (user requests + back-fill) and how many of them
    /// no connected device has right now.
    pub wanted: usize,
    pub parked: usize,
    pub last_error: Option<String>,
    pub diverged: bool,
    /// This engine only hands out documents (an old room, or a closed one).
    #[serde(default)]
    pub linger: bool,
    /// Following: dots of the cut covered so far and in all.
    #[serde(default)]
    pub base: Option<(u64, u64)>,
    /// On a `cache`: archives that acknowledged originals here and that this
    /// device has not seen for [`Config::archive_seen_ms`] or longer. Their
    /// acknowledgements alone no longer let it drop a copy (§4.3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archives_unseen: Vec<UnseenArchive>,
    /// A device was disconnected and no archive of the new key epoch has
    /// shown this device its vector yet ([`SyncState::recheck`]):
    /// `local_only` and `local_writes` count what an archive confirmed before
    /// too, so a front end says "checking again with the archive" instead of
    /// the number. Display only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recheck: bool,
    /// The main relay said `dup` (another running copy holds this device id)
    /// more often than [`Config::rotate_limit`] allows, so this device does
    /// not rotate and leaves that relay alone for [`Config::rotate_window_ms`]
    /// (other relays and direct paths go on). A front end says "다른 곳에서 이
    /// 기기로 연결되어 있어 잠시 이 릴레이를 쓰지 않습니다". Display only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relay_resting: bool,
    /// A connected peer has finished its hello and listing exchange and this
    /// replica holds (durably) everything that peer showed it has: edits made
    /// elsewhere while this device was off are here. The front ends let the
    /// store's sweep delete files of dead records only from then on (or after
    /// a fallback time).
    #[serde(default)]
    pub caught_up: bool,
}

/// Queue sizes, for tests that check nothing grows without bound.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sizes {
    pub serve_per_peer: usize,
    pub reads_per_peer: usize,
    pub held_per_peer: usize,
    pub wants_in_flight_per_peer: usize,
    pub incoming_streams: usize,
    pub fetch_queue_per_peer: usize,
    pub owe_fetch_per_peer: usize,
    /// Membership documents held until their cards arrive, and the cards kept for them.
    pub pending_docs: usize,
    pub pending_cards: usize,
}

/// "원본은 ○○에 있음 · 오프라인": the devices to name when no connected device
/// has an original. One rule for the desktop and the web app: the `archive`
/// devices (they keep every original) that are not connected now; if there
/// are none, every other device that is not connected now. Never this device
/// and never a connected one (it was asked and does not have it). Keeps the
/// order of `devices` (id, role); empty: there is nobody to name.
pub fn where_original<'a>(devices: &'a [(String, Role)], me: &str, online: &BTreeSet<String>) -> Vec<&'a str> {
    let offline: Vec<&(String, Role)> = devices.iter().filter(|(id, _)| id != me && !online.contains(id)).collect();
    let archives: Vec<&str> = offline.iter().filter(|(_, r)| *r == Role::Archive).map(|(id, _)| id.as_str()).collect();
    if archives.is_empty() {
        offline.iter().map(|(id, _)| id.as_str()).collect()
    } else {
        archives
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_original_names_offline_archives_else_offline_devices() {
        let d = |v: &[(&str, Role)]| v.iter().map(|(i, r)| (i.to_string(), *r)).collect::<Vec<_>>();
        let on = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let devs = d(&[("me", Role::Cache), ("pc", Role::Archive), ("nas", Role::Archive), ("phone", Role::Cache)]);
        assert_eq!(where_original(&devs, "me", &on(&[])), ["pc", "nas"]);
        // A connected archive was asked already: not named.
        assert_eq!(where_original(&devs, "me", &on(&["pc"])), ["nas"]);
        // Every archive connected: the other devices that are not.
        assert_eq!(where_original(&devs, "me", &on(&["pc", "nas"])), ["phone"]);
        assert!(where_original(&devs, "me", &on(&["pc", "nas", "phone"])).is_empty());
        // This device is never named, even as an archive.
        let devs = d(&[("me", Role::Archive), ("tab", Role::Cache)]);
        assert_eq!(where_original(&devs, "me", &on(&[])), ["tab"]);
    }
}
