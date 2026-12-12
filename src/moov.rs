//! The box structure of MP4 / QuickTime files, for two things: hiding the
//! MV-HEVC `lhvC` box from a player ([`scan`], [`mask`]; further down), and
//! where a file keeps its `moov` box: before the media data
//! (the player starts at once while the file arrives)
//! or after it (the player asks for the end first, so playing while it
//! arrives does not help). The A5 diagnostic (§7): `Control::moov_survey` counts
//! the videos of an open library by this and prints counts only.
//!
//! Only the headers of the top-level boxes are read, never the media: the
//! first 64 KiB, then one 16-byte read per box that is skipped (the file
//! reader decrypts the one 64 KiB segment such a read touches). A file is
//! never decrypted whole.

use serde::Serialize;

/// The first window of a file that is read in one piece.
pub const PROBE: u64 = 64 << 10;
/// Most top-level boxes followed before the answer is "unclear" (a real file has a handful).
const MAX_BOXES: usize = 256;

/// What the top-level boxes say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// `moov` comes before the first `mdat` (fast start): playable from the front.
    Front,
    /// `mdat` comes before `moov`: a player needs the end of the file first.
    Back,
    /// Boxes of an MP4 but no `moov` at all (a fragment stream, a broken file).
    NoMoov,
    /// Does not start like an MP4 / QuickTime file (a webm, a renamed file).
    NotMp4,
    /// The box sizes do not add up (a truncated file) or there are too many boxes to follow.
    Unclear,
}

/// Box types a file may start with: `ftyp` for MP4; old QuickTime files start with
/// anything of the others.
const STARTS: [&[u8; 4]; 8] = [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip", b"pnot", b"junk"];

/// Where the walk over the top-level boxes ended.
enum Top {
    /// The `moov` box: where it starts, its size and the length of its header.
    Moov { at: u64, size: u64, head: u64, after_mdat: bool },
    /// There is none to be had: `NotMp4`, `NoMoov` or `Unclear`.
    No(Layout),
    /// No `moov` starts before `upto` (not looked further).
    Beyond,
}

/// Walk the top-level boxes of a file of `len` bytes up to its `moov`, reading
/// no box header at or past `upto`.
fn find_moov<E>(len: u64, upto: u64, read: &mut dyn FnMut(u64, u64) -> Result<Vec<u8>, E>) -> Result<Top, E> {
    if len < 8 {
        return Ok(Top::No(Layout::NotMp4));
    }
    let head = read(0, len.min(PROBE).min(upto.max(16)))?;
    let mut header = |at: u64| -> Result<Vec<u8>, E> {
        let want = (len - at).min(16);
        if at + want <= head.len() as u64 {
            return Ok(head[at as usize..(at + want) as usize].to_vec());
        }
        read(at, want)
    };
    let (mut at, mut mdat_seen) = (0u64, false);
    for n in 0..MAX_BOXES {
        // What a size that does not add up means.
        let bad = Top::No(if n == 0 { Layout::NotMp4 } else { Layout::Unclear });
        if len - at < 8 {
            // Ends on a box boundary (or a few stray bytes).
            return Ok(Top::No(if n == 0 { Layout::NotMp4 } else { Layout::NoMoov }));
        }
        if at >= upto {
            return Ok(Top::Beyond);
        }
        let h = header(at)?;
        if h.len() < 8 {
            return Ok(bad);
        }
        let ty = [h[4], h[5], h[6], h[7]];
        let (mut size, mut head_len) = (u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64, 8u64);
        if size == 1 {
            if h.len() < 16 {
                return Ok(Top::No(Layout::Unclear));
            }
            size = u64::from_be_bytes([h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]);
            head_len = 16;
        } else if size == 0 {
            // "To the end of the file".
            size = len - at;
        }
        if n == 0 && !STARTS.contains(&&ty) {
            return Ok(Top::No(Layout::NotMp4));
        }
        if !ty.iter().all(|b| (0x20..0x7f).contains(b) || *b == 0xa9) || size < head_len || size > len - at {
            return Ok(bad);
        }
        match &ty {
            b"moov" => return Ok(Top::Moov { at, size, head: head_len, after_mdat: mdat_seen }),
            b"mdat" => mdat_seen = true,
            _ => {}
        }
        at += size;
    }
    Ok(Top::No(Layout::Unclear))
}

/// The layout of a file of `len` bytes, read through `read(offset, len)`
/// (returns exactly `len` bytes when the range is inside the file).
/// `Err` is a read that failed.
pub fn classify(len: u64, read: &mut dyn FnMut(u64, u64) -> Result<Vec<u8>, String>) -> Result<Layout, String> {
    Ok(match find_moov(len, len, read)? {
        Top::Moov { after_mdat: false, .. } => Layout::Front,
        Top::Moov { .. } => Layout::Back,
        Top::No(l) => l,
        Top::Beyond => Layout::Unclear, // (not reached: `upto` is the end)
    })
}

// ------------------------------------------------ the MV-HEVC box
//
// Chromium (WebView2) does not decode an HEVC track whose sample entry has an
// `lhvC` box (the second layer of an MV-HEVC stereo video: Samsung phones,
// iPhone spatial video). With the box renamed to `free` it plays the base
// layer. The file is never changed: only the bytes handed to a player are.

/// A `moov` larger than this is not read.
pub const MAX_MOOV: u64 = 16 << 20;
/// What a hidden box type reads as.
const HIDDEN: &[u8; 4] = b"free";
/// The bytes of a VisualSampleEntry between its box header and its child boxes.
const VISUAL_ENTRY: usize = 78;

/// What the `moov` says to a player.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// File offsets of the `lhvC` box types to hide.
    pub lhvc: Vec<u64>,
    /// There is a video track (`hdlr` `vide`). False too when no `moov` was read.
    pub video: bool,
}

/// The boxes laid end to end in `d[from..to]`: type, box start, payload start,
/// end. Stops at the first size that does not fit (nothing past a parent is
/// ever looked at).
fn boxes(d: &[u8], mut from: usize, to: usize) -> impl Iterator<Item = ([u8; 4], usize, usize, usize)> + '_ {
    std::iter::from_fn(move || {
        let left = to.checked_sub(from).filter(|n| *n >= 8)?;
        let mut size = u32::from_be_bytes(d[from..from + 4].try_into().ok()?) as u64;
        let mut head = 8;
        if size == 1 {
            size = u64::from_be_bytes(d.get(from + 8..from + 16)?.try_into().ok()?);
            head = 16;
        }
        if size < head as u64 || size > left as u64 {
            return None;
        }
        let b = (d[from + 4..from + 8].try_into().ok()?, from, from + head, from + size as usize);
        from = b.3;
        Some(b)
    })
}

/// The payloads of the boxes of type `ty` in `d[from..to]`.
fn children<'a>(d: &'a [u8], (from, to): (usize, usize), ty: &'static [u8; 4]) -> impl Iterator<Item = (usize, usize)> + 'a {
    boxes(d, from, to).filter(move |b| &b.0 == ty).map(|b| (b.2, b.3))
}

/// Every track of the `moov` payload `d[from..]`; `base` is the file offset of `d`.
fn scan_moov(d: &[u8], from: usize, base: u64) -> Scan {
    let mut out = Scan::default();
    for trak in children(d, (from, d.len()), b"trak") {
        for mdia in children(d, trak, b"mdia") {
            // Version and flags, pre_defined, then the handler type.
            out.video |= children(d, mdia, b"hdlr").any(|(s, e)| d[s..e].get(8..12) == Some(b"vide"));
            for stsd in children(d, mdia, b"minf").flat_map(|m| children(d, m, b"stbl")).flat_map(|s| children(d, s, b"stsd")) {
                // Version and flags, the entry count, then the entries.
                let Some(count) = d[stsd.0..stsd.1].get(4..8) else { continue };
                let count = u32::from_be_bytes([count[0], count[1], count[2], count[3]]) as usize;
                for (ty, _, payload, end) in boxes(d, stsd.0 + 8, stsd.1).take(count) {
                    if &ty != b"hvc1" && &ty != b"hev1" {
                        continue;
                    }
                    let found = boxes(d, payload + VISUAL_ENTRY, end).filter(|b| &b.0 == b"lhvC");
                    out.lhvc.extend(found.map(|b| base + b.1 as u64 + 4));
                }
            }
        }
    }
    out
}

/// What there is to hide in an answer of the bytes `start..end` of a file of
/// `len` bytes. `Some` is the whole answer for this file (remember it);
/// `None`: the `moov` does not overlap these bytes, so nothing of it was read
/// and there is nothing to hide in them. No box header at or past `end` is
/// read (an original still arriving is not asked for what the player did not).
pub fn scan<E>(len: u64, start: u64, end: u64, read: &mut dyn FnMut(u64, u64) -> Result<Vec<u8>, E>) -> Result<Option<Scan>, E> {
    Ok(match find_moov(len, end, read)? {
        Top::Moov { at, size, .. } if start >= at + size => None,
        Top::Moov { size, .. } if size > MAX_MOOV => Some(Scan::default()),
        Top::Moov { at, size, head, .. } => {
            let d = read(at, size)?;
            Some(if d.len() as u64 == size { scan_moov(&d, head as usize, at) } else { Scan::default() })
        }
        Top::No(_) => Some(Scan::default()),
        Top::Beyond => None,
    })
}

/// The file offsets of the `lhvC` box types of a whole file (the `moov` is
/// found by the box headers, never by searching the data).
pub fn lhvc_patches(len: u64, read: &mut dyn FnMut(u64, u64) -> Result<Vec<u8>, String>) -> Result<Vec<u64>, String> {
    Ok(scan(len, 0, len, read)?.unwrap_or_default().lhvc)
}

/// Hide the box types at `patches` in `bytes`, which are the file's from
/// offset `start`: what of each 4 bytes lies inside is overwritten.
pub fn mask(bytes: &mut [u8], start: u64, patches: &[u64]) {
    let end = start + bytes.len() as u64;
    for &p in patches {
        for i in p.max(start)..(p + 4).min(end) {
            bytes[(i - start) as usize] = HIDDEN[(i - p) as usize];
        }
    }
}

/// Size classes of the report (upper bounds, bytes, of the plaintext).
const BUCKETS: [(&str, u64); 4] = [("lt_10mib", 10 << 20), ("10_100mib", 100 << 20), ("100mib_1gib", 1 << 30), ("ge_1gib", u64::MAX)];

#[derive(Clone, Debug, Default, Serialize)]
pub struct Bucket {
    pub class: &'static str,
    pub front: u64,
    pub back: u64,
    /// No `moov`, not an MP4, unclear, unreadable.
    pub other: u64,
    /// Share of `back` among `front + back`; null when there are none.
    pub back_ratio: Option<f64>,
}

/// The report: counts and shares, nothing that names an item.
#[derive(Clone, Debug, Serialize)]
pub struct Survey {
    /// Videos by the file name extension or type (mp4, m4v, mov, mp4/quicktime types), not in the trash.
    pub candidates: u64,
    /// Candidates whose original is not on this device (not looked at).
    pub not_here: u64,
    pub front: u64,
    pub back: u64,
    pub no_moov: u64,
    pub not_mp4: u64,
    pub unclear: u64,
    pub unreadable: u64,
    /// `back / (front + back)`; null when there is none of either.
    pub back_ratio: Option<f64>,
    pub by_size: Vec<Bucket>,
    /// Plaintext bytes asked of the file readers in all (what was decrypted is at most this rounded up to whole segments).
    pub read_bytes: u64,
    /// The most plaintext bytes asked for one file.
    pub max_read_bytes: u64,
}

impl Survey {
    pub fn new() -> Survey {
        Survey {
            candidates: 0,
            not_here: 0,
            front: 0,
            back: 0,
            no_moov: 0,
            not_mp4: 0,
            unclear: 0,
            unreadable: 0,
            back_ratio: None,
            by_size: BUCKETS.iter().map(|(c, _)| Bucket { class: c, ..Default::default() }).collect(),
            read_bytes: 0,
            max_read_bytes: 0,
        }
    }

    /// One original that is not here.
    pub fn absent(&mut self) {
        self.candidates += 1;
        self.not_here += 1;
    }

    /// One original of `len` plaintext bytes: `res` is what `classify` said and
    /// `read` the plaintext bytes it asked for.
    pub fn add(&mut self, len: u64, res: Result<Layout, String>, read: u64) {
        self.candidates += 1;
        self.read_bytes += read;
        self.max_read_bytes = self.max_read_bytes.max(read);
        let b = &mut self.by_size[BUCKETS.iter().position(|(_, hi)| len < *hi).unwrap_or(BUCKETS.len() - 1)];
        match res {
            Ok(Layout::Front) => {
                self.front += 1;
                b.front += 1;
            }
            Ok(Layout::Back) => {
                self.back += 1;
                b.back += 1;
            }
            Ok(other) => {
                match other {
                    Layout::NoMoov => self.no_moov += 1,
                    Layout::NotMp4 => self.not_mp4 += 1,
                    _ => self.unclear += 1,
                }
                b.other += 1;
            }
            Err(_) => {
                self.unreadable += 1;
                b.other += 1;
            }
        }
    }

    /// Fill in the shares.
    pub fn finish(mut self) -> Survey {
        let ratio = |f: u64, b: u64| (f + b > 0).then(|| (b as f64 / (f + b) as f64 * 1000.0).round() / 1000.0);
        self.back_ratio = ratio(self.front, self.back);
        for b in &mut self.by_size {
            b.back_ratio = ratio(b.front, b.back);
        }
        self
    }
}

impl Default for Survey {
    fn default() -> Survey {
        Survey::new()
    }
}

/// Is this item a candidate: an MP4 or QuickTime file by its extension or type.
pub fn is_candidate(ext: &str, mime: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "m4v" | "mov" | "qt") || matches!(mime.to_ascii_lowercase().as_str(), "video/mp4" | "video/quicktime" | "video/x-m4v")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn bx(ty: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(ty);
        v.extend_from_slice(payload);
        v
    }

    fn ftyp() -> Vec<u8> {
        bx(b"ftyp", b"isom\0\0\x02\0isomiso2mp41")
    }

    /// A file of `moov`, `mdat` of `media` bytes in the given order.
    fn file(moov_first: bool, media: usize) -> Vec<u8> {
        let (moov, mdat) = (bx(b"moov", &vec![7u8; 5000]), bx(b"mdat", &vec![9u8; media]));
        let mut f = ftyp();
        f.extend(bx(b"free", &[0; 100]));
        if moov_first {
            f.extend(moov);
            f.extend(mdat);
        } else {
            f.extend(mdat);
            f.extend(moov);
        }
        f
    }

    /// The layout and the plaintext bytes the classifier asked for.
    fn run(f: &[u8]) -> (Layout, u64) {
        let mut asked = 0u64;
        let l = classify(f.len() as u64, &mut |o, n| {
            assert!(o + n <= f.len() as u64, "read past the end: {o}+{n} of {}", f.len());
            asked += n;
            Ok(f[o as usize..(o + n) as usize].to_vec())
        })
        .unwrap();
        (l, asked)
    }

    #[test]
    fn moov_before_and_after_the_media_data() {
        // Small files: everything is in the first window.
        assert_eq!(run(&file(true, 3000)).0, Layout::Front);
        assert_eq!(run(&file(false, 3000)).0, Layout::Back);
        // Large media data: the moov of the second is far past the first 64 KiB; the walk skips to it
        // and the whole file is never read.
        let big = 40 << 20;
        let (l, asked) = run(&file(true, big));
        assert_eq!(l, Layout::Front);
        assert!(asked <= PROBE, "front: {asked}");
        let (l, asked) = run(&file(false, big));
        assert_eq!(l, Layout::Back);
        assert!(asked <= PROBE + 16 * 3, "back: {asked}");
    }

    #[test]
    fn large_boxes_and_a_box_to_the_end() {
        // mdat with a 64-bit size, moov after it.
        let mut f = ftyp();
        let media = vec![1u8; 200_000];
        f.extend(1u32.to_be_bytes());
        f.extend(b"mdat");
        f.extend((16 + media.len() as u64).to_be_bytes());
        f.extend(&media);
        f.extend(bx(b"moov", &[0; 40]));
        assert_eq!(run(&f).0, Layout::Back);
        // mdat that runs to the end of the file: no moov after it.
        let mut g = ftyp();
        g.extend(0u32.to_be_bytes());
        g.extend(b"mdat");
        g.extend(&media);
        assert_eq!(run(&g).0, Layout::NoMoov);
        // A QuickTime file that starts with `wide` and `mdat`.
        let mut q = bx(b"wide", &[]);
        q.extend(bx(b"mdat", &media));
        q.extend(bx(b"moov", &[0; 40]));
        assert_eq!(run(&q).0, Layout::Back);
    }

    #[test]
    fn what_is_not_an_mp4() {
        assert_eq!(run(&[]).0, Layout::NotMp4);
        assert_eq!(run(b"\x1a\x45\xdf\xa3 a webm starts like this, not like an mp4").0, Layout::NotMp4);
        assert_eq!(run(&vec![0u8; 5000]).0, Layout::NotMp4);
        // A cut-off file: the size of the mdat runs past the end.
        let mut f = file(false, 30_000);
        f.truncate(20_000);
        assert_eq!(run(&f).0, Layout::Unclear);
        // A read that fails is an error, not a layout.
        assert!(classify(100, &mut |_, _| Err("boom".into())).is_err());
    }

    #[test]
    fn the_survey_counts_and_shares() {
        let mut s = Survey::new();
        s.add(5 << 20, Ok(Layout::Front), 100);
        s.add(50 << 20, Ok(Layout::Back), 200);
        s.add(50 << 20, Ok(Layout::Back), 150);
        s.add(2 << 30, Ok(Layout::Front), 100);
        s.add(1 << 20, Ok(Layout::NotMp4), 10);
        s.add(1 << 20, Err("x".into()), 0);
        s.absent();
        let s = s.finish();
        assert_eq!((s.candidates, s.not_here, s.front, s.back, s.not_mp4, s.unreadable), (7, 1, 2, 2, 1, 1));
        assert_eq!(s.back_ratio, Some(0.5));
        assert_eq!((s.read_bytes, s.max_read_bytes), (560, 200));
        let by: Vec<_> = s.by_size.iter().map(|b| (b.front, b.back, b.other, b.back_ratio)).collect();
        assert_eq!(by, [(1, 0, 2, Some(0.0)), (0, 2, 0, Some(1.0)), (0, 0, 0, None), (1, 0, 0, Some(0.0))]);
        assert!(is_candidate("MOV", "") && is_candidate("", "video/mp4") && !is_candidate("webm", "video/webm"));
    }

    /// The cases shared with the JavaScript implementation (web/tests/fixtures/gen_lhvc.mjs).
    fn lhvc_cases() -> Vec<(String, Vec<u8>, Vec<u64>, bool)> {
        let j: serde_json::Value = serde_json::from_str(include_str!("../web/tests/fixtures/lhvc.json")).unwrap();
        let hex = |s: &str| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
        j["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["name"].as_str().unwrap().into(), hex(c["hex"].as_str().unwrap()), c["offsets"].as_array().unwrap().iter().map(|o| o.as_u64().unwrap()).collect(), c["video"].as_bool().unwrap()))
            .collect()
    }

    /// `scan` of the bytes `start..end`, and the ends of the reads it made.
    fn scan_of(f: &[u8], start: u64, end: u64) -> (Option<Scan>, Vec<u64>) {
        let mut reads = vec![];
        let s = scan::<String>(f.len() as u64, start, end, &mut |o, n| {
            assert!(o + n <= f.len() as u64, "read past the end: {o}+{n} of {}", f.len());
            reads.push(o + n);
            Ok(f[o as usize..(o + n) as usize].to_vec())
        })
        .unwrap();
        (s, reads)
    }

    #[test]
    fn lhvc_boxes_of_the_shared_cases() {
        let cases = lhvc_cases();
        assert!(cases.len() >= 20);
        for (name, f, offsets, video) in cases {
            let n = f.len() as u64;
            let s = scan_of(&f, 0, n).0.unwrap();
            assert_eq!((&s.lhvc, s.video), (&offsets, video), "{name}");
            let got = lhvc_patches(n, &mut |o, n| Ok(f[o as usize..(o + n) as usize].to_vec())).unwrap();
            assert_eq!(got, offsets, "{name}");
            // Hidden: only those 4 bytes differ, and then there is nothing left to hide.
            let mut g = f.clone();
            mask(&mut g, 0, &got);
            for &p in &got {
                assert_eq!((&f[p as usize..p as usize + 4], &g[p as usize..p as usize + 4]), (&b"lhvC"[..], &b"free"[..]), "{name}");
            }
            assert_eq!(f.iter().zip(&g).filter(|(a, b)| a != b).count(), if got.is_empty() { 0 } else { got.len() * 4 }, "{name}");
            assert_eq!(scan_of(&g, 0, n).0.unwrap().lhvc, Vec::<u64>::new(), "{name}");
        }
    }

    #[test]
    fn a_range_that_cuts_the_box_type_is_masked_in_part() {
        let (_, f, offsets, _) = lhvc_cases().into_iter().find(|c| c.0 == "two video tracks, two entries in one").unwrap();
        let mut whole = f.clone();
        mask(&mut whole, 0, &offsets);
        // Every split point around both boxes, and every short range there: the pieces are the masked file's.
        for &p in &offsets {
            let p = p as usize;
            for start in p - 2..p + 6 {
                for end in start..p + 7 {
                    let mut piece = f[start..end].to_vec();
                    mask(&mut piece, start as u64, &offsets);
                    assert_eq!(piece, whole[start..end], "{start}..{end} around {p}");
                }
            }
        }
    }

    #[test]
    fn the_moov_is_read_only_for_bytes_that_overlap_it() {
        let (_, f, offsets, _) = lhvc_cases().into_iter().find(|c| c.0 == "moov at the end").unwrap();
        let n = f.len() as u64;
        let moov = f.windows(4).rposition(|w| w == b"moov").unwrap() as u64 - 4;
        // Bytes before the moov: not an answer to remember, and no box header at or past their end is read.
        let (s, reads) = scan_of(&f, 0, 100);
        assert!(s.is_none());
        assert!(reads.iter().all(|&e| e <= 100 + 16), "{reads:?}");
        // Bytes that overlap it, from either side.
        for (a, b) in [(0, moov + 1), (moov, n), (n - 1, n)] {
            assert_eq!(scan_of(&f, a, b).0.unwrap().lhvc, offsets, "{a}..{b}");
        }
        // After a moov in front: nothing to hide there.
        let (_, f, ..) = lhvc_cases().into_iter().find(|c| c.0 == "moov in front").unwrap();
        assert!(scan_of(&f, f.len() as u64 - 10, f.len() as u64).0.is_none());
        // A read that fails is passed on.
        assert_eq!(scan(100, 0, 100, &mut |_, _| Err("boom")), Err("boom"));
    }

    #[test]
    fn a_huge_moov_is_not_read() {
        let mut f = ftyp();
        let at = f.len() as u64;
        f.extend(((MAX_MOOV + 1) as u32).to_be_bytes());
        f.extend(b"moov");
        let len = at + MAX_MOOV + 1;
        let mut asked = 0;
        let s = scan::<String>(len, 0, len, &mut |o, n| {
            asked += n;
            let mut d = f.get(o as usize..).unwrap_or_default().to_vec();
            d.resize(n as usize, 0);
            Ok(d)
        })
        .unwrap();
        assert_eq!(s, Some(Scan::default()));
        assert!(asked <= PROBE + 16, "{asked}");
    }

    fn ffmpeg_ok() -> bool {
        Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }

    /// Real files from ffmpeg: the default muxer writes `moov` last, `-movflags +faststart` first.
    /// Skipped (with a note) where there is no ffmpeg.
    #[test]
    fn ffmpeg_files_with_and_without_faststart() {
        if !ffmpeg_ok() {
            eprintln!("skipped: no ffmpeg on PATH");
            return;
        }
        let dir = std::env::temp_dir().join(format!("gleanash-moov-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, fast, want) in [("end.mp4", false, Layout::Back), ("front.mp4", true, Layout::Front)] {
            let p = dir.join(name);
            let mut c = Command::new("ffmpeg");
            c.args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=15", "-t", "2", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]);
            if fast {
                c.args(["-movflags", "+faststart"]);
            }
            assert!(c.arg(&p).status().unwrap().success());
            let f = std::fs::read(&p).unwrap();
            assert_eq!(run(&f).0, want, "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
