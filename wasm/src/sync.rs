//! `sync.*`: the sync state machine (crate `gleanash-sync`) for the web app.
//!
//! The [`Host`] of the machine is the library handle's in-memory replica
//! (gated: own dots are exposed only once JavaScript journaled them) plus an
//! index of the blobs held in OPFS / IndexedDB, kept here because the machine
//! asks for it synchronously. JavaScript supplies what only it can know: the
//! blob index (`sync.blobs`), fresh device ids (it has the random source),
//! durability (`Durable` after IndexedDB committed), the time, and the
//! results of file reads and writes (completion inputs).
//!
//! # Calls
//!
//! ```text
//! sync.new    {lib, cfg, state?, ids?: [fresh device ids]}      -> {s}
//! sync.new    {linger: {lib, device}, cfg}                      -> {s}  (§13.5: an engine for an
//!             older epoch's room, no replica (`NullHost`): documents only; feed it with lib 0)
//! sync.new    {frozen: text, cfg}                               -> {s}  (§13.4: the room of an epoch left,
//!             over its frozen replica (`replica.freeze`): hands the base out, send only; feed it with lib 0)
//! sync.feed   {s, lib, now, wall?, in: {in: <input>, …}, ids?}  -> {acts, journal, spare, deadline, device}
//!             (wall: Date.now(), this device's clock: when archives were seen, §4.3)
//!             (args: this header, a newline, then the protocol message of in:"message")
//! sync.space  {s, ok, files?}                                   -> true  (out of space or room again: the replica, or with
//!             `files` only the files: the machine requests no file and the records go on)
//! sync.blobs  {s, reset?, set: [{id, kind, len?, part?}]}       -> number held
//! sync.status {s, lib}                                          -> Status + {pending, stats, sizes}
//! sync.may_evict {s, lib, ids, wall?}                           -> ids an archive acknowledged for the
//!                                                                  file key this library's record has
//!                                                                  (and seen alive recently, or two did)
//! sync.where_original {devices: [{id, role}], me, online: [ids]} -> ids to name ("원본은 ○○에 있음")
//! sync.free   {s}
//! ```
//!
//! # Bytes
//!
//! Chunk bytes never go through JSON. An input carrying bytes (`blob`,
//! `blob_read`, `blob_refused`) names them with `ptr` / `len`: memory
//! JavaScript got from `gl_alloc(len)` and filled; this call takes it over.
//! An action carrying bytes (`send_blob`, `write_blob`) has `ptr` and `len`
//! instead of `data`: memory this module gives up; JavaScript copies it out
//! right after the call (before any other call: memory may grow) and returns
//! it with `gl_free(ptr, len)` (`ptr` 0 for no bytes: nothing to free).
//!
//! # Journal
//!
//! What the machine applied (a remote delta, a full reconcile, a device id
//! rotation) comes back in `journal` as the units of web/js/1a-store.js
//! (`{t:"delta", d}`, `{t:"full", l, f}`, `{t:"restore", l, f}`, `{t:"rotate", dev}`), already applied
//! to the replica. JavaScript writes them (one IndexedDB transaction each)
//! before it carries out any action of the same call, so no ack or forward
//! ever shows what is not on disk yet. Calls that can apply are fed inside
//! the store's write lock (see web/js/1c-sync.js).

use crate::{args, fail, out, with_lib, Fail, Lib, Res};
use gleanash_core::merge::{self, kind, ItemDoc};
use gleanash_core::{Applied, Delta, Dot, Listing, Record, Replica, VClock};
use gleanash_sync::{Action, BlobKind, Config, FrozenHost, HelloInfo, Host, HostError, Input, Machine, NullHost, Path, RelayRule, Role, Verdict, RELAY_BLOB_CAP, RELAY_ORIGINAL_LIMIT};
use serde::Deserialize;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod wire_in;
#[cfg(test)]
mod tests;

type Key = (String, bool);

fn key(id: &str, kind: BlobKind) -> Key {
    (id.to_string(), kind == BlobKind::Original)
}

/// One blob in the index: complete (`len`), or a partial download (`part`).
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    len: Option<u64>,
    part: u64,
}

struct SyncObj {
    m: Machine,
    blobs: BTreeMap<Key, Entry>,
    /// Fresh device ids for rotations (JavaScript refills them).
    spare: Vec<String>,
    /// Totals of blobs being finished (`FinishBlob` → `BlobStored`).
    finishing: BTreeMap<Key, u64>,
    /// An older epoch's room (§13.5): this host instead of a library handle.
    own: Option<Box<dyn Host>>,
    /// The replica is out of space (`sync.space`): receiving pauses.
    full: bool,
    /// Only files are (`sync.space` with `files`): the replica goes on receiving, no file is requested.
    files_full: bool,
    /// The page's wall clock at the last feed (`Date.now()`, the header's
    /// `wall`): the machine dates its sightings of archives with it.
    wall: Option<u64>,
    /// The page has given its whole blob index (`sync.blobs` with `reset`):
    /// until then `blobs` is not all that is held.
    indexed: bool,
}

thread_local! {
    static SYNCS: RefCell<(u32, HashMap<u32, Box<SyncObj>>)> = RefCell::new((0, HashMap::new()));
}

/// The machine's view of the library: the replica of a library handle, the
/// blob index, and where applied changes are journaled.
struct WebHost<'a> {
    lib: &'a mut Lib,
    blobs: &'a BTreeMap<Key, Entry>,
    spare: &'a mut Vec<String>,
    journal: &'a mut Vec<String>,
    /// The page has no room to store more.
    full: bool,
    /// The page has room for the replica but not for files.
    files_full: bool,
    /// `Date.now()` of this call (None: not given).
    wall: Option<u64>,
    /// The page has given its whole blob index (`sync.blobs` with `reset`).
    indexed: bool,
}

impl WebHost<'_> {
    /// Does this item have such a blob at all? From its merged plaintext when
    /// JavaScript opened it; unknown (locked, not opened yet) counts as yes.
    /// A clip has a preview but no original.
    fn has_kind(&self, r: &Record, k: BlobKind) -> bool {
        let l: &Lib = self.lib;
        if let Some(f) = l.merger.file(r) {
            return if k == BlobKind::Original { f.has_original() } else { f.has_preview() };
        }
        let doc = merge::decode::<ItemDoc>(r, &mut |_, x| l.plain.get(&x.dot).and_then(|(_, p)| p.clone())).and_then(|s| merge::merge_item(&s));
        match doc {
            Some(d) => if k == BlobKind::Original { d.file.has_original() } else { d.file.has_preview() },
            None => true,
        }
    }
    /// The plaintext size of the record's file, when this page can read it.
    fn file_size(&self, id: &str) -> Option<u64> {
        let l: &Lib = self.lib;
        let r = l.rep.record(id)?;
        if let Some(f) = l.merger.file(r) {
            return Some(f.size);
        }
        let doc = merge::decode::<ItemDoc>(r, &mut |_, x| l.plain.get(&x.dot).and_then(|(_, p)| p.clone())).and_then(|s| merge::merge_item(&s));
        doc.map(|d| d.file.size)
    }
}

impl Host for WebHost<'_> {
    fn hello(&self) -> HelloInfo {
        let r = &self.lib.rep;
        HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() }
    }
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError> {
        Ok(self.lib.rep.delta_for(peer)?)
    }
    fn space_ok(&self) -> bool {
        !self.full
    }
    fn file_space_ok(&self) -> bool {
        !self.full && !self.files_full
    }
    fn wall_ms(&self) -> Option<u64> {
        self.wall
    }
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
        if self.full {
            return Err(HostError::Other("no space".into()));
        }
        let r = &mut self.lib.rep;
        let (v0, h0) = (r.vector().clone(), r.horizon().clone());
        let ap = r.apply_delta(d)?;
        // As HStore.applyDelta: an empty delta that changed nothing is not journaled.
        if !d.records.is_empty() || r.vector() != &v0 || r.horizon() != &h0 {
            self.journal.push(format!(r#"{{"t":"delta","d":{}}}"#, serde_json::to_string(d).map_err(|e| HostError::Other(e.to_string()))?));
        }
        self.lib.touch(&ap.changed);
        Ok(ap)
    }
    fn apply_delta_owned(&mut self, d: Delta) -> Result<Applied, HostError> {
        if self.full {
            return Err(HostError::Other("no space".into()));
        }
        // The journal unit first (same text), then the records move in.
        let unit = format!(r#"{{"t":"delta","d":{}}}"#, serde_json::to_string(&d).map_err(|e| HostError::Other(e.to_string()))?);
        let has = !d.records.is_empty();
        let r = &mut self.lib.rep;
        let (v0, h0) = (r.vector().clone(), r.horizon().clone());
        let ap = r.apply_delta_owned(d)?;
        if has || r.vector() != &v0 || r.horizon() != &h0 {
            self.journal.push(unit);
        }
        self.lib.touch(&ap.changed);
        Ok(ap)
    }
    fn listing(&self) -> Result<Listing, HostError> {
        Ok(self.lib.rep.listing()?)
    }
    fn full_wants(&self, l: &Listing) -> Vec<Dot> {
        self.lib.rep.full_wants(l)
    }
    fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, HostError> {
        Ok(self.lib.rep.fetch(dots)?)
    }
    fn apply_full(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        if self.full {
            return Err(HostError::Other("no space".into()));
        }
        let ap = self.lib.rep.apply_full(l, fetched)?;
        self.lib.touch(&ap.changed);
        self.journal.push(format!(r#"{{"t":"full","l":{},"f":{}}}"#, serde_json::to_string(l).map_err(|e| HostError::Other(e.to_string()))?, serde_json::to_string(fetched).map_err(|e| HostError::Other(e.to_string()))?));
        Ok(ap)
    }
    fn lost_wants(&self, l: &Listing) -> Vec<Dot> {
        self.lib.rep.lost_wants(l)
    }
    fn vector(&self) -> VClock {
        self.lib.rep.vector().clone()
    }
    /// The key of the merged record here; empty when it cannot be read here
    /// (a locked folder not opened: then no acknowledgement matches, and the
    /// picture stays local-only, A13).
    fn file_key(&self, id: &str) -> Option<String> {
        let fk = record_fk(self.lib, id);
        if !fk.is_empty() {
            return Some(fk);
        }
        // Sealed with a folder key: not readable here, so no acknowledgment
        // counts (A13). Otherwise its plaintext was not handed over (yet):
        // cannot tell, any key counts.
        self.lib.rep.record(id).filter(|r| r.vers.iter().any(|x| x.k.is_some())).map(|_| String::new())
    }
    fn relay_rule(&self, id: &str, kind: BlobKind) -> RelayRule {
        if kind == BlobKind::Original && self.file_size(id).is_some_and(|n| n >= RELAY_ORIGINAL_LIMIT) {
            return RelayRule::DirectOnly;
        }
        if self.blobs.get(&key(id, kind)).and_then(|e| e.len).is_some_and(|n| n > RELAY_BLOB_CAP) {
            return RelayRule::DirectOnly;
        }
        RelayRule::Allowed
    }
    /// The archives of the device records, named as acknowledgements name them.
    fn archive_whos(&self) -> Option<BTreeSet<String>> {
        let l: &Lib = self.lib;
        Some(
            l.merger
                .view()
                .meta
                .iter()
                .filter(|(id, _)| l.rep.record(id).is_some_and(|r| r.kind == kind::DEVICE))
                .filter(|(_, m)| merge::DeviceDoc::from_meta(m).role == Role::Archive)
                .map(|(id, m)| match m.get("member").and_then(|v| v.as_str()) {
                    Some(mid) => format!("m:{mid}"),
                    None => format!("d:{id}"),
                })
                .collect(),
        )
    }
    fn restore_lost(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        let ap = self.lib.rep.restore_lost(l, fetched)?;
        if !ap.changed.is_empty() {
            self.lib.touch(&ap.changed);
            // `r`: the dots taken back, which the store notes with the time; a replay ignores it.
            self.journal.push(format!(
                r#"{{"t":"restore","l":{},"f":{},"r":{}}}"#,
                serde_json::to_string(l).map_err(|e| HostError::Other(e.to_string()))?,
                serde_json::to_string(fetched).map_err(|e| HostError::Other(e.to_string()))?,
                serde_json::to_string(&ap.revived).map_err(|e| HostError::Other(e.to_string()))?
            ));
        }
        Ok(ap)
    }
    /// G3: closed-epoch writes reach a follower only with the base.
    fn screen_sender(&self, from: &str, vs: &VClock, recs: &[Record], l: Option<&Listing>) -> Result<(), HostError> {
        Ok(self.lib.rep.screen_sender(from, vs, recs, l)?)
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        let Some(dev) = self.spare.pop() else { return Err(HostError::Other("no fresh device id at hand".into())) };
        self.lib.rep.rotate(dev.clone())?;
        self.journal.push(format!(r#"{{"t":"rotate","dev":{}}}"#, Value::String(dev.clone())));
        Ok(dev)
    }
    fn items(&self, f: &mut dyn FnMut(&Record)) {
        for r in self.lib.rep.records().filter(|r| r.kind == kind::ITEM && r.is_live()) {
            f(r);
        }
    }
    fn has_blob(&self, id: &str, kind: BlobKind) -> bool {
        self.blobs.get(&key(id, kind)).is_some_and(|e| e.len.is_some())
    }
    fn blob_index_known(&self) -> bool {
        self.indexed
    }
    fn held_originals(&self) -> Vec<String> {
        self.blobs.iter().filter(|(k, e)| k.1 && e.len.is_some()).map(|(k, _)| k.0.clone()).collect()
    }
    fn blob_len(&self, id: &str, kind: BlobKind) -> Option<u64> {
        self.blobs.get(&key(id, kind)).and_then(|e| e.len)
    }
    fn blob_partial(&self, id: &str, kind: BlobKind) -> u64 {
        self.blobs.get(&key(id, kind)).filter(|e| e.len.is_none()).map_or(0, |e| e.part)
    }
    fn missing_blobs(&self, k: BlobKind) -> Vec<String> {
        self.lib.rep.records().filter(|r| r.kind == kind::ITEM && r.is_live() && !self.has_blob(&r.id, k) && self.has_kind(r, k)).map(|r| r.id.clone()).collect()
    }
}

/// The identity of the file key of an item's merged record here (empty: no
/// record, not readable here, or an address-only item).
fn record_fk(l: &Lib, id: &str) -> String {
    l.rep.record(id).and_then(|r| l.merger.file(r)).map_or(String::new(), |f| gleanash_core::file_key_id(&f.fk))
}

/// Take the bytes JavaScript put at `[ptr, len]` (from `gl_alloc(len)`).
fn take_bin(bin: Option<(usize, usize)>) -> Vec<u8> {
    match bin {
        // SAFETY: the loader allocated exactly this with gl_alloc(len) (capacity len.max(1)) and hands it over.
        Some((p, n)) if p != 0 => unsafe { Vec::from_raw_parts(p as *mut u8, n, n.max(1)) },
        _ => vec![],
    }
}

/// Give bytes to JavaScript: (ptr, len); it frees them with gl_free(ptr, len).
fn give(data: Vec<u8>) -> (usize, usize) {
    if data.is_empty() {
        return (0, 0);
    }
    let b = data.into_boxed_slice();
    let n = b.len();
    (Box::into_raw(b) as *mut u8 as usize, n)
}

/// The input of `sync.feed`, from its header line (flat, untagged by serde:
/// internally tagged enums would pull serde's buffering machinery into the
/// module, about 150 KB). A `message` carries its protocol message as the
/// second line; byte-carrying inputs name their bytes with `ptr` / `len`.
#[derive(Deserialize)]
struct In {
    #[serde(rename = "in")]
    tag: String,
    peer: Option<String>,
    device: Option<String>,
    /// Peer kind ("desktop" / "web") or blob kind ("thumb" / "original").
    kind: Option<String>,
    path: Option<Path>,
    /// Message type (`message`).
    t: Option<String>,
    stream: Option<u32>,
    offset: Option<u64>,
    /// `want_range`: how many sealed bytes (`len` is the byte count of `ptr`).
    length: Option<u64>,
    error: Option<String>,
    id: Option<String>,
    ids: Option<Vec<String>>,
    req: Option<u64>,
    url: Option<String>,
    role: Option<Role>,
    /// `blob_stored` / `blob_checked`: "good", "bad" or "unknown".
    verdict: Option<Verdict>,
    /// With "good": the identity of the file key it opened with (A11).
    /// Left out: the key of the item's merged record here.
    fk: Option<String>,
    #[serde(default)]
    ptr: usize,
    #[serde(default)]
    len: usize,
}

fn need<T>(v: Option<T>, tag: &str, what: &str) -> Result<T, Fail> {
    v.ok_or_else(|| fail("BadArgs", format!("input {tag}: no {what}")))
}

fn blob_kind(k: Option<String>, tag: &str) -> Result<BlobKind, Fail> {
    match k.as_deref() {
        Some("thumb") => Ok(BlobKind::Thumb),
        Some("original") => Ok(BlobKind::Original),
        _ => Err(fail("BadArgs", format!("input {tag}: blob kind"))),
    }
}

fn input_of(i: In, body: &str) -> Result<Input, Fail> {
    // The bytes are ours from here on, whatever fails below.
    let data = take_bin(Some((i.ptr, i.len)));
    let tag = i.tag.as_str();
    let peer = || need(i.peer.clone(), tag, "peer");
    Ok(match tag {
        "peer_up" => Input::PeerUp { peer: peer()?, device: i.device.clone().unwrap_or_default(), kind: i.kind.clone().unwrap_or_default(), path: i.path.unwrap_or(Path::Tunnel) },
        "peer_down" => Input::PeerDown { peer: peer()? },
        "path" => Input::Path { peer: peer()?, path: need(i.path, tag, "path")? },
        "message" => Input::Message { peer: peer()?, msg: wire_in::msg(&need(i.t.clone(), tag, "t")?, body)? },
        "blob" => Input::Blob { peer: peer()?, stream: need(i.stream, tag, "stream")?, offset: need(i.offset, tag, "offset")?, data },
        "blob_refused" => Input::BlobRefused { peer: peer()?, stream: need(i.stream, tag, "stream")?, offset: need(i.offset, tag, "offset")?, data },
        "blob_read" => Input::BlobRead { peer: peer()?, stream: need(i.stream, tag, "stream")?, offset: need(i.offset, tag, "offset")?, data: i.error.clone().map_or(Ok(data), Err) },
        "blob_stored" => Input::BlobStored { id: need(i.id.clone(), tag, "id")?, kind: blob_kind(i.kind.clone(), tag)?, result: i.error.clone().map_or(Ok(()), Err), verdict: i.verdict.unwrap_or_default(), fk: i.fk.clone().unwrap_or_default() },
        "blob_checked" => Input::BlobChecked { id: need(i.id.clone(), tag, "id")?, kind: blob_kind(i.kind.clone(), tag)?, verdict: i.verdict.unwrap_or_default(), fk: i.fk.clone().unwrap_or_default() },
        "recheck" => Input::Recheck,
        "blob_write_failed" => Input::BlobWriteFailed { id: need(i.id.clone(), tag, "id")?, kind: blob_kind(i.kind.clone(), tag)?, error: i.error.clone().unwrap_or_default() },
        "duplicate" => Input::Duplicate,
        "changed" => Input::Changed,
        "durable" => Input::Durable,
        "rotated" => Input::Rotated,
        "tick" => Input::Tick,
        "want_original" => Input::WantOriginal { id: need(i.id.clone(), tag, "id")? },
        // The original looked at ("id": null: none, the viewer was closed).
        "focus_original" => Input::FocusOriginal { id: i.id.clone() },
        "want_previews" => Input::WantPreviews { ids: need(i.ids.clone(), tag, "ids")? },
        "want_range" => Input::WantRange { id: need(i.id.clone(), tag, "id")?, kind: blob_kind(i.kind.clone(), tag)?, offset: need(i.offset, tag, "offset")?, len: need(i.length, tag, "length")? },
        "fetch_url" => Input::FetchUrl { req: need(i.req, tag, "req")?, url: need(i.url.clone(), tag, "url")?, id: need(i.id.clone(), tag, "id")? },
        "fetch_done" => Input::FetchDone { peer: peer()?, req: need(i.req, tag, "req")?, error: i.error.clone() },
        "set_role" => Input::SetRole { role: need(i.role, tag, "role")? },
        // Membership (§13): the second line holds the fields (R3 drives these).
        "identity" => {
            #[derive(Deserialize)]
            struct A {
                member: String,
                chain: gleanash_core::member::Chain,
                #[serde(default)]
                epoch: gleanash_core::member::EpochId,
            }
            let A { member, chain, epoch } = crate::args(body)?;
            Input::Identity { member, chain, epoch }
        }
        "docs" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                rekeys: Vec<gleanash_core::member::Rekey>,
                #[serde(default)]
                admits: Vec<gleanash_core::member::Admit>,
                #[serde(default)]
                ok: Vec<gleanash_core::member::SigCheck>,
            }
            let A { rekeys, admits, ok } = crate::args(body)?;
            Input::Docs { rekeys, admits, ok }
        }
        "answers" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                answers: gleanash_core::member::Answers,
            }
            Input::Answers { answers: crate::args::<A>(body)?.answers }
        }
        "base_cut" => {
            #[derive(Deserialize)]
            struct A {
                cut: Option<gleanash_core::VClock>,
            }
            Input::BaseCut { cut: crate::args::<A>(body)?.cut }
        }
        "pending_edits" => {
            #[derive(Deserialize)]
            struct A {
                n: u64,
            }
            Input::PendingEdits { n: crate::args::<A>(body)?.n }
        }
        _ => return Err(fail("BadArgs", format!("unknown input {tag}"))),
    })
}

fn q(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// Actions as JSON text (bytes handed over as memory); the blob index follows
/// the writes the machine orders (JavaScript carries them out in this order).
/// Only string serializers: `serde_json::Value` conversions of the protocol
/// types would double the generated code.
fn acts_out(o: &mut SyncObj, acts: Vec<Action>) -> Result<String, Fail> {
    let mut list = Vec::with_capacity(acts.len());
    for a in acts {
        list.push(match a {
            Action::SendBlob { peer, stream, offset, data } => {
                let (ptr, len) = give(data);
                format!(r#"{{"act":"send_blob","peer":{},"stream":{stream},"offset":{offset},"ptr":{ptr},"len":{len}}}"#, q(&peer))
            }
            Action::RangeData { id, kind, offset, total, data } => {
                // Memory only (B'1): not in the blob index, bytes handed over like a send.
                let (ptr, len) = give(data);
                format!(r#"{{"act":"range_data","id":{},"kind":"{}","offset":{offset},"total":{total},"ptr":{ptr},"len":{len}}}"#, q(&id), kind_str(kind))
            }
            Action::WriteBlob { id, kind, offset, total, data } => {
                let e = o.blobs.entry(key(&id, kind)).or_default();
                e.len = None;
                e.part = offset + data.len() as u64;
                let (ptr, len) = give(data);
                format!(r#"{{"act":"write_blob","id":{},"kind":"{}","offset":{offset},"total":{total},"ptr":{ptr},"len":{len}}}"#, q(&id), kind_str(kind))
            }
            a => {
                match &a {
                    Action::FinishBlob { id, kind, total } => {
                        o.finishing.insert(key(id, *kind), *total);
                    }
                    Action::AbortBlob { id, kind } => {
                        let k = key(id, *kind);
                        if o.blobs.get(&k).is_some_and(|e| e.len.is_none()) {
                            o.blobs.remove(&k);
                        }
                    }
                    Action::DropBlob { id, kind } => {
                        o.blobs.remove(&key(id, *kind));
                    }
                    _ => {}
                }
                serde_json::to_string(&a)?
            }
        });
    }
    Ok(format!("[{}]", list.join(",")))
}

fn kind_str(k: BlobKind) -> &'static str {
    match k {
        BlobKind::Thumb => "thumb",
        BlobKind::Original => "original",
    }
}

fn with_sync<T>(s: u32, f: impl FnOnce(&mut SyncObj) -> Result<T, Fail>) -> Result<T, Fail> {
    // Taken out while it runs: the library is reached through another table.
    let mut o = SYNCS.with(|c| c.borrow_mut().1.remove(&s)).ok_or_else(|| fail("NoHandle", format!("no sync engine {s}")))?;
    let r = f(&mut o);
    SYNCS.with(|c| c.borrow_mut().1.insert(s, o));
    r
}

#[derive(Deserialize)]
struct S {
    s: u32,
}

pub fn sync_op(name: &str, a: &str) -> Res {
    match name {
        // The page is out of space or has room again. `files`: only
        // files are (or no longer are); the replica goes on.
        "space" => {
            #[derive(Deserialize)]
            struct A {
                s: u32,
                ok: bool,
                #[serde(default)]
                files: bool,
            }
            let A { s, ok, files } = args(a)?;
            with_sync(s, |o| {
                if files {
                    o.files_full = !ok;
                } else {
                    o.full = !ok;
                }
                Ok("true".to_string())
            })
        }
        "new" => {
            #[derive(Deserialize)]
            struct Linger {
                lib: String,
                device: String,
            }
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                lib: u32,
                #[serde(default)]
                cfg: Config,
                state: Option<String>,
                #[serde(default)]
                ids: Vec<String>,
                linger: Option<Linger>,
                frozen: Option<String>,
            }
            let A { lib, mut cfg, state, ids, linger, frozen } = args(a)?;
            let own: Option<Box<dyn Host>> = match (frozen, linger) {
                (Some(text), _) => {
                    cfg.serve_frozen = true;
                    Some(Box::new(FrozenHost { rep: Replica::frozen(&text, gleanash_core::DEFAULT_TOMB_CAP)? }))
                }
                (None, Some(Linger { lib, device })) => Some(Box::new(NullHost { lib, device })),
                (None, None) => None,
            };
            if let Some(host) = own {
                let m = Machine::new(cfg, host.as_ref(), None);
                let o = Box::new(SyncObj { m, blobs: BTreeMap::new(), spare: vec![], finishing: BTreeMap::new(), own: Some(host), full: false, files_full: false, wall: None, indexed: false });
                let s = SYNCS.with(|c| {
                    let mut c = c.borrow_mut();
                    c.0 += 1;
                    let s = c.0;
                    c.1.insert(s, o);
                    s
                });
                return out(&json!({"s": s}));
            }
            let m = with_lib(lib, |l| {
                let mut spare = vec![];
                let mut journal = vec![];
                let blobs = BTreeMap::new();
                let host = WebHost { lib: l, blobs: &blobs, spare: &mut spare, journal: &mut journal, full: false, files_full: false, wall: None, indexed: false };
                Ok(Machine::new(cfg, &host, state.as_deref()))
            })?;
            let o = Box::new(SyncObj { m, blobs: BTreeMap::new(), spare: ids, finishing: BTreeMap::new(), own: None, full: false, files_full: false, wall: None, indexed: false });
            let s = SYNCS.with(|c| {
                let mut c = c.borrow_mut();
                c.0 += 1;
                let s = c.0;
                c.1.insert(s, o);
                s
            });
            out(&json!({"s": s}))
        }
        "feed" => {
            // Two lines: a small header, then the input (a protocol message
            // stays one parse). An input with bytes is all in the header.
            #[derive(Deserialize)]
            struct A {
                s: u32,
                lib: u32,
                now: u64,
                /// `Date.now()`: this device's wall clock (sightings of archives, §4.3).
                #[serde(default)]
                wall: Option<u64>,
                #[serde(rename = "in")]
                input: In,
                #[serde(default)]
                ids: Vec<String>,
            }
            let (head, body) = a.split_once('\n').unwrap_or((a, ""));
            let A { s, lib, now, wall, input, ids } = args(head)?;
            let mut input = input_of(input, body)?;
            if SYNCS.with(|c| c.borrow().1.get(&s).is_some_and(|o| o.own.is_some())) {
                // An older epoch's room: no library handle.
                return with_sync(s, |o| {
                    let Some(mut h) = o.own.take() else { return Err(fail("BadArgs", "not an old room's engine")) };
                    let acts = o.m.handle(h.as_mut(), now, input);
                    o.own = Some(h);
                    let acts = acts_out(o, acts)?;
                    let deadline = o.m.next_deadline().map_or("null".to_string(), |d| d.to_string());
                    Ok(format!(r#"{{"acts":{acts},"journal":[],"spare":0,"deadline":{deadline},"device":{}}}"#, q(o.m.device())))
                });
            }
            // A "good" verdict without the key's identity: the key of the
            // item's merged record here (what JavaScript checked it with).
            if let Input::BlobStored { id, verdict: Verdict::Good, fk, .. } | Input::BlobChecked { id, verdict: Verdict::Good, fk, .. } = &mut input {
                if fk.is_empty() {
                    *fk = with_lib(lib, |l| Ok(record_fk(l, id)))?;
                }
            }
            with_sync(s, |o| {
                o.spare.extend(ids);
                if wall.is_some() {
                    o.wall = wall;
                }
                if let Input::BlobStored { id, kind, result, verdict, .. } = &input {
                    let k = key(id, *kind);
                    let total = o.finishing.remove(&k);
                    match (result, total) {
                        // Kept unless its check failed (then JavaScript dropped it).
                        (Ok(()), Some(t)) if *verdict != Verdict::Bad => {
                            o.blobs.insert(k, Entry { len: Some(t), part: 0 });
                        }
                        _ => {
                            if o.blobs.get(&k).is_some_and(|e| e.len.is_none()) {
                                o.blobs.remove(&k);
                            }
                        }
                    }
                }
                let mut journal = vec![];
                let acts = with_lib(lib, |l| {
                    let mut host = WebHost { lib: l, blobs: &o.blobs, spare: &mut o.spare, journal: &mut journal, full: o.full, files_full: o.files_full, wall: o.wall, indexed: o.indexed };
                    Ok(o.m.handle(&mut host, now, input))
                })?;
                let device = with_lib(lib, |l| Ok(l.rep.device().to_string()))?;
                let acts = acts_out(o, acts)?;
                let deadline = o.m.next_deadline().map_or("null".to_string(), |d| d.to_string());
                Ok(format!(r#"{{"acts":{acts},"journal":[{}],"spare":{},"deadline":{deadline},"device":{}}}"#, journal.join(","), o.spare.len(), q(&device)))
            })
        }
        "blobs" => {
            #[derive(Deserialize)]
            struct Set {
                id: String,
                kind: BlobKind,
                len: Option<u64>,
                #[serde(default)]
                part: u64,
            }
            #[derive(Deserialize)]
            struct A {
                s: u32,
                #[serde(default)]
                reset: bool,
                set: Vec<Set>,
            }
            let A { s, reset, set } = args(a)?;
            with_sync(s, |o| {
                if reset {
                    o.blobs.clear();
                    o.indexed = true;
                }
                for x in set {
                    let k = key(&x.id, x.kind);
                    if x.len.is_none() && x.part == 0 {
                        o.blobs.remove(&k);
                    } else {
                        o.blobs.insert(k, Entry { len: x.len, part: if x.len.is_some() { 0 } else { x.part } });
                    }
                }
                out(&o.blobs.values().filter(|e| e.len.is_some()).count())
            })
        }
        "status" => {
            #[derive(Deserialize)]
            struct A {
                s: u32,
                lib: u32,
            }
            let A { s, lib } = args(a)?;
            with_sync(s, |o| {
                if let Some(h) = &o.own {
                    let st = serde_json::to_string(&o.m.status(h.as_ref()))?;
                    return Ok(format!("{},\"pending\":0,\"held\":0,\"acked\":0}}", &st[..st.len() - 1]));
                }
                let st = with_lib(lib, |l| {
                    let (mut spare, mut journal) = (vec![], vec![]);
                    let host = WebHost { lib: l, blobs: &o.blobs, spare: &mut spare, journal: &mut journal, full: false, files_full: false, wall: o.wall, indexed: o.indexed };
                    Ok(o.m.status(&host))
                })?;
                let st = serde_json::to_string(&st)?;
                let (stats, sz, cfg) = (o.m.stats(), o.m.sizes(), o.m.config());
                let extra = json!({
                    "pending": o.m.pending_wants(),
                    "stats": {"deltas_out": stats.deltas_out, "deltas_in": stats.deltas_in, "listings_out": stats.listings_out, "fulls_in": stats.fulls_in, "gaps": stats.gaps, "rehellos": stats.rehellos, "repairs": stats.repairs, "bad_blobs": stats.bad_blobs},
                    "sizes": {"serve": sz.serve_per_peer, "reads": sz.reads_per_peer, "held": sz.held_per_peer, "wants": sz.wants_in_flight_per_peer, "incoming": sz.incoming_streams, "fetch": sz.fetch_queue_per_peer, "owe": sz.owe_fetch_per_peer},
                    "acked": o.m.state().acks.len(),
                    "held": o.blobs.values().filter(|e| e.len.is_some()).count(),
                    "limit": cfg.tunnel_original_limit.min(RELAY_ORIGINAL_LIMIT),
                    "archive": cfg.role == Role::Archive,
                })
                .to_string();
                // Both are objects: join them.
                Ok(format!("{},{}", &st[..st.len() - 1], &extra[1..]))
            })
        }
        "where_original" => {
            // The one rule of "원본은 ○○에 있음 · 오프라인" (gleanash_sync::where_original).
            #[derive(Deserialize)]
            struct D {
                id: String,
                #[serde(default)]
                role: Role,
            }
            #[derive(Deserialize)]
            struct A {
                devices: Vec<D>,
                me: String,
                #[serde(default)]
                online: Vec<String>,
            }
            let A { devices, me, online } = args(a)?;
            let devices: Vec<(String, Role)> = devices.into_iter().map(|d| (d.id, d.role)).collect();
            let online = online.into_iter().collect();
            out(&gleanash_sync::where_original(&devices, &me, &online))
        }
        "may_evict" => {
            #[derive(Deserialize)]
            struct A {
                s: u32,
                lib: u32,
                ids: Vec<String>,
                /// Key identities known otherwise (tests): id → file_key_id.
                #[serde(default)]
                fks: BTreeMap<String, String>,
                /// `Date.now()` (else the wall clock of the last feed).
                #[serde(default)]
                wall: Option<u64>,
            }
            let A { s, lib, ids, fks, wall } = args(a)?;
            // Only for the file key this library's own record has (A11).
            let keyed: Vec<(String, String)> = with_lib(lib, |l| Ok(ids.into_iter().map(|id| {
                let fk = fks.get(&id).cloned().unwrap_or_else(|| record_fk(l, &id));
                (id, fk)
            }).collect()))?;
            with_sync(s, |o| {
                // An archive's word counts only while it was seen alive
                // recently, or two archives said so.
                let ok: Vec<String> = keyed
                    .into_iter()
                    .filter(|(id, fk)| match wall {
                        Some(w) => o.m.may_evict_at(id, fk, w),
                        None => o.m.may_evict(id, fk),
                    })
                    .map(|(id, _)| id)
                    .collect();
                out(&ok)
            })
        }
        "free" => {
            let S { s } = args(a)?;
            out(&SYNCS.with(|c| c.borrow_mut().1.remove(&s).is_some()))
        }
        _ => Err(fail("UnknownOp", format!("sync.{name}"))),
    }
}
