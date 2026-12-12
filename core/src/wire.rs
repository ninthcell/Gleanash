//! Peer protocol messages. Types and the chunking
//! of deltas and listings; no transport. Every message is one JSON object
//! with a `"t"` tag. Blob bytes travel as `data` here; a binary transport
//! may carry them outside the JSON frame instead.

use crate::member::{AdmitRef, Card, Chain, EpochId, RekeyRef};
use crate::store::{Delta, ListEntry, Listing, Record};
use crate::vclock::{Dot, VClock};
use serde::{Deserialize, Serialize};

/// Hard cap on one sealed BLOB stream through the relay tunnel. The relay
/// enforces it from the plaintext BLOB header (offset and length); it is
/// deliberately media-blind because the relay cannot see the library.
pub const RELAY_BLOB_CAP: u64 = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Keeps every original.
    Archive,
    #[default]
    Cache,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobKind {
    Thumb,
    Original,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    /// First message on a session. "How far I have seen your device id" is
    /// `v[your device]`; a receiver whose counter is below it must rotate
    /// (`Replica::peer_saw_more`).
    Hello {
        lib: String,
        device: String,
        v: VClock,
        h: VClock,
        digest: String,
        role: Role,
        /// Protocol version.
        #[serde(default)]
        proto: u32,
        /// The sender's key epoch (§13; epoch 0 is omitted, as by older peers).
        #[serde(default, skip_serializing_if = "is_genesis")]
        epoch: EpochId,
        /// The sender exchanges only membership documents here, never
        /// replica data or files: it lingers in an older epoch's room, or it
        /// knows a rekey that closed this room's epoch.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        linger: bool,
        /// The sender's chain of cards (a root first, itself last), so that a
        /// member can admit a device the rekeys did not know (§13.7).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        chain: Chain,
        /// The sender answers `BlobRange` (docs/PROTOCOL.md §12.5). Absent
        /// from older peers, which are never sent one.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        range: bool,
        /// The sender answers `WhoHas` with `HeldBy` and may ask it
        /// (docs/PROTOCOL.md §12.1, display only). Absent from older peers,
        /// which are never sent either.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        heard: bool,
    },
    /// Membership documents (§13): rekeys and admissions the receiver can
    /// use (a rekey only if the receiver holds the key of its `from` epoch),
    /// in wire form (cards by hash), with the cards they name that this
    /// session has not carried yet (docs/PQC_DESIGN.md §4.2).
    Docs {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cards: Vec<Card>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rekeys: Vec<RekeyRef>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        admits: Vec<AdmitRef>,
    },
    /// One piece of a delta; applied only together with all others.
    Delta { seq: u32, records: Vec<Record> },
    /// The delta is complete: `chunks` pieces were sent.
    DeltaEnd {
        #[serde(rename = "for")]
        for_v: VClock,
        vs: VClock,
        chunks: u32,
    },
    /// After applying, once it is durable (VERIFY_FINDINGS A1): my vector and
    /// checksum (the next delta's `for`; equal vectors must have equal
    /// checksums). Sent to every connected peer, not only the sender (F1): a
    /// peer about to forward the same change sees I have it.
    /// `hold` (F2, ms, 0 omitted): I am taking a large catch-up from another
    /// peer; hold deltas to me until an ack without `hold` or this long.
    Ack {
        v: VClock,
        digest: String,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        hold: u64,
    },
    /// Ask the peer for its full reconcile listing: on equal vectors with
    /// different checksums, or when a listing being received broke off
    /// (`FullGone`, a missing version). A sender whose horizon the receiver
    /// does not cover sends its listing unasked instead of a delta.
    FullReq {},
    /// One piece of a listing.
    Full { seq: u32, entries: Vec<ListEntry> },
    /// The listing is complete. `digest`: the sender's checksum at the moment
    /// of the listing (empty if not offered): a receiver whose vector equals
    /// `vs` after applying it should have the same checksum. `again`: this
    /// listing answers a full reconcile that ended with equal vectors and
    /// different checksums because the answering side lacked versions (the
    /// sender drops them too); informational.
    FullEnd {
        vs: VClock,
        hs: VClock,
        chunks: u32,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        digest: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        again: bool,
    },
    /// Versions a full reconcile still needs (`Replica::full_wants`).
    FullWant { dots: Vec<Dot> },
    /// Their payloads (`Replica::fetch`); `last` closes the answer.
    FullData { records: Vec<Record>, last: bool },
    /// The sender no longer has some wanted versions: start the full
    /// reconcile again.
    FullGone { dots: Vec<Dot> },
    /// Send this blob from `offset`. `user`: the user opened it:
    /// such originals may cross the tunnel whatever their size.
    BlobWant {
        id: String,
        kind: BlobKind,
        offset: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        user: bool,
    },
    /// Answer to `BlobWant`: the bytes `offset..total` follow as transport
    /// blob chunks of stream `stream` (each chunk carries its offset).
    BlobStart { id: String, kind: BlobKind, stream: u32, offset: u64, total: u64 },
    /// Answer to `BlobWant` (or the end of a started stream): not sent.
    /// `reason`: "missing" (not here), "tunnel" (ask again on a
    /// direct path), "busy" (too many requests; ask again later).
    BlobNone { id: String, kind: BlobKind, reason: String },
    /// Send only the sealed bytes `offset..offset+len` of this blob, ahead of
    /// any whole-file stream and without touching one (`len` ≤ 2 MiB; direct
    /// paths only; to a peer whose `hello` said `range`). Answered like
    /// `BlobWant`: `BlobStart` (a stream id from 2^31 up, `offset` as asked,
    /// `total` of the whole file) and chunks, or `BlobRangeNone`.
    BlobRange { id: String, kind: BlobKind, offset: u64, len: u64 },
    /// Answer to `BlobRange` (or the end of a started range stream): not
    /// sent. `reason`: "missing", "tunnel" (the path is not direct), "busy",
    /// "range" (an empty, too long or out-of-file range).
    BlobRangeNone { id: String, kind: BlobKind, offset: u64, reason: String },
    /// "These originals are only on me" (sent to archive peers): an archive
    /// answers `BlobHave` for those it holds and fetches the others (§6).
    BlobOffer { ids: Vec<String> },
    /// "Which archives acknowledged these originals, as far as you know?"
    /// (to a peer that is not an archive and said `heard` in its hello; at
    /// most [`WHO_HAS_IDS`] ids; docs/PROTOCOL.md §12.1). An archive is
    /// offered them with `BlobOffer` instead. Answered with `HeldBy`.
    WhoHas {
        #[serde(default)]
        ids: Vec<String>,
    },
    /// Answer to `WhoHas`: the verified archive acknowledgements the sender
    /// knows of (its own and the ones it heard) for the asked ids, and the
    /// vector of the archives as it knows it, in its key epoch `epoch`. The
    /// receiver uses them to show "only on this device" and never to drop a
    /// file (`Machine::may_evict` reads only what an archive told it itself).
    HeldBy {
        #[serde(default)]
        acks: Vec<HeldAck>,
        #[serde(default)]
        v: VClock,
        #[serde(default, skip_serializing_if = "is_genesis")]
        epoch: EpochId,
    },
    BlobData { id: String, kind: BlobKind, offset: u64, total: u64, data: Vec<u8> },
    /// "I have it on disk". `verified`: the copy here opened with the item's
    /// file key (AES-GCM over the whole file). Only a verified `BlobHave` of
    /// an original from an archive lets a cache device drop its copy (§6); an
    /// unverified one (the item is in a locked folder this device has not
    /// opened, or its record is not here yet) only says where the file is.
    BlobHave {
        id: String,
        kind: BlobKind,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        verified: bool,
        /// With `verified`: the identity (`file_key_id`) of the file key the
        /// copy opened with (VERIFY_FINDINGS A11). A cache drops its copy only
        /// when its own record names the same key. Empty from older peers: such
        /// an acknowledgement lets nothing be dropped.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        fk: String,
    },
    /// Please fetch this web address and add it as item `id` (§7).
    FetchUrl { req: u64, url: String, id: String },
    FetchUrlDone {
        req: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// Most ids in one `WhoHas`.
pub const WHO_HAS_IDS: usize = 2000;

/// One archive acknowledgement carried by `HeldBy`: item `id`'s original
/// opened with the file key `fk` on `who` (`m:<member>` or `d:<device>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldAck {
    pub id: String,
    pub who: String,
    pub fk: String,
}

fn is_genesis(e: &EpochId) -> bool {
    e.n == 0 && e.id.is_empty()
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// Length of `v` as compact JSON, without building the string.
fn json_len<T: serde::Serialize>(v: &T) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut c = Count(0);
    let _ = serde_json::to_writer(&mut c, v);
    c.0
}

/// Split a delta into messages of roughly `max_bytes` of records each,
/// ending with `DeltaEnd`. An empty delta is a single `DeltaEnd`.
pub fn delta_messages(d: &Delta, max_bytes: usize) -> Vec<Msg> {
    delta_messages_owned(d.clone(), max_bytes)
}

/// [`delta_messages`] taking the delta by value: its records move into the
/// messages instead of being copied (a first sync holds one copy less).
pub fn delta_messages_owned(d: Delta, max_bytes: usize) -> Vec<Msg> {
    let Delta { for_v, vs, records } = d;
    let mut out = vec![];
    let mut cur = vec![];
    let mut size = 0;
    for r in records {
        let n = json_len(&r);
        if !cur.is_empty() && size + n > max_bytes {
            out.push(Msg::Delta { seq: out.len() as u32, records: std::mem::take(&mut cur) });
            size = 0;
        }
        size += n;
        cur.push(r);
    }
    if !cur.is_empty() {
        out.push(Msg::Delta { seq: out.len() as u32, records: cur });
    }
    let chunks = out.len() as u32;
    out.push(Msg::DeltaEnd { for_v, vs, chunks });
    out
}

/// Split a listing the same way.
pub fn listing_messages(l: &Listing, max_bytes: usize) -> Vec<Msg> {
    listing_messages_owned(l.clone(), max_bytes)
}

/// [`listing_messages`] taking the listing by value.
pub fn listing_messages_owned(l: Listing, max_bytes: usize) -> Vec<Msg> {
    let Listing { vs, hs, entries } = l;
    let mut out = vec![];
    let mut cur = vec![];
    let mut size = 0;
    for e in entries {
        let n = json_len(&e);
        if !cur.is_empty() && size + n > max_bytes {
            out.push(Msg::Full { seq: out.len() as u32, entries: std::mem::take(&mut cur) });
            size = 0;
        }
        size += n;
        cur.push(e);
    }
    if !cur.is_empty() {
        out.push(Msg::Full { seq: out.len() as u32, entries: cur });
    }
    let chunks = out.len() as u32;
    out.push(Msg::FullEnd { vs, hs, chunks, digest: String::new(), again: false });
    out
}

/// Most a delta or listing being assembled may hold (record JSON, about):
/// beyond it the transfer is dropped instead of growing without bound (a
/// broken or hostile peer could send pieces forever). A whole first sync of
/// 50,000 items is about 25 MB.
pub const MAX_ASSEMBLED: usize = 1 << 30;

/// Collects pieces (staging, §2.3-1) and yields the whole delta or listing
/// only when every piece arrived. Anything else is an incomplete transfer to
/// be thrown away.
#[derive(Clone, Debug, Default)]
pub struct Assembler {
    records: Vec<(u32, Vec<Record>)>,
    entries: Vec<(u32, Vec<ListEntry>)>,
    /// Bytes held (approximate JSON size).
    bytes: usize,
    /// The current transfer outgrew `MAX_ASSEMBLED`: its pieces are dropped
    /// until its end.
    over: bool,
    limit: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Assembled {
    /// Not finished yet.
    Pending,
    Delta(Delta),
    Listing(Listing),
    /// Pieces were missing or repeated; it must start over.
    Broken,
    /// The transfer outgrew `MAX_ASSEMBLED` (VERIFY_FINDINGS D3): sending it
    /// again would end the same way, so the receiver stops instead.
    TooLarge,
}

fn dot_len(d: &Dot) -> usize {
    d.dev.len() + 24
}
fn record_len(r: &Record) -> usize {
    r.id.len() + r.kind.len() + 32 + r.vers.iter().map(|x| dot_len(&x.dot) + x.v.len() + x.k.as_ref().map_or(0, |k| k.len() + 8) + 16).sum::<usize>() + r.tombs.iter().map(dot_len).sum::<usize>()
}
fn entry_len(e: &ListEntry) -> usize {
    e.id.len() + e.kind.len() + 32 + e.vers.iter().chain(e.tombs.iter()).map(dot_len).sum::<usize>()
}

impl Assembler {
    pub fn new() -> Assembler {
        Assembler::default()
    }
    /// Tests: a smaller size limit.
    pub fn with_limit(limit: usize) -> Assembler {
        Assembler { limit, ..Assembler::default() }
    }
    fn add(&mut self, n: usize) -> bool {
        self.bytes = self.bytes.saturating_add(n);
        let limit = if self.limit == 0 { MAX_ASSEMBLED } else { self.limit };
        if self.bytes > limit {
            self.records = vec![];
            self.entries = vec![];
            self.bytes = 0;
            self.over = true;
        }
        self.over
    }
    /// Bytes held for transfers not complete yet (approximate JSON size).
    pub fn held_bytes(&self) -> usize {
        self.bytes
    }
    /// Feed one message; non-delta / non-listing messages are ignored.
    pub fn push(&mut self, m: Msg) -> Assembled {
        match m {
            Msg::Delta { seq, records } => {
                if self.over {
                    return Assembled::Pending;
                }
                if self.add(records.iter().map(record_len).sum()) {
                    return Assembled::TooLarge;
                }
                self.records.push((seq, records));
                Assembled::Pending
            }
            Msg::Full { seq, entries } => {
                if self.over {
                    return Assembled::Pending;
                }
                if self.add(entries.iter().map(entry_len).sum()) {
                    return Assembled::TooLarge;
                }
                self.entries.push((seq, entries));
                Assembled::Pending
            }
            Msg::DeltaEnd { for_v, vs, chunks } => {
                let parts = std::mem::take(&mut self.records);
                self.bytes = self.entries.iter().flat_map(|p| p.1.iter()).map(entry_len).sum();
                if std::mem::take(&mut self.over) {
                    return Assembled::Pending; // reported when it overflowed
                }
                match complete(parts, chunks) {
                    Some(records) => Assembled::Delta(Delta { for_v, vs, records }),
                    None => Assembled::Broken,
                }
            }
            Msg::FullEnd { vs, hs, chunks, .. } => {
                let parts = std::mem::take(&mut self.entries);
                self.bytes = self.records.iter().flat_map(|p| p.1.iter()).map(record_len).sum();
                if std::mem::take(&mut self.over) {
                    return Assembled::Pending;
                }
                match complete(parts, chunks) {
                    Some(entries) => Assembled::Listing(Listing { vs, hs, entries }),
                    None => Assembled::Broken,
                }
            }
            _ => Assembled::Pending,
        }
    }
}

fn complete<T>(mut parts: Vec<(u32, Vec<T>)>, chunks: u32) -> Option<Vec<T>> {
    parts.sort_by_key(|p| p.0);
    if parts.len() != chunks as usize || parts.iter().enumerate().any(|(i, p)| p.0 != i as u32) {
        return None;
    }
    Some(parts.into_iter().flat_map(|p| p.1).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Replica;

    #[test]
    fn delta_chunks_roundtrip_and_loss_is_detected() {
        let mut a = Replica::new("L", "a");
        for i in 0..50 {
            a.put(&format!("id{i}"), "i", &"x".repeat(100), None).unwrap();
        }
        let d = a.delta_for(&VClock::new()).unwrap();
        let msgs = delta_messages(&d, 1000);
        assert!(msgs.len() > 3);
        let mut asm = Assembler::new();
        let mut got = None;
        for m in msgs.clone() {
            let json = serde_json::to_string(&m).unwrap();
            let back: Msg = serde_json::from_str(&json).unwrap();
            if let Assembled::Delta(x) = asm.push(back) {
                got = Some(x);
            }
        }
        assert_eq!(got.unwrap(), d);
        let mut asm = Assembler::new();
        let mut last = Assembled::Pending;
        for (i, m) in msgs.into_iter().enumerate() {
            if i != 1 {
                last = asm.push(m);
            }
        }
        assert_eq!(last, Assembled::Broken);
        let w = Msg::BlobWant { id: "x".into(), kind: BlobKind::Original, offset: 5, user: false };
        assert_eq!(serde_json::to_string(&w).unwrap(), r#"{"t":"blob_want","id":"x","kind":"original","offset":5}"#);
        assert_eq!(serde_json::from_str::<Msg>(r#"{"t":"blob_want","id":"x","kind":"original","offset":5}"#).unwrap(), w);
        let end = serde_json::to_string(&Msg::DeltaEnd { for_v: VClock::new(), vs: VClock::new(), chunks: 0 }).unwrap();
        assert!(end.starts_with("{\"t\":\"delta_end\",\"for\":{}"));
        let l = a.listing().unwrap();
        let mut asm = Assembler::new();
        let mut got = None;
        for m in listing_messages(&l, 500) {
            if let Assembled::Listing(x) = asm.push(m) {
                got = Some(x);
            }
        }
        assert_eq!(got.unwrap(), l);
    }

    #[test]
    fn oversized_transfers_are_dropped_and_new_fields_default() {
        let mut a = Replica::new("L", "a");
        for i in 0..40 {
            a.put(&format!("id{i}"), "i", &"x".repeat(200), None).unwrap();
        }
        let d = a.delta_for(&VClock::new()).unwrap();
        let msgs = delta_messages(&d, 1000);
        // Far beyond the limit: Broken once, the rest of that transfer ignored,
        // then the next transfer assembles normally.
        let mut asm = Assembler::with_limit(3000);
        let out: Vec<Assembled> = msgs.iter().cloned().map(|m| asm.push(m)).collect();
        assert_eq!(out.iter().filter(|x| **x == Assembled::TooLarge).count(), 1);
        assert!(!out.iter().any(|x| matches!(x, Assembled::Delta(_))));
        let mut asm2 = Assembler::with_limit(1 << 20);
        let got = msgs.into_iter().map(|m| asm2.push(m)).last().unwrap();
        assert_eq!(got, Assembled::Delta(d));
        // Older peers: no digest / again / verified.
        let e: Msg = serde_json::from_str(r#"{"t":"full_end","vs":{},"hs":{},"chunks":0}"#).unwrap();
        assert_eq!(e, Msg::FullEnd { vs: VClock::new(), hs: VClock::new(), chunks: 0, digest: String::new(), again: false });
        let h: Msg = serde_json::from_str(r#"{"t":"blob_have","id":"x","kind":"original"}"#).unwrap();
        assert_eq!(h, Msg::BlobHave { id: "x".into(), kind: BlobKind::Original, verified: false, fk: String::new() });
        let v = serde_json::to_string(&Msg::BlobHave { id: "x".into(), kind: BlobKind::Original, verified: true, fk: String::new() }).unwrap();
        assert_eq!(v, r#"{"t":"blob_have","id":"x","kind":"original","verified":true}"#);
        let v = serde_json::to_string(&Msg::BlobHave { id: "x".into(), kind: BlobKind::Original, verified: true, fk: "ab12".into() }).unwrap();
        assert_eq!(v, r#"{"t":"blob_have","id":"x","kind":"original","verified":true,"fk":"ab12"}"#);
        // Older peers: no `heard`; the new messages round-trip.
        let h: Msg = serde_json::from_str(r#"{"t":"hello","lib":"L","device":"a","v":{},"h":{},"digest":"","role":"cache"}"#).unwrap();
        assert!(matches!(h, Msg::Hello { heard: false, range: false, .. }));
        let q = Msg::WhoHas { ids: vec!["x".into()] };
        assert_eq!(serde_json::to_string(&q).unwrap(), r#"{"t":"who_has","ids":["x"]}"#);
        let a = Msg::HeldBy { acks: vec![HeldAck { id: "x".into(), who: "m:ab".into(), fk: "k1".into() }], v: VClock::new(), epoch: EpochId::default() };
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"t":"held_by","acks":[{"id":"x","who":"m:ab","fk":"k1"}],"v":{}}"#);
        assert_eq!(serde_json::from_str::<Msg>(&serde_json::to_string(&a).unwrap()).unwrap(), a);
        // Acks: `hold` omitted when 0, old acks read as 0.
        let a: Msg = serde_json::from_str(r#"{"t":"ack","v":{},"digest":""}"#).unwrap();
        assert_eq!(a, Msg::Ack { v: VClock::new(), digest: String::new(), hold: 0 });
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"t":"ack","v":{},"digest":""}"#);
    }
}
