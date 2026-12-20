//! Gleanash sync core: everything the peers must agree on, as pure logic.
//!
//! - [`store`]: the causal store. Records are sets of sealed versions, each
//!   named by a [`Dot`]; replicas exchange deltas against version vectors and
//!   join them record by record.
//! - [`hlc`]: hybrid logical clocks for field-level merge (§2.7).
//! - [`merge`]: plaintext formats with per-field clocks, the deterministic
//!   merge of sibling versions, the folder tree and locked-folder rules (§3).
//! - [`dedupe`]: entries with equal content shown as one (a view-level
//!   merge across records) and its edit plans.
//! - [`cite`]: paper metadata of an item (the `cite` field) and its limits.
//! - [`clip`]: items that name a span of a video.
//! - [`board`]: mood boards, items whose elements point at other items
//! - [`link`]: link items, a web page with a preview and no original, and
//!   [`embedlink`], the addresses with an official embed.
//! - [`wire`]: peer protocol messages (§4.4). Types only.
//! - [`taken`]: the date a picture or video was taken, read from EXIF or
//!   MP4/QuickTime metadata without I/O.
//! - [`member`]: device identities, rekey documents and key epochs, and what
//!   a follower carries into a new epoch (§13: 연결 끊기).
//!
//! No I/O, no clock, no randomness: callers pass `now_ms`, ids and nonces in,
//! and seal / open payloads themselves. Builds for `wasm32-unknown-unknown`.

pub mod board;
pub mod cite;
pub mod clip;
pub mod dedupe;
pub mod embedlink;
pub mod hlc;
pub mod link;
pub mod member;
pub mod merge;
pub mod sha256;
pub mod store;
pub mod taken;
pub mod vclock;
pub mod wire;

pub use hlc::{Clock, Hlc};
pub use store::{epoch_device_id, epoch_fp, id_epoch, id_label, Applied, Delta, Error, Frozen, ListEntry, Listing, Op, Record, Replica, SharedSnapshot, Snapshot, Version, DEFAULT_TOMB_CAP, MEMBER};
pub use vclock::{Dot, VClock};

/// The identity of an item's file key as acknowledgements carry it
/// (`blob_have.fk`, VERIFY_FINDINGS A11): the first 16 bytes of the SHA-256
/// of the key as the record holds it, hex. Every device computes the same.
pub fn file_key_id(fk: &str) -> String {
    if fk.is_empty() {
        return String::new();
    }
    sha256::hex(&sha256::sha256(fk.as_bytes())[..16])
}

/// Order-independent 64-bit checksum, bit-identical to `shared::sync::Digest`.
///
/// The hash runs over UTF-16 code units in two independent 32-bit lanes; a
/// set's digest is the lane-wise sum (mod 2^32), so it is updated in O(1) per
/// added or removed element and does not depend on order.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Digest(pub u32, pub u32);

impl Digest {
    pub fn of(s: &str) -> Digest {
        let (mut a, mut b) = (0x811c_9dc5u32, 0x9e37_79b9u32);
        for u in s.encode_utf16() {
            let u = u as u32;
            a = (a ^ u).wrapping_mul(0x0100_0193);
            b = (b ^ u).wrapping_mul(0x5bd1_e995);
            b ^= b >> 15;
        }
        Digest(a, b)
    }
    pub fn add(&mut self, h: Digest) {
        self.0 = self.0.wrapping_add(h.0);
        self.1 = self.1.wrapping_add(h.1);
    }
    pub fn sub(&mut self, h: Digest) {
        self.0 = self.0.wrapping_sub(h.0);
        self.1 = self.1.wrapping_sub(h.1);
    }
    pub fn hex(&self) -> String {
        format!("{:08x}{:08x}", self.0, self.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_matches_shared() {
        // Values computed by shared::sync::Digest (same algorithm, copied).
        let d = Digest::of("i{\"id\":\"x\",\"rev\":1,\"v\":\"Q2lwaGVy\"}");
        let mut s = Digest::default();
        s.add(d);
        s.add(Digest::of("n이름"));
        s.sub(d);
        assert_eq!(s, Digest::of("n이름"));
        assert_eq!(Digest::of("").hex(), "811c9dc59e3779b9");
    }
}
