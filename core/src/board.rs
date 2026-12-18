//! Mood boards: an item whose content is a list of
//! elements that point at other items instead of holding a file.
//!
//! A board is an ordinary item (kind `i`): its file group carries
//! [`BoardInfo`] (`FileInfo.board`, written once) and the document carries the
//! element map `_board` ([`Elements`]). It has no original and no synced
//! preview ([`FileInfo::has_original`] is false).
//!
//! Merge: per element id the version with the larger stamp wins as a whole,
//! tombstones included ([`join`]). Everything else (name, tags, folders, trash)
//! merges as for any item. Element fields this version does not know are kept
//! ([`Element::rest`]), so a field added later survives an older app's rewrite.
//!
//! This module is the one place that decides what a board looks like, so the
//! desktop (`Session::board_*`) and the browser (`merge.board_*`) write the
//! same bytes: [`new_board`] and [`edit`] check and stamp, [`content`] reads.
//!
//! An item inside a locked folder may only be put on a board that is behind
//! every lock the item is behind: otherwise the board record,
//! sealed with a weaker key, would keep the item's id and content hash.

use crate::hlc::Clock;
use crate::merge::{FileInfo, ItemDoc, ItemView, View};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// `ext` and `mime` of a board's file group.
pub const EXT: &str = "board";
pub const MIME: &str = "application/x-gleanash-board";
/// `FileInfo.board.v`.
pub const VERSION: u32 = 1;

/// Most elements a board takes, tombstones included (§3.4).
pub const MAX_ELEMENTS: usize = 500;
/// Most bytes the serialized element map takes (§3.4).
pub const MAX_BYTES: usize = 128 * 1024;
/// Most characters of a text element.
pub const MAX_TEXT: usize = 2000;
/// Largest |x|, |y|. One unit is 0.1 px at 100 %.
pub const MAX_COORD: i32 = 100_000_000;
/// Largest width, units.
pub const MAX_WIDTH: u32 = 10_000_000;
/// Largest `ar` (height ÷ width × 10,000).
pub const MAX_AR: u32 = 10_000_000;
/// Picture width and height in `crop` units.
pub const CROP_SCALE: u32 = 10_000;
/// Text size, units.
pub const MIN_TEXT_SIZE: u32 = 10;
pub const MAX_TEXT_SIZE: u32 = 100_000;
/// Largest text colour number.
pub const MAX_COLOR: u8 = 15;
/// Longest element id and `z` key.
pub const MAX_ID: usize = 32;
pub const MAX_Z: usize = 64;
/// `r` is in 0.01°, below this.
pub const FULL_TURN: i32 = 36_000;

/// Marks an item as a board (`FileInfo.board`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardInfo {
    pub v: u32,
}

fn zero<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// One element of a board. Zero, empty and false fields are left out of the
/// JSON. Its order ([`Ord`]: stamp first, then the fields in the order they
/// are declared, then `crop` and [`Element::rest`] together) is the merge
/// order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Element {
    /// Stamp of the write that made this version ([`crate::hlc`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub h: String,
    /// Removed (a tombstone: only `h` and `del`).
    #[serde(skip_serializing_if = "zero")]
    pub del: bool,
    /// `img`, `txt` or `grp`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub t: String,
    /// `img`: the record id of the item shown, and the content hash it had.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub src: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sch: String,
    /// `txt`: plain text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Top-left corner of the element before rotation.
    #[serde(skip_serializing_if = "zero")]
    pub x: i32,
    #[serde(skip_serializing_if = "zero")]
    pub y: i32,
    /// Width.
    #[serde(skip_serializing_if = "zero")]
    pub w: u32,
    /// Height ÷ width × 10,000. `txt`: optional (0 = from the line count).
    #[serde(skip_serializing_if = "zero")]
    pub ar: u32,
    /// Rotation about the centre, 0.01°, 0..36000.
    #[serde(skip_serializing_if = "zero")]
    pub r: i32,
    /// Flip bits: 1 horizontal, 2 vertical (`img`).
    #[serde(skip_serializing_if = "zero")]
    pub f: u8,
    /// `txt`: font size in units, colour number, background on.
    #[serde(skip_serializing_if = "zero")]
    pub size: u32,
    #[serde(skip_serializing_if = "zero")]
    pub color: u8,
    #[serde(skip_serializing_if = "zero")]
    pub bg: bool,
    /// `img`: shown in grey.
    #[serde(skip_serializing_if = "zero")]
    pub gray: bool,
    /// Layer: a fractional index of digits and letters, ties by element id.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub z: String,
    /// Id of the group element it belongs to ("" = none; a missing group
    /// means none).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub g: String,
    /// `img`: the shown part of the picture, `[x, y, w, h]` with the picture's
    /// width and height each taken as 10,000, before flip and rotation. The
    /// whole picture is left out (no crop).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<[u32; 4]>,
    /// Fields this version does not know (written by a newer app), kept as
    /// they are: a rewrite of the board (any edit, by this app) writes them
    /// back, and they go with the element through merges, `board_get` and the
    /// summary's `rev`. Never taken from a user's input ([`Element::clean`]).
    /// Written after the known fields.
    #[serde(flatten)]
    pub rest: BTreeMap<String, serde_json::Value>,
}

impl Element {
    /// The fields this version knows, in the merge order.
    /// (Two tuples: `Ord` stops at twelve fields.)
    #[allow(clippy::type_complexity)]
    fn known(&self) -> ((&str, bool, &str, &str, &str, &str, i32, i32, u32, u32, i32, u8), (u32, u8, bool, bool, &str, &str)) {
        let e = self;
        ((&e.h, e.del, &e.t, &e.src, &e.sch, &e.text, e.x, e.y, e.w, e.ar, e.r, e.f), (e.size, e.color, e.bg, e.gray, &e.z, &e.g))
    }
}

/// The fields after [`Element::known`] (the later known field `crop` and the
/// unknown ones in [`Element::rest`]) as one JSON object, with object keys
/// sorted: how an app that kept `crop` in `rest` wrote them, so two versions
/// compare equal exactly when they write the same fields.
fn tail_json(crop: Option<[u32; 4]>, rest: &BTreeMap<String, serde_json::Value>) -> Option<String> {
    if crop.is_none() && rest.is_empty() {
        return None;
    }
    let mut tail = rest.clone();
    if let Some(c) = crop {
        tail.insert("crop".to_string(), serde_json::json!(c));
    }
    Some(serde_json::to_string(&tail).unwrap_or_default())
}

/// The merge order. Two versions of one element with the same stamp differ
/// only when one was rewritten by an app that dropped fields it did not know
/// (apps before [`Element::rest`]); the one with more fields wins: after the
/// known fields, no later field is smallest, then the JSON of the later
/// fields.
///
/// The later fields are the known `crop` and every field in `rest`, compared
/// as one JSON object with its keys sorted, empty smallest: the same order
/// an app that kept `crop` in `rest` uses. A field added later must be
/// ordered the same way, or two devices could merge differently.
impl Ord for Element {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.known().cmp(&o.known()).then_with(|| {
            let (a, b) = (tail_json(self.crop, &self.rest), tail_json(o.crop, &o.rest));
            match (a, b) {
                (None, None) => std::cmp::Ordering::Equal,
                (None, Some(_)) => std::cmp::Ordering::Less,
                (Some(_), None) => std::cmp::Ordering::Greater,
                (Some(a), Some(b)) => a.cmp(&b),
            }
        })
    }
}
impl PartialOrd for Element {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl PartialEq for Element {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o).is_eq()
    }
}
impl Eq for Element {}

/// Element id → element.
pub type Elements = BTreeMap<String, Element>;

/// Merge `b` into `a`: per id the greater version (the larger stamp; equal
/// stamps by content, so the result does not depend on the order).
pub(crate) fn join(a: &mut Elements, b: &Elements) {
    for (id, e) in b {
        match a.get_mut(id) {
            Some(x) => {
                if *e > *x {
                    *x = e.clone();
                }
            }
            None => {
                a.insert(id.clone(), e.clone());
            }
        }
    }
}

/// An element id: 1..=[`MAX_ID`] of `A-Z a-z 0-9 _ -`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A record id or content hash as an element stores it.
fn valid_ref(s: &str) -> bool {
    s.len() <= 64 && s.bytes().all(|b| b.is_ascii_graphic())
}

impl Element {
    /// The stored form of an element a user puts: the fields of its kind only,
    /// each checked. `h`, `del` and unknown fields (`rest`) are not taken
    /// from the input.
    fn clean(&self) -> Result<Element, BoardError> {
        let bad = || BoardError::Element;
        let mut e = Element { t: self.t.clone(), z: self.z.clone(), g: self.g.clone(), ..Default::default() };
        if e.z.is_empty() || e.z.len() > MAX_Z || !e.z.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(bad());
        }
        if !e.g.is_empty() && !valid_id(&e.g) {
            return Err(bad());
        }
        if e.t == "grp" {
            return Ok(e);
        }
        if e.t != "img" && e.t != "txt" {
            return Err(bad());
        }
        let (x, y, w, ar, r) = (self.x, self.y, self.w, self.ar, self.r);
        if !(-MAX_COORD..=MAX_COORD).contains(&x) || !(-MAX_COORD..=MAX_COORD).contains(&y) || w == 0 || w > MAX_WIDTH || ar > MAX_AR || !(0..FULL_TURN).contains(&r) {
            return Err(bad());
        }
        (e.x, e.y, e.w, e.ar, e.r) = (x, y, w, ar, r);
        if e.t == "img" {
            if self.src.is_empty() || !valid_ref(&self.src) || !valid_ref(&self.sch) || self.f > 3 {
                return Err(bad());
            }
            if let Some([cx, cy, cw, ch]) = self.crop {
                if cw == 0 || ch == 0 || cx as u64 + cw as u64 > CROP_SCALE as u64 || cy as u64 + ch as u64 > CROP_SCALE as u64 {
                    return Err(bad());
                }
            }
            (e.src, e.sch, e.f, e.gray) = (self.src.clone(), self.sch.clone(), self.f, self.gray);
            e.crop = self.crop.filter(|c| *c != [0, 0, CROP_SCALE, CROP_SCALE]);
        } else {
            if self.text.chars().count() > MAX_TEXT {
                return Err(BoardError::Text);
            }
            if !(MIN_TEXT_SIZE..=MAX_TEXT_SIZE).contains(&self.size) || self.color > MAX_COLOR {
                return Err(bad());
            }
            (e.text, e.size, e.color, e.bg) = (self.text.clone(), self.size, self.color, self.bg);
        }
        Ok(e)
    }

    /// Height in units: from `ar`, or for a text without one from its lines.
    fn height(&self) -> u64 {
        if self.t == "txt" && self.ar == 0 {
            let lines = self.text.split('\n').count() as u64;
            lines * self.size as u64 * 14 / 10
        } else {
            self.w as u64 * self.ar as u64 / 10_000
        }
    }
}

/// What the list carries of a board (§3.5), instead of its elements.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Summary {
    /// Pictures and texts on the board (groups and removed ones not counted).
    pub n: u32,
    /// `[x, y, w, h]` around them, in units (all 0 for an empty board).
    pub bbox: [i64; 4],
    /// A hash of the elements shown: changes when what is drawn changes
    /// (unknown fields included: a newer app may draw them).
    pub rev: String,
}

pub fn summary(elements: &Elements) -> Summary {
    let mut n = 0;
    let mut b: Option<(i64, i64, i64, i64)> = None;
    let mut text = Vec::new();
    for (id, e) in elements.iter().filter(|(_, e)| !e.del) {
        let plain = Element { h: String::new(), ..e.clone() };
        text.extend_from_slice(id.as_bytes());
        let _ = serde_json::to_writer(&mut text, &plain);
        if e.t == "grp" {
            continue;
        }
        n += 1;
        let (w, h) = (e.w as f64, e.height() as f64);
        let (cx, cy) = (e.x as f64 + w / 2.0, e.y as f64 + h / 2.0);
        let (s, c) = (e.r as f64 / 100.0).to_radians().sin_cos();
        let (hw, hh) = ((w * c.abs() + h * s.abs()) / 2.0, (w * s.abs() + h * c.abs()) / 2.0);
        // The small margin keeps the sine of a quarter turn from adding a unit.
        const EPS: f64 = 1e-6;
        let (x0, y0, x1, y1) = ((cx - hw + EPS).floor() as i64, (cy - hh + EPS).floor() as i64, (cx + hw - EPS).ceil() as i64, (cy + hh - EPS).ceil() as i64);
        b = Some(match b {
            None => (x0, y0, x1, y1),
            Some((a0, a1, a2, a3)) => (a0.min(x0), a1.min(y0), a2.max(x1), a3.max(y1)),
        });
    }
    let bbox = b.map_or([0; 4], |(x0, y0, x1, y1)| [x0, y0, x1 - x0, y1 - y0]);
    Summary { n, bbox, rev: crate::sha256::hex(&crate::sha256::sha256(&text)[..8]) }
}

/// Why a board command is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardError {
    /// The board is not shown here (unknown, or in a locked folder not opened).
    NoBoard,
    /// The item is not a board.
    NotBoard,
    /// An item to put on it is not shown here.
    NoSource,
    /// A board cannot hold a board.
    BoardInBoard,
    /// An item in a locked folder, and the board is not behind that lock.
    Locked,
    /// A bad element or element id.
    Element,
    /// A text longer than [`MAX_TEXT`].
    Text,
    /// More than [`MAX_ELEMENTS`] elements.
    Full,
    /// The elements take more than [`MAX_BYTES`].
    TooBig,
    /// An empty name.
    Name,
    /// No file key for a new board.
    NoKey,
}

impl BoardError {
    /// A stable name (the wasm error name).
    pub fn code(self) -> &'static str {
        match self {
            BoardError::NoBoard => "NoBoard",
            BoardError::NotBoard => "NotBoard",
            BoardError::NoSource => "NoSource",
            BoardError::BoardInBoard => "BoardInBoard",
            BoardError::Locked => "BoardLocked",
            BoardError::Element => "BoardElement",
            BoardError::Text => "BoardText",
            BoardError::Full => "BoardFull",
            BoardError::TooBig => "BoardTooBig",
            BoardError::Name => "BoardName",
            BoardError::NoKey => "NoKey",
        }
    }
}

impl fmt::Display for BoardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BoardError::NoBoard => "board: not here",
            BoardError::NotBoard => "board: this item is not a board",
            BoardError::NoSource => "board: the item to put is not here",
            BoardError::BoardInBoard => "board: a board cannot be put on a board",
            BoardError::Locked => "board: an item in a locked folder goes only on a board in that folder",
            BoardError::Element => "board: bad element",
            BoardError::Text => "board: text longer than 2000 characters",
            BoardError::Full => "board: more than 500 elements",
            BoardError::TooBig => "board: larger than 128 KiB",
            BoardError::Name => "board: empty name",
            BoardError::NoKey => "board: no file key",
        })
    }
}

impl std::error::Error for BoardError {}

/// The locked folders of a lock scope ([`crate::merge::Tree::scope_of`]).
fn locks(scope: Option<&str>) -> BTreeSet<&str> {
    scope.into_iter().flat_map(|s| s.split(',')).collect()
}

/// May a board in lock scope `board` hold an item in lock scope `item`?
pub fn may_hold(board: Option<&str>, item: Option<&str>) -> bool {
    locks(item).is_subset(&locks(board))
}

fn aspect(f: &FileInfo) -> u32 {
    if f.width == 0 || f.height == 0 {
        return 10_000;
    }
    let (w, h) = (f.width as u64, f.height as u64);
    ((h * 10_000 + w / 2) / w).clamp(1, MAX_AR as u64) as u32
}

/// The `i`-th layer key of a new board: `a0`…`az`, then `b00`…
fn z_key(i: usize) -> String {
    const D: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let d = |n: usize| D[n % 62] as char;
    match i.checked_sub(62) {
        None => format!("a{}", d(i)),
        Some(j) => format!("b{}{}", d(j / 62), d(j)),
    }
}

/// Element id of the `i`-th item a board is made with (later ones are random,
/// picked by the app).
fn first_id(fk: &str, i: usize) -> String {
    crate::sha256::hex(&crate::sha256::sha256(format!("gleanash:board:element:{fk}:{i}").as_bytes())[..8])
}

/// Width of a picture on a new board and the gap between two, units.
const NEW_WIDTH: u32 = 3000;
const GAP: u64 = 100;

/// What a new board is made from.
#[derive(Clone, Debug)]
pub struct NewBoard<'a> {
    pub name: &'a str,
    /// The folder it goes into (ignored if there is none of that id).
    pub folder: Option<&'a str>,
    /// Items to put on it, in order (laid out in rows).
    pub items: &'a [String],
    /// A new random file key (base64). Nothing is sealed with it yet.
    pub fk: &'a str,
    pub now: u64,
}

/// The document of a new board (the caller picks the id, seals and commits).
pub fn new_board(v: &View, n: &NewBoard, c: &mut Clock) -> Result<ItemDoc, BoardError> {
    let name = n.name.trim();
    if name.is_empty() {
        return Err(BoardError::Name);
    }
    if n.fk.is_empty() {
        return Err(BoardError::NoKey);
    }
    if n.items.len() > MAX_ELEMENTS {
        return Err(BoardError::Full);
    }
    let folder: Vec<String> = n.folder.iter().filter(|f| v.tree.folders.contains_key(**f)).map(|f| f.to_string()).collect();
    let scope = v.tree.scope_of(&folder);
    let mut items: Vec<&ItemView> = vec![];
    for id in n.items {
        let e = v.shown_as(id).and_then(|id| v.entry(id)).ok_or(BoardError::NoSource)?;
        if e.file.board.is_some() {
            return Err(BoardError::BoardInBoard);
        }
        if !may_hold(scope.as_deref(), e.scope.as_deref()) {
            return Err(BoardError::Locked);
        }
        items.push(e);
    }
    let file = FileInfo { ext: EXT.into(), mime: MIME.into(), added: n.now as i64, fk: n.fk.into(), board: Some(BoardInfo { v: VERSION }), ..Default::default() };
    let mut d = ItemDoc::new(name, file, c, n.now);
    for f in &folder {
        d.add_folder(f, c, n.now);
    }
    // Rows of about the square root of the count.
    let cols = (1..).find(|k| k * k >= items.len()).unwrap_or(1).max(1);
    let (mut y, mut row) = (0u64, 0u64);
    for (i, e) in items.iter().enumerate() {
        if i % cols == 0 && i > 0 {
            y += row + GAP;
            row = 0;
        }
        let ar = aspect(&e.file);
        row = row.max(NEW_WIDTH as u64 * ar as u64 / 10_000);
        let el = Element {
            h: d.next_stamp(c, n.now),
            t: "img".into(),
            src: e.id.clone(),
            sch: e.file.ch.clone(),
            x: ((i % cols) as u64 * (NEW_WIDTH as u64 + GAP)) as i32,
            y: y.min(MAX_COORD as u64) as i32,
            w: NEW_WIDTH,
            ar,
            z: z_key(i),
            ..Default::default()
        };
        d.elements.insert(first_id(n.fk, i), el);
    }
    if size_of(&d.elements) > MAX_BYTES {
        return Err(BoardError::TooBig);
    }
    Ok(d)
}

/// A change of a board's elements.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Edit {
    /// Add or replace these elements, each as a whole.
    pub put: Elements,
    /// Remove these.
    pub del: Vec<String>,
}

fn size_of(e: &Elements) -> usize {
    serde_json::to_vec(e).map_or(0, |v| v.len())
}

fn text_of(e: &Elements) -> usize {
    e.values().map(|x| x.text.len()).sum()
}

/// Check where a picture element points, for one that is new on the board or
/// now points elsewhere; fills `sch` and `ar` from the item.
fn link(v: &View, scope: Option<&str>, e: &mut Element) -> Result<(), BoardError> {
    if let Some(item) = v.shown_as(&e.src).and_then(|id| v.entry(id)) {
        if item.file.board.is_some() {
            return Err(BoardError::BoardInBoard);
        }
        if !may_hold(scope, item.scope.as_deref()) {
            return Err(BoardError::Locked);
        }
        e.src = item.id.clone();
        e.sch = item.file.ch.clone();
        if e.ar == 0 {
            let ar = aspect(&item.file);
            e.ar = match e.crop {
                Some([_, _, w, h]) => ((ar as u64 * h as u64 + w as u64 / 2) / w as u64).clamp(1, MAX_AR as u64) as u32,
                None => ar,
            };
        }
        return Ok(());
    }
    // Locked here (or not openable): the board must not learn of it this way.
    if v.hidden.contains(&e.src) || v.needs_key.contains_key(&e.src) || v.broken.contains(&e.src) {
        return Err(BoardError::NoSource);
    }
    // No such record (deleted for good, or not arrived): kept only as an
    // element that was on a board before (it has its `ar`), as an undo or a
    // paste of a "deleted item" cell does. The same content elsewhere takes
    // its place.
    if e.ar == 0 {
        return Err(BoardError::NoSource);
    }
    if !e.sch.is_empty() {
        let mut same = v.entries().filter(|x| x.file.board.is_none() && x.file.ch == e.sch).collect::<Vec<_>>();
        same.sort_by(|a, b| a.id.cmp(&b.id));
        match same.iter().find(|x| may_hold(scope, x.scope.as_deref())) {
            Some(x) => e.src = x.id.clone(),
            None if !same.is_empty() => return Err(BoardError::Locked),
            None => {}
        }
    }
    Ok(())
}

/// Apply a change to the board document `doc` (the merged one). Returns
/// whether anything changed (an element put as it is, or a removal of one not
/// there, changes nothing). On an error `doc` is untouched.
///
/// The limits of §3.4 refuse what would make the board larger; one already
/// over them (two devices added at once: merging never refuses) can still be
/// moved around and emptied.
pub fn edit(v: &View, doc: &mut ItemDoc, change: &Edit, c: &mut Clock, now: u64) -> Result<bool, BoardError> {
    if doc.file.board.is_none() {
        return Err(BoardError::NotBoard);
    }
    if change.put.keys().chain(change.del.iter()).any(|id| !valid_id(id)) || change.del.iter().any(|id| change.put.contains_key(id)) {
        return Err(BoardError::Element);
    }
    let folders: Vec<String> = doc.folder_list().into_iter().filter(|f| v.tree.folders.contains_key(f)).collect();
    let scope = v.tree.scope_of(&folders);
    let mut next: Elements = Elements::new();
    for (id, input) in &change.put {
        let cur = doc.elements.get(id).filter(|x| !x.del);
        let mut e = input.clean()?;
        if e.g == *id {
            return Err(BoardError::Element);
        }
        if e.t == "img" {
            match cur.filter(|x| x.t == "img" && x.src == e.src) {
                // Already there: moving it asks nothing about the item.
                Some(x) => {
                    e.sch = x.sch.clone();
                    if e.ar == 0 {
                        e.ar = x.ar;
                    }
                }
                None => link(v, scope.as_deref(), &mut e)?,
            }
        }
        // Fields this version does not know stay with an element put again
        // as the same kind (a picture: of the same item): moving a picture
        // here keeps what a newer app added to it. Never from the input.
        if let Some(x) = cur.filter(|x| x.t == e.t && (e.t != "img" || x.src == e.src)) {
            e.rest = x.rest.clone();
        }
        if cur.is_some_and(|x| Element { h: String::new(), ..x.clone() } == e) {
            continue;
        }
        next.insert(id.clone(), e);
    }
    for id in &change.del {
        if doc.elements.get(id).is_some_and(|x| !x.del) {
            next.insert(id.clone(), Element { del: true, ..Default::default() });
        }
    }
    if next.is_empty() {
        return Ok(false);
    }
    let mut out = doc.elements.clone();
    for (id, mut e) in next {
        e.h = doc.next_stamp(c, now);
        out.insert(id, e);
    }
    let adds = out.len() > doc.elements.len();
    if adds && out.len() > MAX_ELEMENTS {
        return Err(BoardError::Full);
    }
    let (before, after) = (size_of(&doc.elements), size_of(&out));
    if after > MAX_BYTES && after > before && (before <= MAX_BYTES || adds || text_of(&out) > text_of(&doc.elements)) {
        return Err(BoardError::TooBig);
    }
    doc.elements = out;
    Ok(true)
}

/// A board as `board_get` answers it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Content {
    pub id: String,
    /// `FileInfo.board.v`.
    pub v: u32,
    /// The elements on the board, without stamps, with their unknown fields
    /// (the screen draws what it knows; [`edit`] ignores them in a put and
    /// keeps the stored element's).
    pub elements: Elements,
    /// Element id → id of the entry it shows here. A picture element without
    /// one shows nothing here (deleted, or in a locked folder not opened).
    pub refs: BTreeMap<String, String>,
    /// Picture elements without a ref whose record is in the library but cannot
    /// be opened here (a locked folder not opened): the screen draws an empty
    /// cell and says nothing about it (§3.6), unlike a deleted item's.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden: BTreeSet<String>,
    /// Elements counted against [`MAX_ELEMENTS`] (removed ones too).
    pub used: usize,
    pub board: Summary,
}

pub fn content(v: &View, id: &str, doc: &ItemDoc) -> Result<Content, BoardError> {
    let Some(info) = &doc.file.board else { return Err(BoardError::NotBoard) };
    let folders: Vec<String> = doc.folder_list().into_iter().filter(|f| v.tree.folders.contains_key(f)).collect();
    let scope = v.tree.scope_of(&folders);
    let elements: Elements = doc.elements.iter().filter(|(_, e)| !e.del).map(|(i, e)| (i.clone(), Element { h: String::new(), ..e.clone() })).collect();
    let refs: BTreeMap<String, String> = elements
        .iter()
        .filter(|(_, e)| e.t == "img")
        .filter_map(|(i, e)| v.resolve(&e.src, &e.sch, scope.as_deref(), |x| x.file.board.is_none()).map(|x| (i.clone(), x.id.clone())))
        .collect();
    let closed = |src: &str| v.hidden.contains(src) || v.needs_key.contains_key(src) || v.broken.contains(src);
    let hidden = elements.iter().filter(|(i, e)| e.t == "img" && !refs.contains_key(*i) && closed(&e.src)).map(|(i, _)| i.clone()).collect();
    Ok(Content { id: id.into(), v: info.v, elements, refs, hidden, used: doc.elements.len(), board: summary(&doc.elements) })
}

#[cfg(test)]
mod tests;
