//! The date a picture or video was taken, from the file's own metadata.
//!
//! A sans-I/O explorer: the caller gives the first bytes of the file (64 KiB)
//! and its total length, then answers [`Step::Need`] with more byte ranges and
//! [`Step::NeedOffset`] with the device's UTC offset at an instant. It reads
//! at most [`MAX_READS`] times (the prefix is the first) and [`MAX_BYTES`]
//! bytes in all, and stops on limits in the container structures, so a
//! damaged or hostile file cannot keep it reading or looping.
//!
//! Sources, first valid one wins:
//! - EXIF (JPEG APP1 `Exif\0\0`, TIFF files themselves, PNG `eXIf`, WebP
//!   `EXIF`, HEIF/AVIF `meta`/`iinf` Exif item through `iloc`):
//!   `0x9003 DateTimeOriginal`, else `0x9004 DateTimeDigitized`; with
//!   `0x9011`/`0x9012 OffsetTime*` and `0x9291`/`0x9292 SubSecTime*`.
//! - QuickTime/MP4: `moov/meta` (mdta keys)
//!   `com.apple.quicktime.creationdate` (ISO 8601 with offset), else
//!   `moov/mvhd` `creation_time` (seconds since 1904, UTC).
//!
//! Not used: IFD0 `0x0132 DateTime`, file system times, GPS, XMP, PDF, CR3.
//!
//! [`Taken::taken`] is the wall clock where it was taken, written as if it
//! were UTC (milliseconds). [`Taken::taken_off`] is the UTC offset in
//! minutes east when known. An `mvhd` `creation_time` is UTC: the caller is
//! asked for the local offset at that instant ([`Step::NeedOffset`]) and the
//! converted wall clock is recorded with that offset.
//!
//! Values thrown away: `0000:00:00 00:00:00`, blank or malformed strings,
//! dates before 1900, dates more than a day after `now_ms`, `mvhd`
//! `creation_time` 0 (and within a day of 1904-01-01) or near 1970-01-01
//! (empty values encoders write).
//!
//! ```
//! use gleanash_core::taken::{Explorer, Step, Taken};
//! # let bytes = [0u8; 16];
//! # let now_ms = 1_767_225_600_000i64;
//! let prefix = &bytes[..bytes.len().min(64 << 10)];
//! let mut ex = Explorer::new(prefix, bytes.len() as u64, now_ms);
//! let mut answer = None;
//! loop {
//!     match ex.step() {
//!         Step::Need { offset, len } => {
//!             let start = offset as usize;
//!             let end = (start + len as usize).min(bytes.len());
//!             ex.feed(&bytes[start..end]);
//!         }
//!         Step::NeedOffset { utc_ms } => {
//!             // The device's UTC offset in minutes east at `utc_ms`, e.g. +09:00 = 540.
//!             let _ = utc_ms;
//!             ex.feed_offset(540);
//!         }
//!         Step::Done(t) => {
//!             answer = t;
//!             break;
//!         }
//!     }
//! }
//! assert_eq!(answer, None);
//! ```

use serde::{Deserialize, Serialize};

/// The first bytes of a file the caller gives up front (and the most a single
/// [`Step::Need`] asks for).
pub const PREFIX: usize = 64 << 10;
/// Version of the reading rules here. A caller that keeps a per-device list
/// of files already read (the desktop archive's checked list) stores this with
/// it and clears the list when it changes: bump it when a source is added or a
/// rule changes, so every file is read again.
pub const RULES_VERSION: u32 = 1;
/// Most reads, including the prefix.
pub const MAX_READS: u32 = 16;
/// Most bytes read in all, including the prefix.
pub const MAX_BYTES: u64 = 1 << 20;

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const EXIF_SIG: &[u8; 6] = b"Exif\0\0";

const MAX_BOXES: usize = 256;
const MAX_JPEG_SEGMENTS: usize = 512;
const MAX_PNG_CHUNKS: usize = 256;
const MAX_WEBP_CHUNKS: usize = 256;
const MAX_IFD_ENTRIES: u64 = 1024;
const MAX_ASCII: u64 = 1024;
const MAX_META_ITEMS: usize = 512;
const MAX_ILOC_ITEMS: u32 = 2048;
const MAX_ILOC_EXTENTS: u16 = 64;

const MS_PER_DAY: i64 = 86_400_000;
const MS_PER_MIN: i64 = 60_000;

/// The date taken, as recorded in the item's file group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taken {
    /// Wall clock where it was taken, written as if it were UTC, in
    /// milliseconds. Actually: `taken - taken_off * 60_000` when the offset is
    /// known.
    pub taken: i64,
    /// UTC offset in minutes east of UTC, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken_off: Option<i16>,
}

/// What the explorer wants next, or the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Read `len` bytes of the file at `offset` and call [`Explorer::feed`].
    Need { offset: u64, len: u32 },
    /// `mvhd`'s UTC time (ms since the Unix epoch) needs the device's UTC
    /// offset in minutes east at that instant: call [`Explorer::feed_offset`].
    NeedOffset { utc_ms: i64 },
    /// Finished: the date taken, or `None` when the file has no usable one.
    Done(Option<Taken>),
}

/// State machine of one file.
#[derive(Clone, Debug)]
pub struct Explorer {
    len: u64,
    now_ms: i64,
    /// Received byte ranges, sorted, non-overlapping and non-adjacent.
    chunks: Vec<(u64, Vec<u8>)>,
    reads: u32,
    bytes_read: u64,
    offset: Option<i16>,
    pending: Option<Step>,
    finished: Option<Option<Taken>>,
    exhausted: bool,
}

impl Explorer {
    /// `prefix`: the first bytes of the file (normally `min(len, PREFIX)`);
    /// `len`: the file's total length; `now_ms`: the caller's clock (the
    /// future check allows one day past it). The prefix counts as the first
    /// read.
    pub fn new(prefix: impl AsRef<[u8]>, len: u64, now_ms: i64) -> Explorer {
        let p = prefix.as_ref();
        let take = p.len().min(len.min(PREFIX as u64) as usize);
        let mut ex = Explorer {
            len,
            now_ms,
            chunks: Vec::new(),
            reads: if len > 0 { 1 } else { 0 },
            bytes_read: take as u64,
            offset: None,
            pending: None,
            finished: None,
            exhausted: false,
        };
        if len == 0 {
            ex.finished = Some(None);
        } else if take > 0 {
            ex.chunks.push((0, p[..take].to_vec()));
        }
        ex
    }

    /// Advance the explorer. After [`Step::Need`], call [`Self::feed`]; after
    /// [`Step::NeedOffset`], call [`Self::feed_offset`]; then call `step`
    /// again. Calling `step` again without answering returns the same step.
    pub fn step(&mut self) -> Step {
        if let Some(p) = self.pending {
            return p;
        }
        if let Some(done) = self.finished {
            return Step::Done(done);
        }
        if self.exhausted {
            self.finished = Some(None);
            return Step::Done(None);
        }
        match parse(self) {
            Ok(Flow::Done(t)) => {
                self.finished = Some(t);
                Step::Done(t)
            }
            Ok(Flow::NeedOffset { utc_ms }) => {
                let s = Step::NeedOffset { utc_ms };
                self.pending = Some(s);
                s
            }
            Err(Req::Need(at)) => self.request(at),
            Err(Req::Fail) => {
                self.finished = Some(None);
                Step::Done(None)
            }
        }
    }

    /// Answer the last [`Step::Need`] with its bytes. A shorter slice than
    /// asked for ends the explorer with "unknown" (the file is truncated).
    pub fn feed(&mut self, bytes: impl AsRef<[u8]>) {
        let Some(p) = self.pending else { return };
        let Step::Need { offset, len } = p else { return };
        self.pending = None;
        let b = bytes.as_ref();
        if b.len() < len as usize {
            self.exhausted = true;
            return;
        }
        self.insert(offset, &b[..len as usize]);
    }

    /// Answer the last [`Step::NeedOffset`] with the local UTC offset in
    /// minutes east of UTC at the asked instant.
    pub fn feed_offset(&mut self, minutes: i16) {
        match self.pending.take() {
            Some(Step::NeedOffset { .. }) => self.offset = Some(minutes),
            Some(other) => self.pending = Some(other),
            None => {}
        }
    }

    fn request(&mut self, at: u64) -> Step {
        if self.reads >= MAX_READS || self.bytes_read >= MAX_BYTES || at >= self.len {
            self.finished = Some(None);
            return Step::Done(None);
        }
        // The missing part starts at the end of a chunk containing `at`.
        let start = self
            .chunks
            .iter()
            .find(|(o, d)| *o <= at && at < *o + d.len() as u64)
            .map_or(at, |(o, d)| *o + d.len() as u64)
            .min(self.len);
        let want = (self.len - start).min(PREFIX as u64).min(MAX_BYTES - self.bytes_read);
        if want == 0 {
            self.finished = Some(None);
            return Step::Done(None);
        }
        let len = want.min(u32::MAX as u64) as u32;
        self.reads += 1;
        self.bytes_read += len as u64;
        let s = Step::Need { offset: start, len };
        self.pending = Some(s);
        s
    }

    fn insert(&mut self, at: u64, data: &[u8]) {
        if at >= self.len || data.is_empty() {
            return;
        }
        let take = data.len().min((self.len - at) as usize);
        if take == 0 {
            return;
        }
        self.chunks.push((at, data[..take].to_vec()));
        self.chunks.sort_by_key(|c| c.0);
        let mut merged: Vec<(u64, Vec<u8>)> = Vec::with_capacity(self.chunks.len());
        for (off, buf) in self.chunks.drain(..) {
            if let Some(last) = merged.last_mut() {
                let last_end = last.0 + last.1.len() as u64;
                if off <= last_end {
                    let buf_end = off + buf.len() as u64;
                    if buf_end > last_end {
                        let skip = (last_end - off) as usize;
                        last.1.extend_from_slice(&buf[skip..]);
                    }
                    continue;
                }
            }
            merged.push((off, buf));
        }
        self.chunks = merged;
    }

    fn slice(&self, at: u64, len: u64) -> Result<&[u8], Req> {
        if len == 0 {
            return Ok(&[]);
        }
        let end = match at.checked_add(len) {
            Some(e) if e <= self.len => e,
            _ => return Err(Req::Fail),
        };
        let mut missing = at;
        for (off, buf) in &self.chunks {
            let cend = off + buf.len() as u64;
            if *off <= at && at < cend {
                if end <= cend {
                    let s = (at - off) as usize;
                    return Ok(&buf[s..s + len as usize]);
                }
                missing = cend;
                break;
            }
            if *off > at {
                break;
            }
        }
        Err(Req::Need(missing))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Req {
    /// More bytes are needed, from this offset.
    Need(u64),
    /// Malformed, truncated or out of budget: the answer is `None`.
    Fail,
}

enum Flow {
    Done(Option<Taken>),
    NeedOffset { utc_ms: i64 },
}

// ---------------------------------------------------------------- dispatch

fn parse(cx: &Explorer) -> Result<Flow, Req> {
    let len = cx.len;
    if len == 0 {
        return Ok(Flow::Done(None));
    }
    let head = cx.slice(0, len.min(12))?;
    if len >= 2 && head[0] == 0xff && head[1] == 0xd8 {
        return parse_jpeg(cx);
    }
    if len >= 8 && head[..8] == PNG_SIG {
        return parse_png(cx);
    }
    if len >= 4 && (&head[..4] == b"II*\0" || &head[..4] == b"MM\0*") {
        return Ok(Flow::Done(parse_tiff(cx, 0, len)?));
    }
    if len >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return parse_webp(cx);
    }
    if len >= 8 && looks_like_iso(&head[4..8]) {
        return parse_iso(cx);
    }
    Ok(Flow::Done(None))
}

fn looks_like_iso(t: &[u8]) -> bool {
    t.len() == 4 && t.iter().all(|&b| (0x20..=0x7e).contains(&b) || b == 0xa9)
}

fn parse_exif_blob(cx: &Explorer, base: u64, size: u64) -> Result<Option<Taken>, Req> {
    if size >= 6 && cx.slice(base, 6)? == EXIF_SIG {
        return parse_tiff(cx, base + 6, size - 6);
    }
    if size >= 4 && (&cx.slice(base, 4)? == b"II*\0" || &cx.slice(base, 4)? == b"MM\0*") {
        return parse_tiff(cx, base, size);
    }
    Ok(None)
}

// ---------------------------------------------------------------- JPEG

fn parse_jpeg(cx: &Explorer) -> Result<Flow, Req> {
    let len = cx.len;
    let mut at = 2u64;
    let mut segs = 0usize;
    while at.checked_add(2).is_some_and(|e| e <= len) {
        segs += 1;
        if segs > MAX_JPEG_SEGMENTS {
            return Ok(Flow::Done(None));
        }
        if cx.slice(at, 1)?[0] != 0xff {
            return Ok(Flow::Done(None));
        }
        let mut p = at + 1;
        loop {
            if p >= len {
                return Ok(Flow::Done(None));
            }
            let marker = cx.slice(p, 1)?[0];
            if marker == 0xff {
                p += 1;
                continue;
            }
            if marker == 0xd9 || marker == 0xda {
                return Ok(Flow::Done(None));
            }
            if marker == 0x01 || (0xd0..=0xd7).contains(&marker) || marker == 0xd8 {
                at = p + 1;
                break;
            }
            if p + 3 > len {
                return Ok(Flow::Done(None));
            }
            let l = u16::from_be_bytes([cx.slice(p + 1, 1)?[0], cx.slice(p + 2, 1)?[0]]) as u64;
            if l < 2 {
                return Ok(Flow::Done(None));
            }
            let data = p + 3;
            let seg_end = p + 1 + l;
            if seg_end > len {
                return Ok(Flow::Done(None));
            }
            if marker == 0xe1 && l >= 2 + 6 && data + 6 <= seg_end {
                if cx.slice(data, 6)? == EXIF_SIG {
                    let payload = data + 6;
                    if let Some(t) = parse_tiff(cx, payload, seg_end - payload)? {
                        return Ok(Flow::Done(Some(t)));
                    }
                }
            }
            at = seg_end;
            break;
        }
    }
    Ok(Flow::Done(None))
}

// ---------------------------------------------------------------- PNG

fn parse_png(cx: &Explorer) -> Result<Flow, Req> {
    let len = cx.len;
    let mut at = 8u64;
    let mut n = 0usize;
    while at.checked_add(8).is_some_and(|e| e <= len) {
        n += 1;
        if n > MAX_PNG_CHUNKS {
            return Ok(Flow::Done(None));
        }
        let h = cx.slice(at, 8)?;
        let clen = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let data = at + 8;
        let end = match data.checked_add(clen).and_then(|e| e.checked_add(4)) {
            Some(e) if e <= len => e,
            _ => return Ok(Flow::Done(None)),
        };
        if &h[4..8] == b"eXIf" {
            if let Some(t) = parse_exif_blob(cx, data, clen)? {
                return Ok(Flow::Done(Some(t)));
            }
        }
        if &h[4..8] == b"IEND" {
            break;
        }
        at = end;
    }
    Ok(Flow::Done(None))
}

// ---------------------------------------------------------------- WebP

fn parse_webp(cx: &Explorer) -> Result<Flow, Req> {
    let len = cx.len;
    let mut at = 12u64;
    let mut n = 0usize;
    while at.checked_add(8).is_some_and(|e| e <= len) {
        n += 1;
        if n > MAX_WEBP_CHUNKS {
            return Ok(Flow::Done(None));
        }
        let h = cx.slice(at, 8)?;
        let size = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as u64;
        let data = at + 8;
        let end = match data.checked_add(size).and_then(|e| e.checked_add(size & 1)) {
            Some(e) if e <= len => e,
            _ => return Ok(Flow::Done(None)),
        };
        if &h[0..4] == b"EXIF" {
            if let Some(t) = parse_exif_blob(cx, data, size)? {
                return Ok(Flow::Done(Some(t)));
            }
        }
        at = end;
    }
    Ok(Flow::Done(None))
}

// ---------------------------------------------------------------- TIFF / EXIF

struct Tiff<'a> {
    cx: &'a Explorer,
    base: u64,
    size: u64,
    le: bool,
}

impl<'a> Tiff<'a> {
    fn bytes(&self, off: u64, len: u64) -> Result<&'a [u8], Req> {
        let end = off.checked_add(len).ok_or(Req::Fail)?;
        if end > self.size {
            return Err(Req::Fail);
        }
        let abs = self.base.checked_add(off).ok_or(Req::Fail)?;
        let cx: &'a Explorer = self.cx;
        cx.slice(abs, len)
    }

    fn u16(&self, off: u64) -> Result<u16, Req> {
        let b = self.bytes(off, 2)?;
        Ok(if self.le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    }

    fn u32(&self, off: u64) -> Result<u32, Req> {
        let b = self.bytes(off, 4)?;
        Ok(if self.le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    }

    fn u16_bytes(&self, b: &[u8]) -> u16 {
        if self.le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    }

    fn u32_at(&self, b: &[u8], i: usize) -> u32 {
        if self.le {
            u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
        } else {
            u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
        }
    }
}

#[derive(Default)]
struct Dates {
    original: Option<Vec<u8>>,
    digitized: Option<Vec<u8>>,
    off_original: Option<Vec<u8>>,
    off_digitized: Option<Vec<u8>>,
    sub_original: Option<Vec<u8>>,
    sub_digitized: Option<Vec<u8>>,
}

impl Dates {
    fn set(&mut self, tag: u16, value: Vec<u8>, overwrite: bool) {
        let slot = match tag {
            0x9003 => &mut self.original,
            0x9004 => &mut self.digitized,
            0x9011 => &mut self.off_original,
            0x9012 => &mut self.off_digitized,
            0x9291 => &mut self.sub_original,
            0x9292 => &mut self.sub_digitized,
            _ => return,
        };
        if overwrite || slot.is_none() {
            *slot = Some(value);
        }
    }
}

fn parse_tiff(cx: &Explorer, base: u64, size: u64) -> Result<Option<Taken>, Req> {
    if size < 8 {
        return Ok(None);
    }
    let h = cx.slice(base, 8)?;
    let le = if &h[..4] == b"II*\0" {
        true
    } else if &h[..4] == b"MM\0*" {
        false
    } else {
        return Ok(None);
    };
    let t = Tiff { cx, base, size, le };
    let ifd0 = t.u32(4)? as u64;
    if ifd0 == 0 {
        return Ok(None);
    }
    let mut dates = Dates::default();
    let exif_ptr = scan_ifd(&t, ifd0, &mut dates, false)?;
    if let Some(ptr) = exif_ptr {
        if ptr != 0 {
            let mut exif_dates = Dates::default();
            scan_ifd(&t, ptr, &mut exif_dates, true)?;
            if let Some(taken) = dates_to_taken(&exif_dates, cx.now_ms) {
                return Ok(Some(taken));
            }
        }
    }
    Ok(dates_to_taken(&dates, cx.now_ms))
}

fn scan_ifd(t: &Tiff, off: u64, dates: &mut Dates, overwrite: bool) -> Result<Option<u64>, Req> {
    let count = t.u16(off)? as u64;
    if count > MAX_IFD_ENTRIES {
        return Err(Req::Fail);
    }
    let entries = off.checked_add(2).ok_or(Req::Fail)?;
    let _end = entries.checked_add(count.checked_mul(12).ok_or(Req::Fail)?).ok_or(Req::Fail)?;
    let mut exif_ptr = None;
    for i in 0..count {
        let e = t.bytes(entries + i * 12, 12)?;
        let tag = t.u16_bytes(&e[0..2]);
        let typ = t.u16_bytes(&e[2..4]);
        let n = t.u32_at(e, 4);
        match tag {
            0x8769 => {
                if (typ == 4 || typ == 13) && n == 1 {
                    exif_ptr = Some(t.u32_at(e, 8) as u64);
                }
            }
            0x9003 | 0x9004 | 0x9011 | 0x9012 | 0x9291 | 0x9292 => match tag_ascii(t, typ, n, &e[8..12]) {
                Ok(Some(s)) => dates.set(tag, s, overwrite),
                Ok(None) => {}
                Err(Req::Need(o)) => return Err(Req::Need(o)),
                Err(Req::Fail) => {}
            },
            _ => {}
        }
    }
    Ok(exif_ptr)
}

fn tag_ascii(t: &Tiff, typ: u16, n: u32, raw: &[u8]) -> Result<Option<Vec<u8>>, Req> {
    if typ != 2 || n == 0 {
        return Ok(None);
    }
    let n = n as u64;
    if n > MAX_ASCII {
        return Ok(None);
    }
    if n <= 4 {
        return Ok(Some(raw[..n as usize].to_vec()));
    }
    let off = t.u32_at(raw, 0) as u64;
    Ok(Some(t.bytes(off, n)?.to_vec()))
}

fn dates_to_taken(d: &Dates, now_ms: i64) -> Option<Taken> {
    let choices = [
        (d.original.as_deref(), d.off_original.as_deref(), d.sub_original.as_deref()),
        (d.digitized.as_deref(), d.off_digitized.as_deref(), d.sub_digitized.as_deref()),
    ];
    for (date, off, sub) in choices {
        let Some(date) = date else { continue };
        let Some(ms) = parse_exif_datetime(date, sub) else { continue };
        if valid_ms(ms, now_ms) {
            return Some(Taken { taken: ms, taken_off: parse_offset_opt(off) });
        }
    }
    None
}

fn parse_exif_datetime(raw: &[u8], sub: Option<&[u8]>) -> Option<i64> {
    let s = cstr_trim(raw);
    if s.len() != 19 {
        return None;
    }
    if s[4] != b':' || s[7] != b':' || s[10] != b' ' || s[13] != b':' || s[16] != b':' {
        return None;
    }
    let y = digits(&s[0..4])?;
    let mo = digits(&s[5..7])?;
    let d = digits(&s[8..10])?;
    let h = digits(&s[11..13])?;
    let mi = digits(&s[14..16])?;
    let sec = digits(&s[17..19])?;
    if !valid_date(y, mo, d, h, mi, sec) {
        return None;
    }
    let ms = fraction_ms(sub.and_then(|r| Some(cstr_trim(r))).filter(|s| !s.is_empty()));
    civil_ms(y, mo, d, h, mi, sec, ms)
}

fn cstr_trim(raw: &[u8]) -> &[u8] {
    let s = raw.split(|&b| b == 0).next().unwrap_or(&[]);
    let mut end = s.len();
    while end > 0 && matches!(s[end - 1], b' ' | b'\t' | b'\r' | b'\n') {
        end -= 1;
    }
    &s[..end]
}

fn digits(b: &[u8]) -> Option<i64> {
    if b.is_empty() {
        return None;
    }
    let mut v = 0i64;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add((c - b'0') as i64)?;
    }
    Some(v)
}

fn valid_date(y: i64, mo: i64, d: i64, h: i64, mi: i64, sec: i64) -> bool {
    (1..=9999).contains(&y)
        && (1..=12).contains(&mo)
        && d >= 1
        && d <= days_in_month(y, mo as u32)
        && (0..=23).contains(&h)
        && (0..=59).contains(&mi)
        && (0..=59).contains(&sec)
}

fn days_in_month(y: i64, m: u32) -> i64 {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Days since 1970-01-01 from a proleptic Gregorian date.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_ms(y: i64, mo: i64, d: i64, h: i64, mi: i64, sec: i64, ms: u32) -> Option<i64> {
    let days = days_from_civil(y, mo as u32, d as u32);
    let secs = days
        .checked_mul(86_400)?
        .checked_add(h.checked_mul(3600)? + mi.checked_mul(60)? + sec)?;
    secs.checked_mul(1000)?.checked_add(ms as i64)
}

fn valid_ms(ms: i64, now_ms: i64) -> bool {
    let min = days_from_civil(1900, 1, 1) * MS_PER_DAY;
    ms >= min && ms <= now_ms.saturating_add(MS_PER_DAY)
}

fn fraction_ms(s: Option<&[u8]>) -> u32 {
    let Some(s) = s else { return 0 };
    if s.is_empty() || s.len() > 12 || !s.iter().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    fraction_from_digits(s)
}

fn fraction_from_digits(s: &[u8]) -> u32 {
    let mut v = 0u32;
    for i in 0..3 {
        v = v * 10 + s.get(i).map_or(0, |b| (b - b'0') as u32);
    }
    v
}

fn parse_offset_opt(raw: Option<&[u8]>) -> Option<i16> {
    let raw = raw?;
    let s = cstr_trim(raw);
    if s.len() < 5 {
        return None;
    }
    let sign: i16 = match s[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = &s[1..];
    let (h, m) = if rest.len() == 5 && rest[2] == b':' {
        (digits(&rest[0..2])?, digits(&rest[3..5])?)
    } else if rest.len() == 4 {
        (digits(&rest[0..2])?, digits(&rest[2..4])?)
    } else {
        return None;
    };
    if h > 23 || m > 59 {
        return None;
    }
    Some(sign * (h as i16 * 60 + m as i16))
}

// ---------------------------------------------------------------- ISO BMFF (HEIF, MP4/MOV)

#[derive(Clone, Copy)]
struct BoxHead {
    at: u64,
    size: u64,
    head: u64,
    ty: [u8; 4],
}

fn read_box(cx: &Explorer, at: u64, limit: u64) -> Result<Option<BoxHead>, Req> {
    if at.checked_add(8).is_none_or(|e| e > limit) {
        return Ok(None);
    }
    let h = cx.slice(at, 8)?;
    let size32 = u32::from_be_bytes([h[0], h[1], h[2], h[3]]);
    let mut ty = [0u8; 4];
    ty.copy_from_slice(&h[4..8]);
    let (mut size, mut head) = (size32 as u64, 8u64);
    if size32 == 1 {
        if at.checked_add(16).is_none_or(|e| e > limit) {
            return Err(Req::Fail);
        }
        let e = cx.slice(at + 8, 8)?;
        size = u64::from_be_bytes([e[0], e[1], e[2], e[3], e[4], e[5], e[6], e[7]]);
        head = 16;
    } else if size32 == 0 {
        size = limit - at;
    }
    if size < head {
        return Err(Req::Fail);
    }
    let end = at.checked_add(size).ok_or(Req::Fail)?;
    if end > limit {
        return Err(Req::Fail);
    }
    Ok(Some(BoxHead { at, size, head, ty }))
}

fn parse_iso(cx: &Explorer) -> Result<Flow, Req> {
    let len = cx.len;
    let mut at = 0u64;
    let mut n = 0usize;
    while at.checked_add(8).is_some_and(|e| e <= len) {
        n += 1;
        if n > MAX_BOXES {
            return Ok(Flow::Done(None));
        }
        let Some(b) = read_box(cx, at, len)? else {
            return Ok(Flow::Done(None));
        };
        if &b.ty == b"moov" {
            return parse_moov(cx, b);
        }
        if &b.ty == b"meta" {
            return parse_heif(cx, b);
        }
        at = at.checked_add(b.size).ok_or(Req::Fail)?;
    }
    Ok(Flow::Done(None))
}

fn meta_children_start(cx: &Explorer, meta: &BoxHead) -> Result<u64, Req> {
    let content = meta.at + meta.head;
    let end = meta.at + meta.size;
    if content.checked_add(8).is_none_or(|e| e > end) {
        return Err(Req::Fail);
    }
    let h = cx.slice(content, 8)?;
    // A FullBox starts with 4 bytes version/flags (so bytes 4..8 are the
    // first child's size, not a 4CC); some QuickTime writers leave them out.
    let full = !is_4cc(&h[4..8]);
    Ok(if full { content + 4 } else { content })
}

fn is_4cc(b: &[u8]) -> bool {
    b.len() == 4 && b.iter().all(|&x| (0x20..=0x7e).contains(&x) || x == 0xa9)
}

// ---------------------------------------------------------------- MP4 / QuickTime

fn parse_moov(cx: &Explorer, moov: BoxHead) -> Result<Flow, Req> {
    let end = moov.at + moov.size;
    let mut at = moov.at + moov.head;
    let mut n = 0usize;
    let mut mvhd: Option<BoxHead> = None;
    while at.checked_add(8).is_some_and(|e| e <= end) {
        n += 1;
        if n > MAX_BOXES {
            return Ok(Flow::Done(None));
        }
        let Some(b) = read_box(cx, at, end)? else { break };
        if &b.ty == b"meta" {
            match parse_meta_creationdate(cx, &b) {
                Ok(Some(t)) => return Ok(Flow::Done(Some(t))),
                Ok(None) => {}
                Err(Req::Need(o)) => return Err(Req::Need(o)),
                Err(Req::Fail) => {}
            }
        }
        if &b.ty == b"mvhd" {
            mvhd = Some(b);
        }
        at = at.checked_add(b.size).ok_or(Req::Fail)?;
    }
    let Some(m) = mvhd else {
        return Ok(Flow::Done(None));
    };
    let Some(secs) = mvhd_time(cx, &m)? else {
        return Ok(Flow::Done(None));
    };
    mvhd_flow(cx, secs)
}

fn parse_meta_creationdate(cx: &Explorer, meta: &BoxHead) -> Result<Option<Taken>, Req> {
    let end = meta.at + meta.size;
    let start = meta_children_start(cx, meta)?;
    let (mut keys, mut ilst, mut hdlr) = (None, None, None);
    let mut at = start;
    let mut n = 0usize;
    while at.checked_add(8).is_some_and(|e| e <= end) {
        n += 1;
        if n > MAX_BOXES {
            return Ok(None);
        }
        let Some(b) = read_box(cx, at, end)? else { break };
        match &b.ty {
            b"keys" => keys = Some(b),
            b"ilst" => ilst = Some(b),
            b"hdlr" => hdlr = Some(b),
            _ => {}
        }
        at = at.checked_add(b.size).ok_or(Req::Fail)?;
    }
    let (Some(keys), Some(ilst)) = (keys, ilst) else {
        return Ok(None);
    };
    if let Some(h) = hdlr {
        let content = h.at + h.head;
        let hend = h.at + h.size;
        if content.checked_add(12).is_some_and(|e| e <= hend) {
            if cx.slice(content + 8, 4)? != b"mdta" {
                return Ok(None);
            }
        }
    }
    let kcontent = keys.at + keys.head;
    let kend = keys.at + keys.size;
    if kcontent.checked_add(8).is_none_or(|e| e > kend) {
        return Ok(None);
    }
    let kc = cx.slice(kcontent, 8)?;
    let count = u32::from_be_bytes([kc[4], kc[5], kc[6], kc[7]]) as u64;
    if count > MAX_META_ITEMS as u64 {
        return Ok(None);
    }
    let mut want: Option<u32> = None;
    let mut p = kcontent + 8;
    for i in 1..=count {
        if p.checked_add(8).is_none_or(|e| e > kend) {
            return Ok(None);
        }
        let hs = cx.slice(p, 8)?;
        let sz = u32::from_be_bytes([hs[0], hs[1], hs[2], hs[3]]) as u64;
        if sz < 8 {
            return Ok(None);
        }
        let pend = p.checked_add(sz).ok_or(Req::Fail)?;
        if pend > kend {
            return Ok(None);
        }
        if sz > 8 {
            let name = cstr_trim(cx.slice(p + 8, sz - 8)?);
            if name == b"com.apple.quicktime.creationdate" {
                want = Some(i as u32);
            }
        }
        p = pend;
    }
    let Some(want) = want else {
        return Ok(None);
    };
    let lcontent = ilst.at + ilst.head;
    let lend = ilst.at + ilst.size;
    let mut at = lcontent;
    let mut n = 0usize;
    while at.checked_add(8).is_some_and(|e| e <= lend) {
        n += 1;
        if n > MAX_META_ITEMS {
            return Ok(None);
        }
        let Some(item) = read_box(cx, at, lend)? else { break };
        if u32::from_be_bytes(item.ty) == want {
            let istart = item.at + item.head;
            let iend = item.at + item.size;
            let mut q = istart;
            let mut m = 0usize;
            while q.checked_add(8).is_some_and(|e| e <= iend) {
                m += 1;
                if m > MAX_BOXES {
                    return Ok(None);
                }
                let Some(db) = read_box(cx, q, iend)? else { break };
                if &db.ty == b"data" && db.size >= db.head + 8 {
                    let len = db.size - db.head - 8;
                    if len <= 512 {
                        let bytes = cx.slice(db.at + db.head + 8, len)?;
                        if let Some(t) = parse_iso_creationdate(bytes, cx.now_ms) {
                            return Ok(Some(t));
                        }
                    }
                }
                q = q.checked_add(db.size).ok_or(Req::Fail)?;
            }
        }
        at = at.checked_add(item.size).ok_or(Req::Fail)?;
    }
    Ok(None)
}

fn parse_iso_creationdate(raw: &[u8], now_ms: i64) -> Option<Taken> {
    let s = cstr_trim(raw);
    if s.len() < 19 {
        return None;
    }
    if s[4] != b'-' || s[7] != b'-' || s[10] != b'T' || s[13] != b':' || s[16] != b':' {
        return None;
    }
    let y = digits(&s[0..4])?;
    let mo = digits(&s[5..7])?;
    let d = digits(&s[8..10])?;
    let h = digits(&s[11..13])?;
    let mi = digits(&s[14..16])?;
    let sec = digits(&s[17..19])?;
    if !valid_date(y, mo, d, h, mi, sec) {
        return None;
    }
    let mut i = 19usize;
    let mut ms = 0u32;
    if i < s.len() && (s[i] == b'.' || s[i] == b',') {
        i += 1;
        let start = i;
        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
        }
        if i == start || i - start > 9 {
            return None;
        }
        ms = fraction_from_digits(&s[start..i]);
    }
    let mut off = None;
    if i < s.len() {
        match s[i] {
            b'Z' | b'z' => {
                off = Some(0);
                i += 1;
            }
            b'+' | b'-' => {
                let sign: i16 = if s[i] == b'-' { -1 } else { 1 };
                let rest = &s[i + 1..];
                let (hh, mm) = if rest.len() == 5 && rest[2] == b':' {
                    (digits(&rest[0..2])?, digits(&rest[3..5])?)
                } else if rest.len() == 4 {
                    (digits(&rest[0..2])?, digits(&rest[2..4])?)
                } else {
                    return None;
                };
                if hh > 23 || mm > 59 {
                    return None;
                }
                off = Some(sign * (hh as i16 * 60 + mm as i16));
                i = s.len();
            }
            _ => return None,
        }
    }
    if i != s.len() {
        return None;
    }
    let ms_abs = civil_ms(y, mo, d, h, mi, sec, ms)?;
    if !valid_ms(ms_abs, now_ms) {
        return None;
    }
    Some(Taken { taken: ms_abs, taken_off: off })
}

fn mvhd_time(cx: &Explorer, b: &BoxHead) -> Result<Option<u64>, Req> {
    let content = b.at + b.head;
    let end = b.at + b.size;
    if content.checked_add(4).is_none_or(|e| e > end) {
        return Ok(None);
    }
    let vf = cx.slice(content, 4)?;
    match vf[0] {
        0 => {
            if content.checked_add(8).is_none_or(|e| e > end) {
                return Ok(None);
            }
            let t = cx.slice(content + 4, 4)?;
            Ok(Some(u32::from_be_bytes([t[0], t[1], t[2], t[3]]) as u64))
        }
        1 => {
            if content.checked_add(12).is_none_or(|e| e > end) {
                return Ok(None);
            }
            let t = cx.slice(content + 4, 8)?;
            Ok(Some(u64::from_be_bytes([t[0], t[1], t[2], t[3], t[4], t[5], t[6], t[7]])))
        }
        _ => Ok(None),
    }
}

/// Seconds from 1904-01-01 UTC to the Unix epoch.
const SECS_1904_TO_UNIX: i64 = 2_082_844_800;

fn mvhd_flow(cx: &Explorer, secs: u64) -> Result<Flow, Req> {
    // 0 (1904-01-01) and the first day after it are empty values; so is the
    // 1904-based spelling of the Unix epoch (and its neighbourhood).
    if secs < 86_400 {
        return Ok(Flow::Done(None));
    }
    let Ok(s) = i64::try_from(secs) else {
        return Ok(Flow::Done(None));
    };
    if (s - SECS_1904_TO_UNIX).abs() <= 86_400 {
        return Ok(Flow::Done(None));
    }
    let Some(utc_ms) = (s - SECS_1904_TO_UNIX).checked_mul(1000) else {
        return Ok(Flow::Done(None));
    };
    match cx.offset {
        None => Ok(Flow::NeedOffset { utc_ms }),
        Some(off) => {
            let Some(taken) = utc_ms.checked_add(off as i64 * MS_PER_MIN) else {
                return Ok(Flow::Done(None));
            };
            if !valid_ms(taken, cx.now_ms) {
                return Ok(Flow::Done(None));
            }
            Ok(Flow::Done(Some(Taken { taken, taken_off: Some(off) })))
        }
    }
}

// ---------------------------------------------------------------- HEIF / AVIF

fn parse_heif(cx: &Explorer, meta: BoxHead) -> Result<Flow, Req> {
    let end = meta.at + meta.size;
    let start = meta_children_start(cx, &meta)?;
    let (mut iinf, mut iloc, mut idat) = (None, None, None);
    let mut at = start;
    let mut n = 0usize;
    while at.checked_add(8).is_some_and(|e| e <= end) {
        n += 1;
        if n > MAX_BOXES {
            return Ok(Flow::Done(None));
        }
        let Some(b) = read_box(cx, at, end)? else { break };
        match &b.ty {
            b"iinf" => iinf = Some(b),
            b"iloc" => iloc = Some(b),
            b"idat" => idat = Some(b),
            _ => {}
        }
        at = at.checked_add(b.size).ok_or(Req::Fail)?;
    }
    let (Some(iinf), Some(iloc)) = (iinf, iloc) else {
        return Ok(Flow::Done(None));
    };
    let ids = match parse_iinf(cx, &iinf) {
        Ok(ids) => ids,
        Err(Req::Need(o)) => return Err(Req::Need(o)),
        Err(Req::Fail) => return Ok(Flow::Done(None)),
    };
    if ids.is_empty() {
        return Ok(Flow::Done(None));
    }
    let idat_start = idat.map(|b| b.at + b.head);
    let loc = match parse_iloc(cx, &iloc, &ids, idat_start) {
        Ok(loc) => loc,
        Err(Req::Need(o)) => return Err(Req::Need(o)),
        Err(Req::Fail) => return Ok(Flow::Done(None)),
    };
    let Some(loc) = loc else {
        return Ok(Flow::Done(None));
    };
    if loc.len < 4 {
        return Ok(Flow::Done(None));
    }
    let ob = cx.slice(loc.start, 4)?;
    let exif_off = u32::from_be_bytes([ob[0], ob[1], ob[2], ob[3]]) as u64;
    // ISO/IEC 23008-12 Annex A: the offset is from the byte after this 4-byte field.
    let tiff_rel = 4u64.checked_add(exif_off).ok_or(Req::Fail)?;
    if tiff_rel >= loc.len {
        return Ok(Flow::Done(None));
    }
    let tiff_base = loc.start.checked_add(tiff_rel).ok_or(Req::Fail)?;
    match parse_tiff(cx, tiff_base, loc.len - tiff_rel) {
        Ok(Some(t)) => Ok(Flow::Done(Some(t))),
        Ok(None) => Ok(Flow::Done(None)),
        Err(Req::Need(o)) => Err(Req::Need(o)),
        Err(Req::Fail) => Ok(Flow::Done(None)),
    }
}

fn parse_iinf(cx: &Explorer, b: &BoxHead) -> Result<Vec<u64>, Req> {
    let end = b.at + b.size;
    let content = b.at + b.head;
    if content.checked_add(6).is_none_or(|e| e > end) {
        return Err(Req::Fail);
    }
    let vf = cx.slice(content, 4)?;
    let version = vf[0];
    let mut at = if version == 0 {
        content + 6
    } else {
        if content.checked_add(8).is_none_or(|e| e > end) {
            return Err(Req::Fail);
        }
        content + 8
    };
    let mut ids = Vec::new();
    let mut n = 0usize;
    while at.checked_add(8).is_some_and(|e| e <= end) {
        n += 1;
        if n > MAX_META_ITEMS {
            break;
        }
        let Some(eb) = read_box(cx, at, end)? else { break };
        if &eb.ty == b"infe" {
            let ec = eb.at + eb.head;
            let eend = eb.at + eb.size;
            if ec.checked_add(4).is_some_and(|e| e <= eend) {
                let ev = cx.slice(ec, 4)?;
                match ev[0] {
                    2 if ec.checked_add(12).is_some_and(|e| e <= eend) => {
                        let f = cx.slice(ec + 4, 8)?;
                        if &f[4..8] == b"Exif" {
                            ids.push(u16::from_be_bytes([f[0], f[1]]) as u64);
                        }
                    }
                    3 if ec.checked_add(14).is_some_and(|e| e <= eend) => {
                        let f = cx.slice(ec + 4, 10)?;
                        if &f[6..10] == b"Exif" {
                            ids.push(u32::from_be_bytes([f[0], f[1], f[2], f[3]]) as u64);
                        }
                    }
                    _ => {}
                }
            }
        }
        at = at.checked_add(eb.size).ok_or(Req::Fail)?;
    }
    // (The iinf entry count is not relied on: the walk is bounded by the box and MAX_META_ITEMS.)
    let _ = at;
    Ok(ids)
}

struct ItemLoc {
    start: u64,
    len: u64,
}

fn parse_iloc(cx: &Explorer, b: &BoxHead, ids: &[u64], idat_start: Option<u64>) -> Result<Option<ItemLoc>, Req> {
    let end = b.at + b.size;
    let mut at = b.at + b.head;
    if at.checked_add(4).is_none_or(|e| e > end) {
        return Err(Req::Fail);
    }
    let vf = cx.slice(at, 4)?;
    let version = vf[0];
    if version > 2 {
        return Ok(None);
    }
    at += 4;
    let b1 = be_uint(cx, &mut at, end, 1)? as u8;
    let offset_size = b1 >> 4;
    let length_size = b1 & 0xf;
    let b2 = be_uint(cx, &mut at, end, 1)? as u8;
    let base_offset_size = b2 >> 4;
    let index_size = if version == 1 || version == 2 { b2 & 0xf } else { 0 };
    if offset_size > 8 || length_size > 8 || base_offset_size > 8 || index_size > 8 {
        return Err(Req::Fail);
    }
    let item_count = if version < 2 { be_uint(cx, &mut at, end, 2)? } else { be_uint(cx, &mut at, end, 4)? };
    if item_count > MAX_ILOC_ITEMS as u64 {
        return Ok(None);
    }
    for _ in 0..item_count {
        let id = if version < 2 { be_uint(cx, &mut at, end, 2)? } else { be_uint(cx, &mut at, end, 4)? };
        let method = if version == 1 || version == 2 {
            let x = be_uint(cx, &mut at, end, 2)?;
            (x & 0xf) as u8
        } else {
            0
        };
        let _dref = be_uint(cx, &mut at, end, 2)?;
        let base = be_uint(cx, &mut at, end, base_offset_size)?;
        let ext_count = be_uint(cx, &mut at, end, 2)? as u16;
        if ext_count > MAX_ILOC_EXTENTS {
            return Err(Req::Fail);
        }
        let mut extents = Vec::with_capacity(ext_count as usize);
        for _ in 0..ext_count {
            if (version == 1 || version == 2) && index_size > 0 {
                let _ = be_uint(cx, &mut at, end, index_size)?;
            }
            let off = be_uint(cx, &mut at, end, offset_size)?;
            let len = be_uint(cx, &mut at, end, length_size)?;
            extents.push((off, len));
        }
        if ids.contains(&id) {
            // construction_method 0 = file offset, 1 = idat payload offset.
            let space = match method {
                0 => 0u64,
                1 => match idat_start {
                    Some(s) => s,
                    None => return Ok(None),
                },
                _ => return Ok(None),
            };
            let Some(space_base) = space.checked_add(base) else {
                return Ok(None);
            };
            let Some(loc) = contiguous_extents(space_base, &extents, cx.len)? else {
                return Ok(None);
            };
            return Ok(Some(loc));
        }
    }
    Ok(None)
}

fn contiguous_extents(base: u64, extents: &[(u64, u64)], file_len: u64) -> Result<Option<ItemLoc>, Req> {
    let mut start = None;
    let mut total = 0u64;
    let mut expected = None;
    for &(off, len) in extents {
        let a = base.checked_add(off).ok_or(Req::Fail)?;
        if let Some(prev_end) = expected {
            if a != prev_end {
                return Ok(None);
            }
        } else {
            start = Some(a);
        }
        let e = a.checked_add(len).ok_or(Req::Fail)?;
        expected = Some(e);
        total = total.checked_add(len).ok_or(Req::Fail)?;
    }
    let Some(start) = start else { return Ok(None) };
    if total == 0 {
        return Ok(None);
    }
    if start.checked_add(total).is_none_or(|e| e > file_len) {
        return Ok(None);
    }
    Ok(Some(ItemLoc { start, len: total }))
}

fn be_uint(cx: &Explorer, at: &mut u64, end: u64, bytes: u8) -> Result<u64, Req> {
    if bytes > 8 {
        return Err(Req::Fail);
    }
    let n = bytes as u64;
    let p = *at;
    if p.checked_add(n).is_none_or(|e| e > end) {
        return Err(Req::Fail);
    }
    if n == 0 {
        return Ok(0);
    }
    let b = cx.slice(p, n)?;
    let mut v = 0u64;
    for &x in b {
        v = (v << 8) | x as u64;
    }
    *at = p + n;
    Ok(v)
}
