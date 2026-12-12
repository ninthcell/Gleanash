//! Clips: an item that names a span of a video or an audio file instead of
//! holding a file of its own.
//!
//! A clip is an ordinary item (kind `i`) whose file group carries
//! [`ClipRef`] (`FileInfo.clip`). It has a preview of its own (sealed under
//! its own `fk`) but no original: whoever shows or syncs "the original of an
//! item" must treat an item with `clip` as having none ([`FileInfo::has_original`]).
//!
//! This module is the one place that decides what a new clip looks like, so
//! the desktop (`Session::add_clip`) and the browser (`merge.add_clip`) write
//! the same document: [`plan`] checks the span, flattens a clip of a clip onto
//! the real original, finds an equal clip already there, and otherwise builds
//! the item document (name, tags and folders copied once from the item it was
//! made from).

use crate::hlc::Clock;
use crate::merge::{FileInfo, ItemDoc, ItemView, Merger};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Shortest span of a clip, ms.
pub const MIN_CLIP_MS: u64 = 500;
/// Largest time a clip may name, ms (100 days): a guard against nonsense
/// numbers, not a product limit. The length of a video is not in the record.
pub const MAX_CLIP_MS: u64 = 100 * 24 * 3600 * 1000;

/// Can a clip be made of a file of this type? Video and audio have a timeline.
pub fn is_media(mime: &str) -> bool {
    mime.starts_with("video/") || mime.starts_with("audio/")
}

/// Where a clip points: the original (a record id, and the content hash it
/// had) and the span of it, integer milliseconds on the original's own
/// timeline (so equal spans give equal bytes on every device).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipRef {
    /// The record id of the original's entry when the clip was made.
    pub src: String,
    /// The original's content hash then; "" = not known (the original had
    /// none yet): the clip then has no `ch` either and is found by `src` only.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sch: String,
    /// Start and end of the span, ms.
    pub a: u64,
    pub b: u64,
}

/// The `ch` of a clip: standard base64 (padded) of the SHA-256 of
/// `"gleanash:clip:" ‖ sch ‖ ":" ‖ a ‖ ":" ‖ b` (`a`, `b` in decimal), the same
/// shape as a file's content hash, so equal clips group like equal files.
pub fn clip_hash(sch: &str, a: u64, b: u64) -> String {
    crate::sha256::b64e(&crate::sha256::sha256(format!("gleanash:clip:{sch}:{a}:{b}").as_bytes()))
}

impl FileInfo {
    /// Does this file group name a file of its own, to be held and fetched?
    /// An address-only item has none yet, and a clip, a link item or a board never
    /// has one (a clip and a link item have a key for their preview only).
    pub fn has_original(&self) -> bool {
        !self.fk.is_empty() && self.clip.is_none() && !self.link && self.board.is_none()
    }
    /// Does it name a preview (a file sealed under `fk`)?
    pub fn has_preview(&self) -> bool {
        self.has_thumb && !self.fk.is_empty()
    }
}

/// Why a clip cannot be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipError {
    /// The item to make it from is not shown here (unknown, or in a locked folder not opened).
    NoSource,
    /// It is neither a video nor an audio file.
    NotMedia,
    /// It has no file yet (an address-only item).
    NoFile,
    /// `a` is not before `b`, or a time is out of range.
    Range,
    /// Shorter than [`MIN_CLIP_MS`].
    TooShort,
    /// Made from a clip, but the span reaches outside that clip.
    OutsideClip,
    /// No file key for the clip's preview.
    NoKey,
}

impl ClipError {
    /// A stable name (the wasm error name; the desktop's `bad_request` message).
    pub fn code(self) -> &'static str {
        match self {
            ClipError::NoSource => "NoSource",
            ClipError::NotMedia => "NotMedia",
            ClipError::NoFile => "NoFile",
            ClipError::Range => "ClipRange",
            ClipError::TooShort => "ClipTooShort",
            ClipError::OutsideClip => "ClipOutside",
            ClipError::NoKey => "NoKey",
        }
    }
}

impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ClipError::NoSource => "clip: the source item is not here",
            ClipError::NotMedia => "clip: the source is not a video or an audio file",
            ClipError::NoFile => "clip: the source has no file yet",
            ClipError::Range => "clip: bad start or end time",
            ClipError::TooShort => "clip: shorter than 0.5 seconds",
            ClipError::OutsideClip => "clip: the span is outside the clip it is made from",
            ClipError::NoKey => "clip: no file key",
        })
    }
}

impl std::error::Error for ClipError {}

/// The picture made for a clip, when there is one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    pub palette: Vec<[u8; 3]>,
    /// The share of each colour ([`FileInfo::palette_w`]).
    pub palette_w: Vec<u8>,
}

/// What a clip is made from.
#[derive(Clone, Debug)]
pub struct NewClip<'a> {
    /// The item the person was looking at (any record of its entry). A clip
    /// there makes a clip of the same original.
    pub src: &'a str,
    /// The span, ms on the original's own timeline (also when `src` is a clip).
    pub a: u64,
    pub b: u64,
    /// The file key the clip's preview is sealed with (new, random, base64).
    pub fk: &'a str,
    /// Its picture, when one was sealed with the commit (`has_thumb`).
    pub preview: Option<Preview>,
    pub now: u64,
}

/// What [`plan`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Planned {
    /// A clip of this span of this original is already there, shown as this id: write nothing new.
    Existing(String),
    /// The new clip (the caller picks the id, makes the document with
    /// [`NewItem::doc`], seals and commits it).
    New(Box<NewItem>),
}

/// What a new clip is, before it is stamped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewItem {
    pub name: String,
    pub file: FileInfo,
    pub tags: Vec<String>,
    pub folders: Vec<String>,
    pub now: u64,
}

impl NewItem {
    /// The item document, stamped by the device's clock.
    pub fn doc(self, c: &mut Clock) -> ItemDoc {
        let mut d = ItemDoc::new(&self.name, self.file, c, self.now);
        for f in &self.folders {
            d.add_folder(f, c, self.now);
        }
        for t in &self.tags {
            d.add_tag(t, c, self.now);
        }
        d
    }
}

/// `m:ss`, or `h:mm:ss` from an hour on; whole seconds, rounded down.
pub fn time_label(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The entry of the original that `r` points to ("원본 찾기", §4.2): (1) the
/// entry that shows the record `r.src`; (2) else a shown entry with content
/// hash `r.sch`, one in the lock scope `scope` first; (3) else None (the
/// original is not here: deleted, or in a locked folder not opened).
pub fn find_original<'a>(m: &'a Merger, r: &ClipRef, scope: Option<&str>) -> Option<&'a ItemView> {
    m.view().resolve(&r.src, &r.sch, scope, |e| e.file.clip.is_none())
}

/// Decide how to make a clip of `n.a`–`n.b` from `n.src`.
///
/// - The span must have `a < b ≤` [`MAX_CLIP_MS`] and last [`MIN_CLIP_MS`]; made from a
///   clip it must lie inside that clip.
/// - A clip made from a clip points to the clip's own original, with `n`'s
///   times as they are (they are on the original's timeline).
/// - An equal clip (same original content, same span, same lock scope) that is
///   already shown gives [`Planned::Existing`]; nothing is written for it
///   but, as for any add of known content, the caller takes it out of the trash.
/// - Otherwise the new item: the file's `ext`, `mime`, size of picture;
///   `size` 0, `ch` from [`clip_hash`]; name `<original name> m:ss–m:ss`;
///   tags and folders copied once from the item it is made from.
pub fn plan(m: &Merger, n: &NewClip) -> Result<Planned, ClipError> {
    if n.a >= n.b || n.b > MAX_CLIP_MS {
        return Err(ClipError::Range);
    }
    if n.b - n.a < MIN_CLIP_MS {
        return Err(ClipError::TooShort);
    }
    if n.fk.is_empty() {
        return Err(ClipError::NoKey);
    }
    let v = m.view();
    let from = v.shown_as(n.src).and_then(|id| v.entry(id)).ok_or(ClipError::NoSource)?;
    let f = &from.file;
    if !is_media(&f.mime) {
        return Err(ClipError::NotMedia);
    }
    let r = match &f.clip {
        Some(k) => {
            if n.a < k.a || n.b > k.b {
                return Err(ClipError::OutsideClip);
            }
            ClipRef { src: k.src.clone(), sch: k.sch.clone(), a: n.a, b: n.b }
        }
        None => {
            if f.fk.is_empty() {
                return Err(ClipError::NoFile);
            }
            ClipRef { src: from.id.clone(), sch: f.ch.clone(), a: n.a, b: n.b }
        }
    };
    let ch = if r.sch.is_empty() { String::new() } else { clip_hash(&r.sch, r.a, r.b) };
    // An equal clip already there? By content hash like any entry; without a
    // hash (the original had none), by the original's record and the span.
    let known = if ch.is_empty() {
        v.entries().find(|e| e.scope == from.scope && e.file.clip.as_ref().is_some_and(|k| k.sch.is_empty() && k.src == r.src && k.a == r.a && k.b == r.b)).map(|e| e.id.clone())
    } else {
        m.find(from.scope.as_deref(), &ch).map(String::from)
    };
    if let Some(id) = known {
        return Ok(Planned::Existing(id));
    }
    let base = find_original(m, &r, from.scope.as_deref()).map_or(from.name.as_str(), |o| o.name.as_str());
    let name = format!("{base} {}–{}", time_label(r.a), time_label(r.b));
    let p = n.preview.clone();
    let mut file = FileInfo {
        ext: f.ext.clone(),
        mime: f.mime.clone(),
        size: 0,
        width: if f.width > 0 { f.width } else { p.as_ref().map_or(0, |p| p.width.min(16384)) },
        height: if f.height > 0 { f.height } else { p.as_ref().map_or(0, |p| p.height.min(16384)) },
        added: n.now as i64,
        fk: n.fk.to_string(),
        has_thumb: p.is_some(),
        ch,
        clip: Some(r),
        ..Default::default()
    };
    // The colours of the clip's own picture; without one, the source's.
    match p {
        Some(p) => file.set_palette(p.palette, p.palette_w),
        None => file.set_palette(f.palette.clone(), f.palette_w.clone()),
    }
    Ok(Planned::New(Box::new(NewItem { name, file, tags: from.tags.clone(), folders: from.folders.clone(), now: n.now })))
}

#[cfg(test)]
mod tests;
