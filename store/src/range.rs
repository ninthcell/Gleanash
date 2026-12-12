//! Memory-only ranges of an original that is still arriving.
//!
//! A player that asks for bytes beyond the verified front of a partial
//! original (the `moov` box at the end of a video) is answered from sealed
//! ranges fetched ahead with `WantRange` (B'1) and kept **in memory only**,
//! in the [`PartPub`] of the download. Nothing here touches the part file, its
//! length record, resuming, the durability gate or `blob_have`.
//!
//! The bytes are not checked here: they are handed to the segment opener
//! (`PartReader::read_exact_at`), which authenticates every segment before a
//! plaintext byte leaves.
//!
//! A range belongs to a *playback* (the `?c=<tag>` of the viewer's URL; none
//! for a request without one). One playback holds at most [`RANGE_CAP`]
//! bytes (asked for or arrived); its ranges are dropped when the viewer
//! closes ([`Store::release_ranges`]), when the download ends (`retire`) or
//! when its generation changes.

use super::*;

/// Sealed bytes one playback may hold, requested or arrived.
pub const RANGE_CAP: u64 = 32 << 20;

/// A segment less than this many bytes past the verified front is not asked for ahead: the main
/// download is about to bring it (a `moov`-first video read in order never asks; the web does the same).
pub const RANGE_NEAR: u64 = 4 << 20;

/// The most one request asks for (the sync engine's `MAX_RANGE_LEN`).
pub const RANGE_MAX: u64 = 2 << 20;

/// First byte of segment 0 and the size of a segment's tag: the sealed-file
/// geometry (docs/FILE_FORMAT.md §3) the request windows are cut along.
const HEADER_LEN: u64 = 33;
const TAG_LEN: u64 = 16;

/// The window to ask for when the segment with sealed offset `seg_off` is
/// missing: from that segment's start, over as many whole segments of
/// `seg_log` as fit in [`RANGE_MAX`] (at least one), cut at the end of the
/// file (`total` sealed bytes). `None`: a segment is bigger than one request
/// can be, or `seg_off` is not a segment start.
pub fn range_window(total: u64, seg_log: u8, seg_off: u64) -> Option<(u64, u64)> {
    let step = (1u64 << seg_log) + TAG_LEN;
    if seg_off < HEADER_LEN || (seg_off - HEADER_LEN) % step != 0 || seg_off >= total || step > RANGE_MAX {
        return None;
    }
    let len = (RANGE_MAX / step * step).min(total - seg_off);
    Some((seg_off, len))
}

/// Where one asked-for range stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotState {
    /// Asked for; bytes still arriving.
    Fetching,
    /// All of it arrived.
    Done,
    /// The request failed (`RangeFailed`'s reason); what arrived before stays.
    Failed(String),
}

struct Slot {
    tag: Option<String>,
    /// Sealed offset of the first byte, and how many bytes were asked for.
    off: u64,
    want: u64,
    /// Bytes `off..off+data.len()`: in order, no gaps.
    data: Vec<u8>,
    state: SlotState,
    /// A `lost` request was asked again once.
    retried: bool,
}

impl Slot {
    fn covers(&self, tag: Option<&str>, off: u64) -> bool {
        self.tag.as_deref() == tag && off >= self.off && off < self.off + self.want
    }
}

#[derive(Default)]
pub(crate) struct RangeBuf {
    slots: Vec<Slot>,
    /// A request failed in a way that asking again would not help (no direct
    /// path, an old peer, refused...): nothing more is asked until the
    /// ranges are all released.
    off: Option<String>,
    /// Sealed bytes of ranges that arrived, over all time of this download.
    received: u64,
}

/// What asking for a range ([`PartPub::range_claim`]) came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RangeClaim {
    /// Not asked for yet: send `WantRange { offset, len }` (the slot is now
    /// registered, `len` may be shorter than asked).
    Ask { off: u64, len: u64 },
    /// Already asked for or here (or failed and not to be asked again).
    Known,
    /// This playback holds [`RANGE_CAP`] already: wait for the download.
    Capped,
    /// Ranges failed before in a way that asking again does not help.
    Off(String),
}

/// What the buffer holds now (tests, diagnostics).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RangeStats {
    /// Bytes asked for and not released (all playbacks).
    pub asked: u64,
    /// Bytes arrived and held.
    pub held: u64,
    /// Bytes that arrived over the life of this download (duplicates of what
    /// the main download brings again later).
    pub received: u64,
    pub slots: usize,
    pub failed: Option<String>,
}

impl RangeBuf {
    fn used(&self, tag: Option<&str>) -> u64 {
        self.slots.iter().filter(|s| s.tag.as_deref() == tag).map(|s| s.want).sum()
    }
    fn clear(&mut self) {
        self.slots.clear();
        self.off = None;
    }
}

impl PartPub {
    /// The bytes `off..off+len` of this playback's ranges, if they all arrived.
    pub fn range_has(&self, tag: Option<&str>, off: u64, len: u64) -> bool {
        let g = lock(&self.ranges);
        g.slots.iter().any(|s| s.tag.as_deref() == tag && off >= s.off && off + len <= s.off + s.data.len() as u64)
    }

    /// Copy `buf.len()` bytes at `off` out of this playback's ranges; false
    /// (nothing copied) when they have not all arrived.
    pub fn range_read(&self, tag: Option<&str>, buf: &mut [u8], off: u64) -> bool {
        let g = lock(&self.ranges);
        let len = buf.len() as u64;
        match g.slots.iter().find(|s| s.tag.as_deref() == tag && off >= s.off && off + len <= s.off + s.data.len() as u64) {
            Some(s) => {
                let a = (off - s.off) as usize;
                buf.copy_from_slice(&s.data[a..a + buf.len()]);
                true
            }
            None => false,
        }
    }

    /// Ask for `len` sealed bytes from `off` (a segment start; the window of
    /// [`range_window`]) for the playback `tag`. Registers the range: the
    /// caller then sends the request (`Ask`) and the answer arrives through
    /// [`PartPub::range_put`] / [`PartPub::range_failed`]. A range that is
    /// already asked for, here, or failed for good is `Known`; the one at
    /// `off` of a request that was `lost` is asked again once.
    pub fn range_claim(&self, tag: Option<&str>, off: u64, len: u64) -> RangeClaim {
        let mut g = lock(&self.ranges);
        if let Some(i) = g.slots.iter().position(|s| s.covers(tag, off)) {
            let s = &mut g.slots[i];
            if s.state == SlotState::Failed("lost".into()) && !s.retried {
                s.retried = true;
                s.data.clear();
                s.state = SlotState::Fetching;
                return RangeClaim::Ask { off: s.off, len: s.want };
            }
            return RangeClaim::Known;
        }
        if let Some(why) = &g.off {
            return RangeClaim::Off(why.clone());
        }
        // Not over a later range of this playback (it is asked for already).
        let next = g.slots.iter().filter(|s| s.tag.as_deref() == tag && s.off > off).map(|s| s.off).min();
        let len = next.map_or(len, |n| len.min(n - off));
        if len == 0 {
            return RangeClaim::Known;
        }
        if g.used(tag) + len > RANGE_CAP {
            return RangeClaim::Capped;
        }
        g.slots.push(Slot { tag: tag.map(String::from), off, want: len, data: Vec::new(), state: SlotState::Fetching, retried: false });
        RangeClaim::Ask { off, len }
    }

    /// A piece of an asked-for range arrived (`RangeData`): the next bytes of
    /// the range(s) that end at `offset` (two playbacks that asked for the same
    /// range share the one transfer: the engine sends it once). False: no range
    /// waits for it (it was released meanwhile). Wakes whoever waits on this
    /// download.
    pub fn range_put(&self, offset: u64, data: &[u8]) -> bool {
        let took = {
            let mut g = lock(&self.ranges);
            let mut took = 0;
            for s in g.slots.iter_mut().filter(|s| s.state == SlotState::Fetching && s.off + s.data.len() as u64 == offset) {
                let take = data.len().min((s.want - s.data.len() as u64) as usize);
                s.data.extend_from_slice(&data[..take]);
                if s.data.len() as u64 == s.want {
                    s.state = SlotState::Done;
                }
                took = took.max(take);
            }
            g.received += took as u64;
            took
        };
        if took > 0 {
            self.change(|_| true);
        }
        took > 0
    }

    /// The range asked for at `off` will not come (`RangeFailed`). A `lost`
    /// one may be asked again once; any other reason stops asking for ranges
    /// of this download: the player waits for the main download.
    pub fn range_failed(&self, off: u64, reason: &str) {
        {
            let mut g = lock(&self.ranges);
            let mut any = false;
            let mut final_ = false;
            for s in g.slots.iter_mut().filter(|s| s.state == SlotState::Fetching && s.off == off) {
                any = true;
                final_ |= reason != "lost" || s.retried;
                s.state = SlotState::Failed(reason.to_string());
            }
            if !any {
                return;
            }
            if final_ {
                g.off = Some(reason.to_string());
            }
        }
        // A waiting request looks again (and asks again after `lost`).
        self.change(|_| true);
    }

    /// The viewer of these playbacks closed (`None`: every one): their ranges go.
    pub fn range_release(&self, tags: Option<&[String]>) {
        let mut g = lock(&self.ranges);
        match tags {
            None => g.clear(),
            Some(t) => g.slots.retain(|s| !s.tag.as_ref().is_some_and(|x| t.contains(x))),
        }
        if g.slots.is_empty() {
            g.off = None;
        }
    }

    /// A range of playback `tag` did not authenticate (damaged on the way, or
    /// not the file's): its bytes are thrown away and nothing more is asked
    /// until the playback ends (`reason` is what [`RangeStats::failed`] says).
    pub fn range_discard(&self, tag: Option<&str>, reason: &str) {
        let mut g = lock(&self.ranges);
        g.slots.retain(|s| s.tag.as_deref() != tag);
        g.off = Some(reason.to_string());
    }

    /// What is held now.
    pub fn range_stats(&self) -> RangeStats {
        let g = lock(&self.ranges);
        RangeStats {
            asked: g.slots.iter().map(|s| s.want).sum(),
            held: g.slots.iter().map(|s| s.data.len() as u64).sum(),
            received: g.received,
            slots: g.slots.len(),
            failed: g.off.clone(),
        }
    }

    /// The bytes held for `tag`, and the state of its range covering `off` (tests).
    pub fn range_state(&self, tag: Option<&str>, off: u64) -> Option<SlotState> {
        lock(&self.ranges).slots.iter().find(|s| s.covers(tag, off)).map(|s| s.state.clone())
    }

    /// Change the distance of [`RANGE_NEAR`] for this download (tests: 0 asks for everything).
    pub fn set_range_near(&self, bytes: u64) {
        self.near.store(bytes, Ordering::Relaxed);
    }

    /// Is a segment starting at sealed offset `off` far enough past the verified front to be asked for ahead?
    pub fn range_is_far(&self, off: u64) -> bool {
        off >= self.state().readable.saturating_add(self.near.load(Ordering::Relaxed))
    }

    pub(crate) fn range_clear(&self) {
        lock(&self.ranges).clear();
    }
}

impl Store {
    /// The viewer closed: drop the memory ranges of these playbacks (`None`:
    /// all of them) from every download in progress.
    pub fn release_ranges(&self, tags: Option<&[String]>) {
        for p in lock(&self.inner.parts).values() {
            p.range_release(tags);
        }
    }
}
