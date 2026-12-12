//! Protocol messages (`gleanash_core::wire::Msg`) read from JSON without
//! serde's internally-tagged enum support: JavaScript already knows the tag
//! (`msg.t`), so each variant is read as a plain struct. Same field names,
//! renames and defaults as `Msg` (checked against it by the tests); unknown
//! fields are ignored, as there.

use crate::{args, fail, Fail};
use gleanash_core::wire::{BlobKind, HeldAck, Msg, Role};
use gleanash_core::member::{AdmitRef, Card, Chain, EpochId, RekeyRef};
use gleanash_core::{Dot, ListEntry, Record, VClock};
use serde::Deserialize;

pub fn msg(t: &str, body: &str) -> Result<Msg, Fail> {
    macro_rules! read {
        ($v:ident { $($f:ident : $ty:ty $(= $attr:meta)?),* $(,)? }) => {{
            #[derive(Deserialize)]
            struct X { $($(#[serde($attr)])? $f: $ty),* }
            let X { $($f),* } = args(body)?;
            Msg::$v { $($f),* }
        }};
    }
    Ok(match t {
        "hello" => read!(Hello { lib: String, device: String, v: VClock, h: VClock, digest: String, role: Role, proto: u32 = default, epoch: EpochId = default, linger: bool = default, chain: Chain = default, range: bool = default, heard: bool = default }),
        "docs" => read!(Docs { cards: Vec<Card> = default, rekeys: Vec<RekeyRef> = default, admits: Vec<AdmitRef> = default }),
        "delta" => read!(Delta { seq: u32, records: Vec<Record> }),
        "delta_end" => read!(DeltaEnd { for_v: VClock = rename = "for", vs: VClock, chunks: u32 }),
        "ack" => read!(Ack { v: VClock, digest: String, hold: u64 = default }),
        "full_req" => Msg::FullReq {},
        "full" => read!(Full { seq: u32, entries: Vec<ListEntry> }),
        "full_end" => read!(FullEnd { vs: VClock, hs: VClock, chunks: u32, digest: String = default, again: bool = default }),
        "full_want" => read!(FullWant { dots: Vec<Dot> }),
        "full_data" => read!(FullData { records: Vec<Record>, last: bool }),
        "full_gone" => read!(FullGone { dots: Vec<Dot> }),
        "blob_want" => read!(BlobWant { id: String, kind: BlobKind, offset: u64, user: bool = default }),
        "blob_start" => read!(BlobStart { id: String, kind: BlobKind, stream: u32, offset: u64, total: u64 }),
        "blob_none" => read!(BlobNone { id: String, kind: BlobKind, reason: String }),
        "blob_range" => read!(BlobRange { id: String, kind: BlobKind, offset: u64, len: u64 }),
        "blob_range_none" => read!(BlobRangeNone { id: String, kind: BlobKind, offset: u64, reason: String }),
        "blob_offer" => read!(BlobOffer { ids: Vec<String> }),
        "who_has" => read!(WhoHas { ids: Vec<String> = default }),
        "held_by" => read!(HeldBy { acks: Vec<HeldAck> = default, v: VClock = default, epoch: EpochId = default }),
        "blob_have" => read!(BlobHave { id: String, kind: BlobKind, verified: bool = default, fk: String = default }),
        "fetch_url" => read!(FetchUrl { req: u64, url: String, id: String }),
        "fetch_url_done" => read!(FetchUrlDone { req: u64, error: Option<String> = default }),
        // blob_data: bytes travel as transport blob chunks; the machine ignores it.
        t => return Err(fail("BadArgs", format!("unknown message type {t}"))),
    })
}
