//! Merge of sibling versions.
//!
//! Plaintexts carry a stamp ([`crate::hlc`]) per field and per tag / folder
//! membership. The merge is a pure function of the set of siblings, so every
//! device shows the same thing; nothing here writes. A user edit applied to
//! the merged document gives the next plaintext, which the caller seals and
//! puts (replacing every sibling). The caller decrypts: functions take
//! `(dot, plaintext)` pairs or an `open` callback.
//!
//! Rules (§3.3):
//! - `name`, `star`, `annotation`, `cite`, `url`, `deleted` (trash), folder `name`,
//!   `color`, `parent`, `lock`, meta fields: the larger stamp wins.
//! - tags and folder membership: per element, present iff add ≥ remove.
//! - elements of a mood board (`_board`, [`crate::board`]): per element id the
//!   version with the larger stamp, as a whole.
//! - file fields (`ext`, `size`, `fk` …) are one group with one stamp: set at
//!   creation, and once more when a desktop fills in an address-only item.
//!   Equal stamps (or none) fall to the sibling with the smallest dot.
//! - folder tree: a dangling parent puts the folder at the top; in a cycle,
//!   the folder whose `parent` stamp is largest goes to the top.
//! - locked folders: a folder names its current password (a write-once vault
//!   record); versions name the password that sealed them. See [`view`].
//!
//! What a peer wrote is merged as it is, never refused; what is *shown* is
//! checked here ([`safe_id`], [`FileInfo::shown`], [`safe_color`]), the one
//! place both apps read the library through. A record with an unsafe id is not
//! shown; an unsafe `ext`, `mime`, `color` or clip source is shown as empty.
//! The stored documents are not changed.

use crate::hlc::{ms_of, Clock};
use crate::store::{Record, Replica, Version, MEMBER, VAULT};
use crate::vclock::Dot;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Field name → stamp of its last change.
pub type Stamps = BTreeMap<String, String>;

/// One set element: `[add stamp, remove stamp or null]`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddRem(pub String, pub Option<String>);

impl AddRem {
    /// Ties go to the add.
    pub fn present(&self) -> bool {
        self.1.as_ref().map_or(true, |d| self.0 >= *d)
    }
    fn join(&mut self, o: &AddRem) {
        if o.0 > self.0 {
            self.0 = o.0.clone();
        }
        if o.1 > self.1 {
            self.1 = o.1.clone();
        }
    }
}

pub type ElemSet = BTreeMap<String, AddRem>;

pub(crate) fn join_sets(a: &mut ElemSet, b: &ElemSet) {
    for (k, v) in b {
        a.entry(k.clone()).and_modify(|x| x.join(v)).or_insert_with(|| v.clone());
    }
}
fn present(s: &ElemSet) -> Vec<String> {
    s.iter().filter(|(_, v)| v.present()).map(|(k, _)| k.clone()).collect()
}
fn max_stamp<'a>(h: &'a Stamps, sets: &[&'a ElemSet]) -> &'a str {
    let mut m = h.values().map(String::as_str).max().unwrap_or("");
    for s in sets {
        for v in s.values() {
            m = m.max(v.0.as_str()).max(v.1.as_deref().unwrap_or(""));
        }
    }
    m
}
fn stamp(c: &mut Clock, seen: &str, now_ms: u64) -> String {
    c.observe(seen);
    c.tick(now_ms)
}
fn is_zero<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Index of the sibling whose stamp for `key` is largest; ties (and missing
/// stamps) go to the smallest dot. `sibs` must be sorted by dot.
trait Stamped {
    fn stamps(&self) -> &Stamps;
}
fn winner<T: Stamped>(sibs: &[(Dot, T)], key: &str) -> usize {
    let mut best = 0;
    for i in 1..sibs.len() {
        let (a, b) = (sibs[i].1.stamps().get(key).map(String::as_str).unwrap_or(""), sibs[best].1.stamps().get(key).map(String::as_str).unwrap_or(""));
        if a > b {
            best = i;
        }
    }
    best
}
pub(crate) fn join_stamps(out: &mut Stamps, h: &Stamps) {
    for (k, v) in h {
        let e = out.entry(k.clone()).or_default();
        if v > e {
            *e = v.clone();
        }
    }
}
fn sorted<T: Clone>(sibs: &[(Dot, T)]) -> Vec<(Dot, T)> {
    let mut v = sibs.to_vec();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

// ---------------------------------------------------------------- what may be shown

/// An id that can go into markup, a selector or a file name: 1–64 ASCII
/// letters, digits or `_`. Wider than the ids the apps make for items and
/// folders, because a device record is named by its replica id
/// (`<base>0<n>_<fp>`, [`crate::store::epoch_device_id`]). Files have the
/// narrower rule of the store.
pub fn safe_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// A file extension: 1–10 ASCII letters or digits.
pub fn safe_ext(ext: &str) -> bool {
    (1..=10).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// A bare `type/subtype` in lower case (no parameters, no list).
pub fn safe_mime(mime: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-'));
    mime.split_once('/').is_some_and(|(t, s)| part(t) && part(s))
}

/// A folder colour: `#rrggbb`.
pub fn safe_color(color: &str) -> bool {
    color.strip_prefix('#').is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

// ---------------------------------------------------------------- items

/// What a file is; set once (or filled in once for an address-only item).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ext: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mime: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub size: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub width: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub height: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub palette: Vec<[u8; 3]>,
    /// The share of the picture of each `palette` colour, percent (as long as
    /// `palette`, summing to about 100). Empty = not
    /// recorded (an older item); readers take another length as empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub palette_w: Vec<u8>,
    pub added: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fk: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub has_thumb: bool,
    /// Content hash of the original ([`crate::dedupe::content_hash`]); ""
    /// = not known yet. Part of the file group, so it always describes the
    /// file fields it is stored with.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ch: String,
    /// The date taken from the file's own metadata ([`crate::taken`]): the
    /// wall clock where it was taken, written as if it were UTC, in
    /// milliseconds. 0 = not known. Part of the file group.
    #[serde(skip_serializing_if = "is_zero")]
    pub taken: i64,
    /// The UTC offset in minutes east of UTC where it was taken, when known.
    /// Part of the file group; recorded only with `taken`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken_off: Option<i16>,
    /// A clip of a video: the span of another item's original this item
    /// shows ([`crate::clip`]). Written once with
    /// the rest of the file group; `fk` then seals only the clip's own preview,
    /// and there is no original of its own (`size` 0, [`FileInfo::has_original`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<crate::clip::ClipRef>,
    /// A link item: the web page at the item's `url` is the content
    /// ([`crate::link`]). `ext` is "url", `fk`
    /// seals only the page's preview, and there is no original (`size` 0).
    #[serde(skip_serializing_if = "is_zero")]
    pub link: bool,
    /// Of a link item: the name the page gave it when its preview was last
    /// fetched (the page's title). While the item's name still equals it,
    /// nobody renamed the item, and a refetch may replace the name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// A mood board ([`crate::board`]): its elements
    /// are [`ItemDoc::elements`], and there is no original.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<crate::board::BoardInfo>,
}

impl FileInfo {
    /// The file fields as the apps get them: an unsafe `ext`, `mime` or clip
    /// source is empty. So are the colours and their shares when they are more
    /// than [`Self::set_palette`] records (over 8 colours, or a share over 100):
    /// a synced record does not go through it.
    pub fn shown(&self) -> FileInfo {
        let mut f = self.clone();
        if !safe_ext(&f.ext) {
            f.ext.clear();
        }
        if !safe_mime(&f.mime) {
            f.mime.clear();
        }
        if let Some(c) = f.clip.as_mut().filter(|c| !safe_id(&c.src)) {
            c.src.clear();
        }
        if f.palette.len() > 8 || f.palette_w.iter().any(|&w| w > 100) {
            f.palette.clear();
            f.palette_w.clear();
        }
        f
    }

    /// Record a preview's colours: at most 8, and with them the share of each.
    /// Shares that do not fit the colours (another length, or over 100) are not
    /// recorded.
    pub fn set_palette(&mut self, mut palette: Vec<[u8; 3]>, mut weights: Vec<u8>) {
        if weights.len() != palette.len() || weights.iter().any(|&w| w > 100) {
            weights.clear();
        }
        palette.truncate(8);
        weights.truncate(8);
        self.palette = palette;
        self.palette_w = weights;
    }
}

/// The sealed plaintext of an item (§3.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemDoc {
    pub name: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub star: u8,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub annotation: String,
    /// Paper metadata ([`crate::cite`]): its own item field with a stamp in
    /// `_h.cite`, merged like `annotation`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cite: Option<crate::cite::Cite>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// In the trash since (ms); 0 = not in the trash.
    #[serde(skip_serializing_if = "is_zero")]
    pub deleted: i64,
    #[serde(flatten)]
    pub file: FileInfo,
    #[serde(rename = "_h")]
    pub h: Stamps,
    #[serde(rename = "_tags", skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: ElemSet,
    #[serde(rename = "_folders", skip_serializing_if = "BTreeMap::is_empty")]
    pub folders: ElemSet,
    /// The elements of a board.
    #[serde(rename = "_board", skip_serializing_if = "BTreeMap::is_empty")]
    pub elements: crate::board::Elements,
    /// Fields this version does not know (of the item or of its file group,
    /// written by a newer app), kept as they are and written back after the
    /// known ones. One with a stamp of its own name in `_h` merges as a field
    /// of its own (the larger stamp wins); one without belongs to the file
    /// group and goes with its `file` stamp ([`join_rest`]).
    #[serde(flatten)]
    pub rest: BTreeMap<String, serde_json::Value>,
}

/// An item as the user interface shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ItemView {
    pub id: String,
    pub name: String,
    pub star: u8,
    pub annotation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cite: Option<crate::cite::Cite>,
    pub url: String,
    pub deleted: i64,
    pub file: FileInfo,
    pub tags: Vec<String>,
    /// Existing folders only (references to missing folders are ignored).
    pub folders: Vec<String>,
    /// Milliseconds of the latest stamp.
    pub modified: u64,
    /// Locked folder this item belongs to (whose key seals it).
    pub vault: Option<String>,
    /// Every locked folder above it ([`Tree::scope_of`]): its lock scope,
    /// the locked context equal content is grouped in.
    #[serde(skip)]
    pub scope: Option<String>,
    /// Number of sibling versions (> 1 = concurrent edits not yet joined).
    pub siblings: usize,
    /// A merged entry ([`View::groups`]): the ids of its records, smallest
    /// (= `id`) first. Empty for an entry of one record.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// A board: the summary of its elements (the elements themselves stay in
    /// the document, [`crate::board::content`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<crate::board::Summary>,
}

impl ItemDoc {
    pub fn max_stamp(&self) -> &str {
        let m = max_stamp(&self.h, &[&self.tags, &self.folders]);
        self.elements.values().map(|e| e.h.as_str()).fold(m, Ord::max)
    }
    /// A stamp after everything this document holds.
    pub(crate) fn next_stamp(&self, c: &mut Clock, now_ms: u64) -> String {
        stamp(c, self.max_stamp(), now_ms)
    }
    pub fn tag_list(&self) -> Vec<String> {
        present(&self.tags)
    }
    /// Folder ids as written (may name folders that no longer exist).
    pub fn folder_list(&self) -> Vec<String> {
        present(&self.folders)
    }
    pub fn new(name: &str, file: FileInfo, c: &mut Clock, now_ms: u64) -> ItemDoc {
        let s = c.tick(now_ms);
        let mut d = ItemDoc { name: name.into(), file, ..Default::default() };
        d.h.insert("name".into(), s.clone());
        d.h.insert("file".into(), s);
        d
    }
    fn set_stamp(&mut self, key: &str, c: &mut Clock, now_ms: u64) {
        let s = stamp(c, self.max_stamp(), now_ms);
        self.h.insert(key.into(), s);
    }
    pub fn set_name(&mut self, v: &str, c: &mut Clock, now_ms: u64) {
        self.name = v.into();
        self.set_stamp("name", c, now_ms);
    }
    pub fn set_star(&mut self, v: u8, c: &mut Clock, now_ms: u64) {
        self.star = v.min(5);
        self.set_stamp("star", c, now_ms);
    }
    pub fn set_annotation(&mut self, v: &str, c: &mut Clock, now_ms: u64) {
        self.annotation = v.into();
        self.set_stamp("annotation", c, now_ms);
    }
    /// Set (or clear) the paper metadata; `Some` is tidied first.
    pub fn set_cite(&mut self, v: Option<crate::cite::Cite>, c: &mut Clock, now_ms: u64) {
        self.cite = v.map(|mut x| {
            x.tidy();
            x
        });
        self.set_stamp("cite", c, now_ms);
    }
    pub fn set_url(&mut self, v: &str, c: &mut Clock, now_ms: u64) {
        self.url = v.into();
        self.set_stamp("url", c, now_ms);
    }
    /// Move to (or out of) the trash.
    pub fn set_trashed(&mut self, on: bool, c: &mut Clock, now_ms: u64) {
        self.deleted = if on { now_ms.max(1) as i64 } else { 0 };
        self.set_stamp("deleted", c, now_ms);
    }
    /// Fill in the file of an address-only item.
    pub fn set_file(&mut self, f: FileInfo, c: &mut Clock, now_ms: u64) {
        self.file = f;
        self.set_stamp("file", c, now_ms);
    }
    /// Record the content hash of the file held (back-fill): the file group
    /// is written again with it, so hash and file cannot come from two writes.
    pub fn set_ch(&mut self, ch: &str, c: &mut Clock, now_ms: u64) {
        self.file.ch = ch.into();
        self.set_stamp("file", c, now_ms);
    }
    /// Record the shares of the palette already held (back-fill):
    /// the file group is written again, as by
    /// [`Self::set_ch`], but stamped just after the one it was read from, not
    /// "now". Nothing the user did changed, so the item's modified time stays,
    /// a trash that covers the content still does ([`crate::dedupe::covers`]),
    /// and a write of the file group made since, on a device not seen yet, wins.
    pub fn set_palette_w(&mut self, weights: Vec<u8>, c: &Clock) {
        self.file.palette_w = weights;
        let s = crate::hlc::just_after(self.h.get("file").map_or("", String::as_str), c.device());
        self.h.insert("file".into(), s);
    }
    /// Record the date taken read from the file held (back-fill): the file
    /// group is written again, as by [`Self::set_ch`], but stamped just after
    /// the one it was read from, not "now". Nothing the user did changed, so
    /// the item's modified time stays, a trash that covers the content still
    /// does ([`crate::dedupe::covers`]), and a write of the file group made
    /// since, on a device not seen yet, wins. `taken_off` is recorded only
    /// with a date (`taken` 0 clears it).
    pub fn set_taken(&mut self, taken: i64, taken_off: Option<i16>, c: &Clock) {
        self.file.taken = taken;
        self.file.taken_off = if taken == 0 { None } else { taken_off };
        let s = crate::hlc::just_after(self.h.get("file").map_or("", String::as_str), c.device());
        self.h.insert("file".into(), s);
    }
    pub fn add_tag(&mut self, t: &str, c: &mut Clock, now_ms: u64) {
        let s = stamp(c, self.max_stamp(), now_ms);
        self.tags.entry(t.into()).or_default().0 = s;
    }
    pub fn remove_tag(&mut self, t: &str, c: &mut Clock, now_ms: u64) {
        if self.tags.get(t).map_or(false, AddRem::present) {
            let s = stamp(c, self.max_stamp(), now_ms);
            self.tags.get_mut(t).unwrap().1 = Some(s);
        }
    }
    pub fn add_folder(&mut self, f: &str, c: &mut Clock, now_ms: u64) {
        let s = stamp(c, self.max_stamp(), now_ms);
        self.folders.entry(f.into()).or_default().0 = s;
    }
    pub fn remove_folder(&mut self, f: &str, c: &mut Clock, now_ms: u64) {
        if self.folders.get(f).map_or(false, AddRem::present) {
            let s = stamp(c, self.max_stamp(), now_ms);
            self.folders.get_mut(f).unwrap().1 = Some(s);
        }
    }
    pub fn view(&self, id: &str) -> ItemView {
        ItemView {
            id: id.into(),
            name: self.name.clone(),
            star: self.star,
            annotation: self.annotation.clone(),
            cite: self.cite.as_ref().map(crate::cite::Cite::shown),
            url: self.url.clone(),
            deleted: self.deleted,
            file: self.file.shown(),
            tags: self.tag_list(),
            folders: self.folder_list(),
            modified: ms_of(self.max_stamp()),
            vault: None,
            scope: None,
            siblings: 1,
            members: vec![],
            board: self.file.board.as_ref().map(|_| crate::board::summary(&self.elements)),
        }
    }
}

/// The merged item of a set of siblings (None for none). The result is a
/// valid plaintext: edit it and put it to join the siblings.
pub fn merge_item(sibs: &[(Dot, ItemDoc)]) -> Option<ItemDoc> {
    let s = sorted(sibs);
    if s.is_empty() {
        return None;
    }
    let mut out = ItemDoc::default();
    out.name = s[winner(&s, "name")].1.name.clone();
    out.star = s[winner(&s, "star")].1.star;
    out.annotation = s[winner(&s, "annotation")].1.annotation.clone();
    out.cite = s[winner(&s, "cite")].1.cite.clone();
    out.url = s[winner(&s, "url")].1.url.clone();
    out.deleted = s[winner(&s, "deleted")].1.deleted;
    out.file = s[winner(&s, "file")].1.file.clone();
    for (_, d) in &s {
        join_stamps(&mut out.h, &d.h);
        join_sets(&mut out.tags, &d.tags);
        join_sets(&mut out.folders, &d.folders);
        crate::board::join(&mut out.elements, &d.elements);
    }
    let docs: Vec<&ItemDoc> = s.iter().map(|(_, d)| d).collect();
    out.rest = join_rest(&docs, |k| &s[winner(&s, k)].1);
    out.h.retain(|_, v| !v.is_empty());
    Some(out)
}

/// The unknown fields ([`ItemDoc::rest`]) of the merge of `docs`: each
/// from the document `pick` gives for its stamp key, its own name when a
/// document stamps it and else `"file"`. A field absent there is absent.
pub(crate) fn join_rest<'a>(docs: &[&'a ItemDoc], pick: impl Fn(&str) -> &'a ItemDoc) -> BTreeMap<String, serde_json::Value> {
    let keys: BTreeSet<&String> = docs.iter().flat_map(|d| d.rest.keys()).collect();
    let mut out = BTreeMap::new();
    for k in keys {
        let own = docs.iter().any(|d| d.h.get(k).is_some_and(|s| !s.is_empty()));
        if let Some(v) = pick(if own { k } else { "file" }).rest.get(k) {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

// ---------------------------------------------------------------- folders

/// What is needed to check a folder password and derive its key (as in
/// `shared::FolderLock`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderLock {
    pub salt: String,
    pub iter: u32,
    pub check: String,
}

/// The sealed plaintext (library key) of a vault record, kind
/// [`crate::store::VAULT`]: one folder password as it was set. Written once
/// when a folder gets a password (or a new one), never changed or deleted
/// (§11): a version sealed under it by a device that had not yet seen the
/// password change, the unlock or the folder's deletion can always be opened
/// with that old password and re-sealed. Versions name it in `k`; the folder
/// names its current one in `lock`. The record id is the key id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultDoc {
    /// The folder this password was set on.
    pub folder: String,
    #[serde(flatten)]
    pub lock: FolderLock,
    pub created: i64,
}

/// The sealed plaintext of a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderDoc {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    pub created: i64,
    /// The vault record of the current folder password (None = not locked).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock: Option<String>,
    #[serde(rename = "_h")]
    pub h: Stamps,
}

impl FolderDoc {
    pub fn max_stamp(&self) -> &str {
        max_stamp(&self.h, &[])
    }
    pub fn new(name: &str, parent: Option<&str>, c: &mut Clock, now_ms: u64) -> FolderDoc {
        let s = c.tick(now_ms);
        let mut d = FolderDoc { name: name.into(), parent: parent.map(Into::into), created: now_ms as i64, ..Default::default() };
        d.h.insert("name".into(), s.clone());
        d.h.insert("parent".into(), s);
        d
    }
    fn set_stamp(&mut self, key: &str, c: &mut Clock, now_ms: u64) {
        let s = stamp(c, self.max_stamp(), now_ms);
        self.h.insert(key.into(), s);
    }
    pub fn set_name(&mut self, v: &str, c: &mut Clock, now_ms: u64) {
        self.name = v.into();
        self.set_stamp("name", c, now_ms);
    }
    pub fn set_color(&mut self, v: &str, c: &mut Clock, now_ms: u64) {
        self.color = v.into();
        self.set_stamp("color", c, now_ms);
    }
    /// Move under another folder (None = top level).
    pub fn set_parent(&mut self, p: Option<&str>, c: &mut Clock, now_ms: u64) {
        self.parent = p.map(Into::into);
        self.set_stamp("parent", c, now_ms);
    }
    /// Set, change or remove the folder password: `key` is the id of a new
    /// vault record written in the same commit (None = unlock). The caller
    /// re-seals the affected items in that commit too.
    pub fn set_lock(&mut self, key: Option<&str>, c: &mut Clock, now_ms: u64) {
        self.lock = key.map(Into::into);
        self.set_stamp("lock", c, now_ms);
    }
}

pub fn merge_folder(sibs: &[(Dot, FolderDoc)]) -> Option<FolderDoc> {
    let s = sorted(sibs);
    if s.is_empty() {
        return None;
    }
    let mut out = FolderDoc::default();
    out.name = s[winner(&s, "name")].1.name.clone();
    out.color = s[winner(&s, "color")].1.color.clone();
    out.parent = s[winner(&s, "parent")].1.parent.clone();
    out.lock = s[winner(&s, "lock")].1.lock.clone();
    out.created = s[0].1.created;
    for (_, d) in &s {
        join_stamps(&mut out.h, &d.h);
    }
    out.h.retain(|_, v| !v.is_empty());
    Some(out)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FolderView {
    pub id: String,
    pub name: String,
    pub color: String,
    /// Effective parent after the dangling and cycle rules (where it is shown).
    pub parent: Option<String>,
    /// The stored parent (None if it does not exist): what lock scope follows
    /// (VERIFY_FINDINGS C1: the cycle rule moves a folder on screen only).
    #[serde(skip)]
    pub raw_parent: Option<String>,
    pub created: i64,
    /// Vault record of the current folder password (the key id).
    pub lock: Option<String>,
    pub siblings: usize,
}

/// The folder tree as shown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Tree {
    pub folders: BTreeMap<String, FolderView>,
    /// Folders lifted to the top to break a cycle (tell the user once).
    pub lifted: Vec<String>,
}

impl Tree {
    /// Build the tree from merged folders: `id → (doc, sibling count)`.
    pub fn build(merged: &BTreeMap<String, (FolderDoc, usize)>) -> Tree {
        // A folder with an unsafe id is not part of the tree ([`safe_id`]).
        let merged: BTreeMap<&str, &(FolderDoc, usize)> = merged.iter().filter(|(id, _)| safe_id(id)).map(|(id, f)| (id.as_str(), f)).collect();
        let mut parent: BTreeMap<&str, Option<&str>> = BTreeMap::new();
        for (&id, (d, _)) in &merged {
            // A dangling parent (deleted folder) puts the folder at the top.
            let p = d.parent.as_deref().filter(|p| merged.contains_key(*p));
            parent.insert(id, p);
        }
        // Each folder has one parent, so cycles are disjoint simple loops and
        // fully determined by the graph: cutting one edge per loop removes
        // them all, whatever order they are found in.
        let mut lifted = vec![];
        let mut state: BTreeMap<&str, u8> = BTreeMap::new(); // 1 on path, 2 done
        for &start in merged.keys() {
            let mut path: Vec<&str> = vec![];
            let mut cur = Some(start);
            while let Some(c) = cur {
                match state.get(c) {
                    Some(2) => break,
                    Some(1) => {
                        let i = path.iter().position(|x| *x == c).unwrap();
                        let cyc = &path[i..];
                        let stamp_of = |f: &str| merged[f].0.h.get("parent").cloned().unwrap_or_default();
                        let cut: &str = cyc.iter().copied().max_by(|a, b| stamp_of(a).cmp(&stamp_of(b)).then(a.cmp(b))).unwrap();
                        lifted.push(cut.to_string());
                        parent.insert(cut, None);
                        break;
                    }
                    _ => {
                        state.insert(c, 1);
                        path.push(c);
                        cur = parent[c];
                    }
                }
            }
            for p in path {
                state.insert(p, 2);
            }
        }
        lifted.sort();
        let folders = merged
            .iter()
            .map(|(&id, (d, n))| {
                let v = FolderView {
                    id: id.into(),
                    name: d.name.clone(),
                    color: if safe_color(&d.color) { d.color.clone() } else { String::new() },
                    parent: parent[id].map(Into::into),
                    raw_parent: d.parent.clone().filter(|p| merged.contains_key(p.as_str())),
                    created: d.created,
                    lock: d.lock.clone(),
                    siblings: *n,
                };
                (id.to_string(), v)
            })
            .collect();
        Tree { folders, lifted }
    }

    pub fn children(&self, parent: Option<&str>) -> Vec<&FolderView> {
        self.folders.values().filter(|f| f.parent.as_deref() == parent).collect()
    }

    /// The folders above an item in these folders (themselves included), in
    /// order: its folders by id, each followed by its ancestors through the
    /// stored parent links, every folder visited once (so a cycle ends the
    /// walk). Lock scope follows these links, not the shown tree: the cycle
    /// rule lifts a folder on screen only and never takes it out of a lock
    /// (VERIFY_FINDINGS C1, Vault.lean `cycle_unlocks_example`).
    fn above(&self, folders: &[String]) -> Vec<&FolderView> {
        let mut fs: Vec<&String> = folders.iter().collect();
        fs.sort();
        let mut seen = BTreeSet::new();
        let mut out = vec![];
        for f in fs {
            let mut cur = self.folders.get(f.as_str());
            while let Some(fd) = cur {
                if !seen.insert(fd.id.as_str()) {
                    break;
                }
                out.push(fd);
                cur = fd.raw_parent.as_deref().and_then(|p| self.folders.get(p));
            }
        }
        out
    }

    /// The locked folder whose key an item is sealed with: the nearest
    /// locked folder above it ([`Tree::above`] order: its folders by id, each
    /// then upwards). One key seals; every lock above must be open to show it
    /// ([`Tree::locks_of`]).
    pub fn vault_of(&self, folders: &[String]) -> Option<String> {
        self.above(folders).into_iter().find(|f| f.lock.is_some()).map(|f| f.id.clone())
    }

    /// The key (vault record id) an item in these folders must be sealed
    /// with: the current password of [`Tree::vault_of`] (None = library key).
    pub fn key_of(&self, folders: &[String]) -> Option<String> {
        self.vault_of(folders).and_then(|f| self.folders.get(&f).and_then(|x| x.lock.clone()))
    }

    /// The lock scope of an item in these folders: the ids of every locked
    /// folder above it, sorted, joined (None: none). Equal content is grouped
    /// only within one scope (VERIFY_FINDINGS C2/C3).
    pub fn scope_of(&self, folders: &[String]) -> Option<String> {
        let mut ids: Vec<&str> = self.above(folders).into_iter().filter(|f| f.lock.is_some()).map(|f| f.id.as_str()).collect();
        ids.sort();
        (!ids.is_empty()).then(|| ids.join(","))
    }

    /// The current passwords of every locked folder above an item in these
    /// folders: all must be open for it to be shown (VERIFY_FINDINGS C2, C3:
    /// an item in two locked folders, or a locked folder inside another, is
    /// not shown with one of the keys only).
    pub fn locks_of(&self, folders: &[String]) -> BTreeSet<String> {
        self.above(folders).into_iter().filter_map(|f| f.lock.clone()).collect()
    }

    /// Current passwords of existing folders.
    pub fn current_keys(&self) -> BTreeSet<String> {
        self.folders.values().filter_map(|f| f.lock.clone()).collect()
    }
}

// ---------------------------------------------------------------- meta

/// A small record of independent fields (library name, password bundle …),
/// each with its own stamp.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MetaDoc {
    #[serde(rename = "_h")]
    pub h: Stamps,
    #[serde(flatten)]
    pub fields: BTreeMap<String, serde_json::Value>,
}

impl MetaDoc {
    pub fn get(&self, key: &str) -> Option<&serde_json::Value> {
        self.fields.get(key)
    }
    pub fn set(&mut self, key: &str, v: serde_json::Value, c: &mut Clock, now_ms: u64) {
        let s = stamp(c, max_stamp(&self.h, &[]), now_ms);
        self.fields.insert(key.into(), v);
        self.h.insert(key.into(), s);
    }
}

/// Merged meta record, and the fields where siblings disagreed (the losing
/// device shows a notice, e.g. for concurrent password changes).
pub fn merge_meta(sibs: &[(Dot, MetaDoc)]) -> Option<(MetaDoc, Vec<String>)> {
    let s = sorted(sibs);
    if s.is_empty() {
        return None;
    }
    let keys: BTreeSet<&String> = s.iter().flat_map(|(_, d)| d.fields.keys().chain(d.h.keys())).collect();
    let mut out = MetaDoc::default();
    let mut contested = vec![];
    for k in keys {
        let w = &s[winner(&s, k)].1;
        if let Some(v) = w.fields.get(k) {
            out.fields.insert(k.clone(), v.clone());
        }
        if s.iter().any(|(_, d)| d.fields.get(k) != w.fields.get(k)) {
            contested.push(k.clone());
        }
    }
    for (_, d) in &s {
        join_stamps(&mut out.h, &d.h);
    }
    out.h.retain(|_, v| !v.is_empty());
    Some((out, contested))
}

// ---------------------------------------------------------------- record kinds, library and devices

/// Record kinds the apps write (the store treats kinds as opaque; every kind
/// other than item, folder and vault is merged as a [`MetaDoc`]).
pub mod kind {
    pub const ITEM: &str = "i";
    pub const FOLDER: &str = "f";
    pub use crate::store::VAULT;
    /// The library record ([`super::LIBRARY`]): fields `name` and `keys`.
    pub const META: &str = "n";
    /// One per device (§5.3), id = the device id; fields as in [`super::DeviceDoc`].
    pub const DEVICE: &str = "d";
}

/// Id of the library record (kind [`kind::META`]). Fields: `name` (string)
/// and `keys` (`{salt, iter, wrapped_dk}`, the password bundle, §5.4: a
/// device that sees a newer one than its local copy adopts it).
pub const LIBRARY: &str = "library";

/// A device in the device list (§5.3), stored as the fields of a
/// [`MetaDoc`] of kind [`kind::DEVICE`] so each field merges on its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceDoc {
    pub name: String,
    /// `desktop` or `web`.
    pub kind: String,
    pub role: crate::wire::Role,
    /// When the device joined (ms).
    pub created: i64,
    /// A temporary device (the web app's public-PC mode):
    /// when it connected (ms). 0 = an ordinary device, and then the
    /// field is not written, so records without it are as before and an older
    /// app ignores it and keeps it.
    #[serde(skip_serializing_if = "is_zero")]
    pub temp: i64,
}

impl DeviceDoc {
    pub fn from_meta(m: &MetaDoc) -> DeviceDoc {
        serde_json::to_value(&m.fields).ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }
    /// `prev` with the fields that differ from `self` set (stamped).
    pub fn to_meta(&self, prev: &MetaDoc, c: &mut Clock, now_ms: u64) -> MetaDoc {
        let mut m = prev.clone();
        if let Ok(serde_json::Value::Object(o)) = serde_json::to_value(self) {
            for (k, v) in o {
                if m.get(&k) != Some(&v) {
                    m.set(&k, v, c, now_ms);
                }
            }
        }
        m
    }
}

// ---------------------------------------------------------------- locked folders (§3.4)

/// Every sibling can be opened with the library key or an opened key
/// (`open` holds vault record ids: the folder passwords entered). If not,
/// the record stays closed: the lock wins, even over a sibling sealed with
/// the library key.
pub fn readable(vers: &[Version], open: &BTreeSet<String>) -> bool {
    vers.iter().all(|x| x.k.as_ref().map_or(true, |k| open.contains(k)))
}

/// The keys (vault record ids) still needed to open every sibling.
pub fn missing_keys(vers: &[Version], open: &BTreeSet<String>) -> BTreeSet<String> {
    vers.iter().filter_map(|x| x.k.clone()).filter(|k| !open.contains(k)).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// Belongs to a locked folder that is not open.
    Hidden,
    Visible,
    /// Visible, and some sibling is sealed with another key than the one its
    /// folder now needs: the one automatic write. Seal the merged document
    /// with `key` (a vault record id; None = library key) and put it. The
    /// result has every version sealed with that key, so the condition
    /// cannot fire again.
    Reseal { key: Option<String> },
}

/// Access to an item whose siblings were all readable and merged; `key` is
/// [`Tree::key_of`] and `locks` [`Tree::locks_of`] of the merged folders,
/// `current` every folder's current password ([`Tree::current_keys`]).
///
/// Shown only if every lock above it is open (C2, C3). The automatic re-seal
/// goes towards a lock (to `key` when it is a folder password) whenever a
/// sibling has another key; away from locks (to the library key) only when
/// every key its siblings carry is no longer any folder's password, i.e. a
/// user removed or changed those locks (C1: a move, or the cycle rule, never
/// unlocks by itself).
pub fn access(vers: &[Version], key: Option<&str>, locks: &BTreeSet<String>, open: &BTreeSet<String>, current: &BTreeSet<String>) -> Access {
    if key.is_some_and(|k| !open.contains(k)) || locks.iter().any(|k| !open.contains(k)) {
        return Access::Hidden;
    }
    if !vers.iter().any(|x| x.k.as_deref() != key) {
        return Access::Visible;
    }
    match key {
        Some(k) => Access::Reseal { key: Some(k.into()) },
        None if vers.iter().all(|x| x.k.as_ref().is_none_or(|k| !current.contains(k))) => Access::Reseal { key: None },
        None => Access::Visible,
    }
}

impl Stamped for ItemDoc {
    fn stamps(&self) -> &Stamps {
        &self.h
    }
}
impl Stamped for FolderDoc {
    fn stamps(&self) -> &Stamps {
        &self.h
    }
}
impl Stamped for MetaDoc {
    fn stamps(&self) -> &Stamps {
        &self.h
    }
}

// ---------------------------------------------------------------- whole library

/// Decrypt and parse every version of a record. `open` returns the
/// plaintext of one version (None = cannot open).
pub fn decode<T: DeserializeOwned>(rec: &Record, open: &mut impl FnMut(&Record, &Version) -> Option<String>) -> Option<Vec<(Dot, T)>> {
    rec.vers.iter().map(|x| open(rec, x).and_then(|p| serde_json::from_str(&p).ok()).map(|d| (x.dot.clone(), d))).collect()
}

/// The library as one device shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// Merged meta records (kind other than `i` / `f`) by id.
    pub meta: BTreeMap<String, MetaDoc>,
    pub tree: Tree,
    pub items: BTreeMap<String, ItemView>,
    /// Items of a locked folder whose current password was not entered.
    pub hidden: BTreeSet<String>,
    /// Items sealed (in some sibling) with a folder password that is no
    /// longer current anywhere (changed, removed, or the folder deleted while
    /// another device was still writing with it), with the keys needed. Not
    /// broken: ask for the old password ([`View::vaults`] names the folder),
    /// open the key, and the item is re-sealed with its current key.
    pub needs_key: BTreeMap<String, BTreeSet<String>>,
    /// Items needing the one automatic re-seal, with the target key.
    pub reseal: BTreeMap<String, Option<String>>,
    /// Every folder password ever set, by key id (vault record id).
    pub vaults: BTreeMap<String, VaultDoc>,
    /// Records that could not be opened or parsed although their key is open.
    pub broken: BTreeSet<String>,
    /// Shown items with equal content: groups of two
    /// or more records, by representative id. `items` stays per record; what
    /// the user sees is [`View::entries`].
    pub groups: BTreeMap<String, crate::dedupe::Group>,
    /// Record id → representative id, for every member of `groups`.
    pub rep_of: BTreeMap<String, String>,
}

/// Merge the whole library. `open_keys` are the opened folder passwords
/// (vault record ids); the callback opens one version (the library key is
/// always available).
pub fn view(rep: &Replica, open_keys: &BTreeSet<String>, mut open: impl FnMut(&Record, &Version) -> Option<String>) -> View {
    let mut out = View::default();
    let mut folders = BTreeMap::new();
    let live = || rep.records().filter(|r| r.is_live() && safe_id(&r.id));
    for r in live().filter(|r| r.kind == VAULT) {
        // Written once, so one version; the smallest dot decides otherwise.
        match decode::<VaultDoc>(r, &mut open).and_then(|s| sorted(&s).into_iter().next()) {
            Some((_, d)) => {
                out.vaults.insert(r.id.clone(), d);
            }
            None => {
                out.broken.insert(r.id.clone());
            }
        }
    }
    for r in live().filter(|r| r.kind == "f") {
        match decode::<FolderDoc>(r, &mut open).and_then(|s| merge_folder(&s)) {
            Some(d) => {
                folders.insert(r.id.clone(), (d, r.vers.len()));
            }
            None => {
                out.broken.insert(r.id.clone());
            }
        }
    }
    out.tree = Tree::build(&folders);
    let current = out.tree.current_keys();
    // Member records (§13) are not part of the view: `member` reads them.
    for r in live().filter(|r| r.kind != "f" && r.kind != "i" && r.kind != VAULT && r.kind != MEMBER) {
        match decode::<MetaDoc>(r, &mut open).and_then(|s| merge_meta(&s)) {
            Some((d, _)) => {
                out.meta.insert(r.id.clone(), d);
            }
            None => {
                out.broken.insert(r.id.clone());
            }
        }
    }
    for r in live().filter(|r| r.kind == "i") {
        let missing = missing_keys(&r.vers, open_keys);
        if !missing.is_empty() {
            if missing.iter().any(|k| !out.vaults.contains_key(k)) {
                out.broken.insert(r.id.clone());
            } else if missing.iter().any(|k| current.contains(k)) {
                out.hidden.insert(r.id.clone());
            } else {
                out.needs_key.insert(r.id.clone(), missing);
            }
            continue;
        }
        let Some(doc) = decode::<ItemDoc>(r, &mut open).and_then(|s| merge_item(&s)) else {
            out.broken.insert(r.id.clone());
            continue;
        };
        let mut v = doc.view(&r.id);
        v.folders.retain(|f| out.tree.folders.contains_key(f));
        v.vault = out.tree.vault_of(&v.folders);
        v.scope = out.tree.scope_of(&v.folders);
        v.siblings = r.vers.len();
        match access(&r.vers, out.tree.key_of(&v.folders).as_deref(), &out.tree.locks_of(&v.folders), open_keys, &current) {
            Access::Hidden => {
                out.hidden.insert(r.id.clone());
                continue;
            }
            Access::Reseal { key } => {
                out.reseal.insert(r.id.clone(), key);
            }
            Access::Visible => {}
        }
        out.items.insert(r.id.clone(), v);
    }
    crate::dedupe::group_all(&mut out, &mut |id| rep.record(id).and_then(|r| decode::<ItemDoc>(r, &mut open)).and_then(|s| merge_item(&s)));
    out
}

// ---------------------------------------------------------------- incremental view

/// One live record's merge, kept for as long as its version set is the same
/// (a dot always names the same bytes, so the same set merges the same way).
#[derive(Clone, Debug)]
struct Entry {
    kind: String,
    /// `(dot, key id)` of every version, in the record's order.
    vers: Vec<(Dot, Option<String>)>,
    doc: Doc,
}

#[derive(Clone, Debug)]
enum Doc {
    /// A merged item: its folders as written (before the tree is applied),
    /// and `ItemDoc::view` of it unless that view is in `view.items` (then
    /// the shown copy, with these folders put back, is the base: one copy).
    /// Lighter than the document; edits decrypt again.
    Item { folders: Vec<String>, base: Option<ItemView> },
    Folder(FolderDoc),
    Meta(MetaDoc),
    Vault(VaultDoc),
    /// An item with versions under a key that was not open (not decoded).
    Closed,
    /// Could not be opened or parsed (tried again on every update).
    Broken,
}

fn vers_of(r: &Record) -> Vec<(Dot, Option<String>)> {
    r.vers.iter().map(|x| (x.dot.clone(), x.k.clone())).collect()
}

fn same_vers(e: &Entry, r: &Record) -> bool {
    e.vers.len() == r.vers.len() && e.vers.iter().zip(&r.vers).all(|((d, k), x)| *d == x.dot && *k == x.k)
}

/// What an update changed in [`Merger::view`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// First build: everything is new (`items` is not filled then).
    pub full: bool,
    /// Items whose place in `items`, `hidden`, `needs_key`, `reseal` or
    /// `broken` (or whose [`ItemView`]) changed.
    pub items: BTreeSet<String>,
    /// The folder tree or the vaults changed.
    pub tree: bool,
    /// Meta records (library, devices) changed, or a non-item record joined
    /// or left `broken`.
    pub meta: bool,
    /// Ids whose [`View::entry`] may have changed (a superset; not filled on
    /// the first build).
    pub entries: BTreeSet<String>,
    /// "Id X is now shown as id Y": an entry that is no longer shown because
    /// its records are now shown under another representative (selection and
    /// open views follow).
    pub replaced: BTreeMap<String, String>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        !self.full && !self.tree && !self.meta && self.items.is_empty() && self.entries.is_empty()
    }
}

/// [`view`], kept up to date record by record (P5). Each live record's merged
/// document is cached by its version set, so an update decrypts and parses
/// only records whose versions changed and re-derives only those items;
/// unless folders or vaults changed what items depend on (which folders exist,
/// their parents and locks, which vaults exist: then every item is placed
/// again from the cached documents, without decrypting) or the open keys
/// changed (then every record is checked again, and documents opened with
/// keys no longer open are dropped). The view always equals [`view`] of the same replica with the
/// same keys (the simulation checks this at every step).
#[derive(Clone, Debug, Default)]
pub struct Merger {
    entries: HashMap<String, Entry>,
    /// The open keys the view was built with (None before the first build).
    keys: Option<BTreeSet<String>>,
    view: View,
    /// Current folder passwords (`view.tree.current_keys()`).
    current: BTreeSet<String>,
    /// Records whose entry is `Broken`.
    retry: BTreeSet<String>,
    /// The content index behind `view.groups`.
    groups: crate::dedupe::Grouper,
}

impl Merger {
    pub fn new() -> Merger {
        Merger::default()
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    /// [`View::find`] by the content index (O(log n)). `scope`: the lock
    /// scope ([`Tree::scope_of`]) of the folders the file is added to.
    pub fn find(&self, scope: Option<&str>, ch: &str) -> Option<&str> {
        self.groups.first(&(scope.map(Into::into), ch.to_string())).and_then(|id| self.view.shown_as(id))
    }

    /// Records with a cached merge.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn current_entry(&self, r: &Record) -> Option<&Doc> {
        self.entries.get(&r.id).filter(|e| e.kind == r.kind && same_vers(e, r)).map(|e| &e.doc)
    }

    /// The merged file fields of item `r` if its cached merge is current.
    pub fn file(&self, r: &Record) -> Option<&FileInfo> {
        match self.current_entry(r) {
            Some(Doc::Item { base: Some(b), .. }) => Some(&b.file),
            Some(Doc::Item { base: None, .. }) => self.view.items.get(&r.id).map(|x| &x.file),
            _ => None,
        }
    }

    /// The cached merged folder of `r` if it is current.
    pub fn folder(&self, r: &Record) -> Option<&FolderDoc> {
        match self.current_entry(r) {
            Some(Doc::Folder(d)) => Some(d),
            _ => None,
        }
    }

    /// The cached merged meta record of `r` if it is current.
    pub fn meta(&self, r: &Record) -> Option<&MetaDoc> {
        match self.current_entry(r) {
            Some(Doc::Meta(d)) => Some(d),
            _ => None,
        }
    }

    /// Bring the view up to date. `ids`: the records changed since the last
    /// update (what `commit`, `apply_delta` and `apply_full` report); None
    /// checks every record (cheap for unchanged ones: their version sets are
    /// compared, nothing is decrypted). Other open keys than last time also
    /// check every record. `open` opens one version (as for [`view`]).
    pub fn update<'a>(&mut self, rep: &Replica, ids: Option<&mut dyn Iterator<Item = &'a str>>, open_keys: &BTreeSet<String>, mut open: impl FnMut(&Record, &Version) -> Option<String>) -> Changes {
        let first = self.keys.is_none();
        let rekeyed = !first && self.keys.as_ref() != Some(open_keys);
        let mut ch = Changes { full: first, ..Default::default() };
        if rekeyed {
            // Forget what keys no longer open had opened.
            self.entries.retain(|_, e| e.vers.iter().all(|(_, k)| k.as_ref().map_or(true, |k| open_keys.contains(k))));
        }
        self.keys = Some(open_keys.clone());
        let mut touched: Vec<(String, Kind)> = vec![];
        let mut gone: Vec<(String, Kind)> = vec![];
        match ids {
            Some(list) if !first && !rekeyed => {
                let mut seen = BTreeSet::new();
                let retry: Vec<String> = self.retry.iter().cloned().collect();
                for id in list.map(str::to_string).chain(retry) {
                    if !seen.insert(id.clone()) {
                        continue;
                    }
                    match rep.record(&id).filter(|r| r.is_live()) {
                        Some(r) => {
                            if self.ingest(r, open_keys, &mut open) {
                                touched.push((id, Kind::of(&r.kind)));
                            }
                        }
                        None => {
                            if let Some(e) = self.entries.remove(&id) {
                                gone.push((id, Kind::of(&e.kind)));
                            }
                        }
                    }
                }
            }
            _ => {
                self.entries.retain(|id, e| {
                    let live = rep.record(id).is_some_and(|r| r.is_live());
                    if !live {
                        gone.push((id.clone(), Kind::of(&e.kind)));
                    }
                    live
                });
                for r in rep.records().filter(|r| r.is_live()) {
                    if self.ingest(r, open_keys, &mut open) {
                        touched.push((r.id.clone(), Kind::of(&r.kind)));
                    }
                }
            }
        }
        for (id, _) in &gone {
            self.retry.remove(id);
        }
        let changed = || touched.iter().chain(gone.iter());
        // Every item is placed again on the first build, with other keys, or
        // when the tree changed in a way items depend on.
        let mut reshaped = first || rekeyed;
        if first || changed().any(|(_, k)| matches!(k, Kind::Folder | Kind::Vault)) {
            let vaults: BTreeMap<String, VaultDoc> = self.entries.iter().filter_map(|(id, e)| if let Doc::Vault(d) = &e.doc { Some((id.clone(), d.clone())) } else { None }).collect();
            let folders: BTreeMap<String, (FolderDoc, usize)> = self.entries.iter().filter_map(|(id, e)| if let Doc::Folder(d) = &e.doc { Some((id.clone(), (d.clone(), e.vers.len()))) } else { None }).collect();
            let t = Tree::build(&folders);
            ch.tree = t != self.view.tree || vaults != self.view.vaults;
            // Items depend on which folders exist, their parents and locks, and
            // which vaults exist; not on names or colours.
            let same = t.folders.values().map(|f| (&f.id, &f.parent, &f.raw_parent, &f.lock)).eq(self.view.tree.folders.values().map(|f| (&f.id, &f.parent, &f.raw_parent, &f.lock))) && vaults.keys().eq(self.view.vaults.keys());
            reshaped |= !same;
            self.view.tree = t;
            self.view.vaults = vaults;
            self.current = self.view.tree.current_keys();
        }
        // Non-item records: `meta` and `broken`.
        let others: Vec<String> = changed().filter(|(_, k)| *k != Kind::Item).map(|(id, _)| id.clone()).collect();
        for id in others {
            ch.meta |= place_other(&mut self.view, &id, self.entries.get(&id));
        }
        // Items.
        let Merger { entries, view, current, .. } = self;
        let stale: Vec<String> = if rekeyed {
            // Ids the view still names that have no entry any more.
            view.items.keys().chain(view.hidden.iter()).chain(view.needs_key.keys()).chain(view.reseal.keys()).chain(view.broken.iter()).filter(|id| !entries.contains_key(*id)).cloned().collect()
        } else {
            vec![]
        };
        let mut moved = |id: &str, e: Option<&mut Entry>, ch: &mut Changes| {
            if place_item(view, current, id, e, open_keys) && !first {
                ch.items.insert(id.to_string());
            }
        };
        if reshaped {
            for (id, e) in entries.iter_mut().filter(|(_, e)| e.kind == "i") {
                moved(id, Some(e), &mut ch);
            }
            for (id, k) in &gone {
                if *k == Kind::Item {
                    moved(id, None, &mut ch);
                }
            }
            for id in &stale {
                moved(id, None, &mut ch);
            }
        } else {
            for (id, k) in changed() {
                if *k == Kind::Item {
                    moved(id, entries.get_mut(id), &mut ch);
                }
            }
        }
        // Equal content: regroup what moved or was decoded again.
        let mut ids: BTreeSet<String> = ch.items.clone();
        ids.extend(changed().filter(|(_, k)| *k == Kind::Item).map(|(id, _)| id.clone()));
        let (e, r) = self.groups.update(&mut self.view, rep, ids, first, &mut open);
        if !first {
            ch.entries = e;
            ch.replaced = r;
        }
        ch
    }


    /// Decrypt and merge a live record unless its cached merge is current.
    /// Returns whether its entry changed.
    fn ingest(&mut self, r: &Record, open_keys: &BTreeSet<String>, open: &mut impl FnMut(&Record, &Version) -> Option<String>) -> bool {
        if r.kind == MEMBER || !safe_id(&r.id) {
            return false;
        }
        let was_broken = match self.current_entry(r) {
            Some(Doc::Broken) => true,
            Some(Doc::Closed) if readable(&r.vers, open_keys) => false,
            Some(_) => return false,
            None => false,
        };
        let doc = match r.kind.as_str() {
            VAULT => decode::<VaultDoc>(r, open).and_then(|s| sorted(&s).into_iter().next()).map(|(_, d)| Doc::Vault(d)),
            "f" => decode::<FolderDoc>(r, open).and_then(|s| merge_folder(&s)).map(Doc::Folder),
            "i" if !readable(&r.vers, open_keys) => Some(Doc::Closed),
            "i" => decode::<ItemDoc>(r, open).and_then(|s| merge_item(&s)).map(|d| {
                let v = d.view(&r.id);
                Doc::Item { folders: v.folders.clone(), base: Some(v) }
            }),
            _ => decode::<MetaDoc>(r, open).and_then(|s| merge_meta(&s)).map(|(d, _)| Doc::Meta(d)),
        }
        .unwrap_or(Doc::Broken);
        let broken = matches!(doc, Doc::Broken);
        if broken {
            self.retry.insert(r.id.clone());
        } else {
            self.retry.remove(&r.id);
        }
        self.entries.insert(r.id.clone(), Entry { kind: r.kind.clone(), vers: vers_of(r), doc });
        !(was_broken && broken)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Item,
    Folder,
    Vault,
    Other,
}

impl Kind {
    fn of(k: &str) -> Kind {
        match k {
            "i" => Kind::Item,
            "f" => Kind::Folder,
            VAULT => Kind::Vault,
            _ => Kind::Other,
        }
    }
}

/// Put a non-item record in `meta` / `broken` as [`view`] does. Returns
/// whether anything moved.
fn place_other(v: &mut View, id: &str, e: Option<&Entry>) -> bool {
    let before = (v.meta.remove(id), v.broken.remove(id));
    match e {
        Some(Entry { doc: Doc::Meta(d), .. }) => {
            v.meta.insert(id.to_string(), d.clone());
        }
        Some(Entry { doc: Doc::Broken, kind, .. }) if kind != "i" => {
            v.broken.insert(id.to_string());
        }
        _ => {}
    }
    (before.0.as_ref(), before.1) != (v.meta.get(id), v.broken.contains(id))
}

/// Where [`view`] puts an item.
#[derive(PartialEq)]
enum Place {
    Gone,
    Shown(ItemView, Option<Option<String>>),
    Hidden,
    NeedsKey(BTreeSet<String>),
    Broken,
}

/// Put an item where [`view`] puts it (`e` None: no live record). Returns
/// whether anything moved; an item whose place is unchanged is not touched.
fn place_item(v: &mut View, current: &BTreeSet<String>, id: &str, e: Option<&mut Entry>, open_keys: &BTreeSet<String>) -> bool {
    let new = match e.filter(|e| e.kind == "i") {
        None => Place::Gone,
        Some(e) => {
            let missing: BTreeSet<String> = e.vers.iter().filter_map(|(_, k)| k.clone()).filter(|k| !open_keys.contains(k)).collect();
            if !missing.is_empty() {
                // (Not for a merged item, whose keys were open; but keep its base.)
                if let Doc::Item { folders, base: base @ None } = &mut e.doc {
                    *base = v.items.get(id).map(|x| ItemView { folders: folders.clone(), vault: None, siblings: 1, ..x.clone() });
                }
                if missing.iter().any(|k| !v.vaults.contains_key(k)) {
                    Place::Broken
                } else if missing.iter().any(|k| current.contains(k)) {
                    Place::Hidden
                } else {
                    Place::NeedsKey(missing)
                }
            } else if let Doc::Item { folders, base } = &mut e.doc {
                let mut iv = match base.take() {
                    Some(b) => b,
                    None => match v.items.get(id) {
                        Some(x) => ItemView { folders: folders.clone(), vault: None, siblings: 1, ..x.clone() },
                        None => return place(v, id, Place::Broken), // cannot happen: shown or kept
                    },
                };
                iv.folders.retain(|f| v.tree.folders.contains_key(f));
                iv.vault = v.tree.vault_of(&iv.folders);
                iv.scope = v.tree.scope_of(&iv.folders);
                iv.siblings = e.vers.len();
                let key = v.tree.key_of(&iv.folders);
                let vers: Vec<Version> = e.vers.iter().map(|(d, k)| Version { dot: d.clone(), v: String::new(), k: k.clone(), e: 0, ef: String::new() }).collect();
                match access(&vers, key.as_deref(), &v.tree.locks_of(&iv.folders), open_keys, current) {
                    Access::Hidden => {
                        // Not shown: keep the base here.
                        *base = Some(ItemView { folders: folders.clone(), vault: None, siblings: 1, ..iv });
                        Place::Hidden
                    }
                    Access::Reseal { key } => Place::Shown(iv, Some(key)),
                    Access::Visible => Place::Shown(iv, None),
                }
            } else {
                Place::Broken
            }
        }
    };
    place(v, id, new)
}

/// Move an item to `new` unless it is there already. Returns whether it moved.
fn place(v: &mut View, id: &str, new: Place) -> bool {
    let same = match &new {
        Place::Gone => !v.items.contains_key(id) && !v.hidden.contains(id) && !v.needs_key.contains_key(id) && !v.broken.contains(id),
        Place::Shown(iv, r) => v.items.get(id) == Some(iv) && v.reseal.get(id) == r.as_ref(),
        Place::Hidden => v.hidden.contains(id),
        Place::NeedsKey(m) => v.needs_key.get(id) == Some(m),
        Place::Broken => v.broken.contains(id),
    };
    if same {
        return false;
    }
    v.items.remove(id);
    v.hidden.remove(id);
    v.needs_key.remove(id);
    v.reseal.remove(id);
    v.broken.remove(id);
    match new {
        Place::Gone => {}
        Place::Shown(iv, r) => {
            if let Some(k) = r {
                v.reseal.insert(id.to_string(), k);
            }
            v.items.insert(id.to_string(), iv);
        }
        Place::Hidden => {
            v.hidden.insert(id.to_string());
        }
        Place::NeedsKey(m) => {
            v.needs_key.insert(id.to_string(), m);
        }
        Place::Broken => {
            v.broken.insert(id.to_string());
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(dev: &str, n: u64) -> Dot {
        Dot::new(dev, n)
    }

    fn base(c: &mut Clock) -> ItemDoc {
        let mut x = ItemDoc::new("cat", FileInfo { ext: "jpg".into(), size: 10, fk: "k1".into(), ..Default::default() }, c, 100);
        x.add_tag("a", c, 100);
        x.add_tag("b", c, 100);
        x.add_folder("F", c, 100);
        x
    }

    #[test]
    fn fields_take_the_larger_stamp() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let x = base(&mut ca);
        let mut a = x.clone();
        let mut b = x.clone();
        a.set_name("renamed", &mut ca, 200);
        b.set_star(4, &mut cb, 150);
        let m = merge_item(&[(d("A", 2), a.clone()), (d("B", 1), b.clone())]).unwrap();
        assert_eq!((m.name.as_str(), m.star), ("renamed", 4), "A renamed, B rated: both stay");
        assert_eq!(m, merge_item(&[(d("B", 1), b), (d("A", 2), a)]).unwrap(), "order-free");
        // The same field: the larger stamp wins even if its wall clock is behind,
        // as long as it saw the other edit.
        let mut c1 = x.clone();
        c1.set_name("one", &mut ca, 500);
        let mut c2 = c1.clone();
        c2.set_name("two", &mut cb, 10);
        assert_eq!(merge_item(&[(d("A", 3), c1), (d("B", 2), c2)]).unwrap().name, "two");
    }

    #[test]
    fn sets_add_wins_ties_and_elements_merge_independently() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let x = base(&mut ca);
        let mut a = x.clone();
        let mut b = x.clone();
        a.add_tag("c", &mut ca, 300);
        b.remove_tag("a", &mut cb, 300);
        let m = merge_item(&[(d("A", 2), a), (d("B", 1), b)]).unwrap();
        assert_eq!(m.tag_list(), ["b", "c"], "A added a tag, B removed another: both apply");
        // Remove and re-add concurrently: re-add stamped later wins; an equal stamp is an add.
        let mut e = AddRem("5".into(), Some("5".into()));
        assert!(e.present());
        e.join(&AddRem("4".into(), Some("6".into())));
        assert!(!e.present());
        // Folder membership: remove from F vs add to G.
        let (mut a, mut b) = (x.clone(), x.clone());
        a.remove_folder("F", &mut ca, 400);
        b.add_folder("G", &mut cb, 400);
        assert_eq!(merge_item(&[(d("A", 2), a), (d("B", 1), b)]).unwrap().folder_list(), ["G"]);
    }

    /// A concurrent add and remove of the same tag or folder is decided by
    /// the larger stamp, like a field. The add does not win just for being concurrent.
    #[test]
    fn sets_concurrent_add_and_remove_later_stamp_wins() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let x = base(&mut ca);
        // A takes tag "a" off and puts it back at 300; B, not having seen either,
        // takes it off at 400. The later remove wins on both orders.
        let mut a = x.clone();
        a.remove_tag("a", &mut ca, 200);
        a.add_tag("a", &mut ca, 300);
        let mut b = x.clone();
        b.remove_tag("a", &mut cb, 400);
        let m = merge_item(&[(d("A", 3), a.clone()), (d("B", 1), b.clone())]).unwrap();
        assert_eq!(m.tag_list(), ["b"], "a later concurrent remove beats the add");
        assert_eq!(m, merge_item(&[(d("B", 1), b), (d("A", 3), a)]).unwrap(), "order-free");
        // The other way round: the re-add is stamped later, so it stays.
        let mut a = x.clone();
        a.remove_tag("a", &mut ca, 200);
        a.add_tag("a", &mut ca, 500);
        let mut b = x.clone();
        b.remove_tag("a", &mut cb, 400);
        assert_eq!(merge_item(&[(d("A", 3), a), (d("B", 1), b)]).unwrap().tag_list(), ["a", "b"]);
        // Folder membership follows the same rule.
        let mut a = x.clone();
        a.remove_folder("F", &mut ca, 600);
        a.add_folder("F", &mut ca, 700);
        let mut b = x.clone();
        b.remove_folder("F", &mut cb, 800);
        assert!(merge_item(&[(d("A", 3), a), (d("B", 1), b)]).unwrap().folder_list().is_empty());
    }

    #[test]
    fn file_group_smallest_dot_or_later_fill() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let x = ItemDoc::new("link", FileInfo::default(), &mut ca, 100);
        let mut filled = x.clone();
        filled.set_file(FileInfo { ext: "png".into(), fk: "k".into(), size: 5, ..Default::default() }, &mut cb, 200);
        let mut edited = x.clone();
        edited.set_name("other", &mut ca, 300);
        // The fill has the larger dot but the later file stamp: it wins.
        let m = merge_item(&[(d("A", 1), edited), (d("B", 9), filled)]).unwrap();
        assert_eq!((m.file.ext.as_str(), m.name.as_str()), ("png", "other"));
        // No stamps at all: the smallest dot decides.
        let p = ItemDoc { file: FileInfo { ext: "p".into(), ..Default::default() }, ..Default::default() };
        let q = ItemDoc { file: FileInfo { ext: "q".into(), ..Default::default() }, ..Default::default() };
        assert_eq!(merge_item(&[(d("b", 1), q), (d("a", 5), p)]).unwrap().file.ext, "p");
    }

    #[test]
    fn trash_is_a_field() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let x = base(&mut ca);
        let mut a = x.clone();
        a.set_trashed(true, &mut ca, 500);
        let mut b = x.clone();
        b.set_name("n", &mut cb, 600);
        let m = merge_item(&[(d("A", 2), a), (d("B", 1), b)]).unwrap();
        assert!(m.deleted > 0 && m.name == "n");
    }

    fn folders(list: &[(&str, Option<&str>, &str)]) -> BTreeMap<String, (FolderDoc, usize)> {
        list.iter()
            .map(|(id, p, ps)| {
                let mut f = FolderDoc { name: id.to_string(), parent: p.map(Into::into), ..Default::default() };
                f.h.insert("parent".into(), ps.to_string());
                (id.to_string(), (f, 1))
            })
            .collect()
    }

    #[test]
    fn tree_cycles_and_dangling_parents() {
        // A: X under Y, B: Y under X → the later parent stamp goes to the top.
        let t = Tree::build(&folders(&[("X", Some("Y"), "2"), ("Y", Some("X"), "1")]));
        assert_eq!(t.folders["X"].parent, None);
        assert_eq!(t.folders["Y"].parent.as_deref(), Some("X"));
        assert_eq!(t.lifted, ["X"]);
        // A 3-cycle with a tail, a self loop, and a separate tree.
        let t = Tree::build(&folders(&[
            ("a", Some("b"), "5"),
            ("b", Some("c"), "9"),
            ("c", Some("a"), "1"),
            ("tail", Some("a"), "7"),
            ("s", Some("s"), "3"),
            ("r", None, "1"),
            ("r1", Some("r"), "1"),
        ]));
        assert_eq!(t.lifted, ["b", "s"]);
        assert_eq!(t.folders["a"].parent.as_deref(), Some("b"));
        assert_eq!(t.folders["tail"].parent.as_deref(), Some("a"));
        assert_eq!(t.folders["r1"].parent.as_deref(), Some("r"));
        // Folder deleted while someone created a sub-folder in it: the
        // sub-folder shows at the top.
        let t = Tree::build(&folders(&[("child", Some("gone"), "1")]));
        assert_eq!(t.folders["child"].parent, None);
        assert!(t.lifted.is_empty());
    }

    #[test]
    fn folder_fields_and_lock() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let f = FolderDoc::new("Trips", None, &mut ca, 1);
        let (mut a, mut b) = (f.clone(), f.clone());
        a.set_name("Travel", &mut ca, 5);
        b.set_color("#ff0000", &mut cb, 5);
        b.set_lock(Some("e1"), &mut cb, 6);
        let m = merge_folder(&[(d("A", 2), a), (d("B", 1), b)]).unwrap();
        assert_eq!((m.name.as_str(), m.color.as_str()), ("Travel", "#ff0000"));
        assert!(m.lock.is_some());
        let mut u = m.clone();
        u.set_lock(None, &mut ca, 9);
        assert!(u.lock.is_none());
    }

    #[test]
    fn meta_reports_contested_fields() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let mut a = MetaDoc::default();
        a.set("name", "Lib".into(), &mut ca, 1);
        let mut b = a.clone();
        a.set("wrapped_dk", "AAA".into(), &mut ca, 5);
        b.set("wrapped_dk", "BBB".into(), &mut cb, 6);
        let (m, contested) = merge_meta(&[(d("A", 2), a), (d("B", 2), b)]).unwrap();
        assert_eq!(m.get("wrapped_dk").unwrap(), "BBB");
        assert_eq!(m.get("name").unwrap(), "Lib");
        assert_eq!(contested, ["wrapped_dk"]);
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<MetaDoc>(&json).unwrap(), m);
    }

    #[test]
    fn device_doc_fields_merge_on_their_own() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let d = DeviceDoc { name: "PC".into(), kind: "desktop".into(), role: crate::wire::Role::Archive, created: 5, temp: 0 };
        let m = d.to_meta(&MetaDoc::default(), &mut ca, 1);
        assert_eq!(DeviceDoc::from_meta(&m), d);
        let a = DeviceDoc { name: "Office PC".into(), ..d.clone() }.to_meta(&m, &mut ca, 2);
        let b = DeviceDoc { role: crate::wire::Role::Cache, ..d.clone() }.to_meta(&m, &mut cb, 2);
        assert_eq!(b.h.len(), 4, "only changed fields get a new stamp");
        let (j, _) = merge_meta(&[(d_("A", 2), a), (d_("B", 2), b)]).unwrap();
        let j = DeviceDoc::from_meta(&j);
        assert_eq!((j.name.as_str(), j.role), ("Office PC", crate::wire::Role::Cache));
    }

    #[test]
    fn device_doc_temp_is_optional_and_kept() {
        let mut c = Clock::new("A");
        let d = DeviceDoc { name: "PC".into(), kind: "web".into(), role: crate::wire::Role::Cache, created: 5, temp: 0 };
        // Not temporary: no field at all (the record is as before).
        let m = d.to_meta(&MetaDoc::default(), &mut c, 1);
        assert!(!m.fields.contains_key("temp") && !m.h.contains_key("temp"));
        assert_eq!(DeviceDoc::from_meta(&m).temp, 0);
        let t = DeviceDoc { temp: 7, ..d.clone() }.to_meta(&m, &mut c, 2);
        assert_eq!(t.get("temp"), Some(&serde_json::json!(7)));
        // A writer that does not know or does not set it (a rename) keeps it.
        let r = DeviceDoc { name: "Other".into(), ..d }.to_meta(&t, &mut c, 3);
        assert_eq!((DeviceDoc::from_meta(&r).temp, DeviceDoc::from_meta(&r).name.as_str()), (7, "Other"));
    }
    fn d_(dev: &str, n: u64) -> Dot {
        Dot::new(dev, n)
    }

    #[test]
    fn locked_folder_rules() {
        let v = |n: u64, k: Option<&str>| Version { dot: d("A", n), v: String::new(), k: k.map(Into::into), e: 0, ef: String::new() };
        let none = BTreeSet::new();
        let open: BTreeSet<String> = ["V".to_string()].into();
        // Lock wins: one sibling sealed for V hides the item without V's key.
        assert!(!readable(&[v(1, None), v(2, Some("V"))], &none));
        assert!(readable(&[v(1, None), v(2, Some("V"))], &open));
        let lv: BTreeSet<String> = ["V".to_string()].into();
        let cur = lv.clone();
        // Belongs to V but all siblings sealed with DK: hidden without the key…
        assert_eq!(access(&[v(1, None)], Some("V"), &lv, &none, &cur), Access::Hidden);
        // …and re-sealed once by a device that has it (towards a lock).
        assert_eq!(access(&[v(1, None), v(2, Some("V"))], Some("V"), &lv, &open, &cur), Access::Reseal { key: Some("V".into()) });
        assert_eq!(access(&[v(3, Some("V"))], Some("V"), &lv, &open, &cur), Access::Visible);
        // Sealed for V, no longer under it, and V removed by a user (not any
        // folder's password now): back to the library key.
        assert_eq!(access(&[v(3, Some("V"))], None, &none, &open, &none), Access::Reseal { key: None });
        // But V is still a folder's password (the item was moved out, or the
        // cycle rule lifted its folder): no automatic re-seal away (C1).
        assert_eq!(access(&[v(3, Some("V"))], None, &none, &open, &cur), Access::Visible);
        assert_eq!(access(&[v(3, None)], None, &none, &none, &none), Access::Visible);
        // Two locks above (C2, C3): both must be open; sealed with one.
        let both: BTreeSet<String> = ["V".to_string(), "W".to_string()].into();
        assert_eq!(access(&[v(4, Some("V"))], Some("V"), &both, &open, &both), Access::Hidden);
        let all: BTreeSet<String> = both.clone();
        assert_eq!(access(&[v(4, Some("V"))], Some("V"), &both, &all, &both), Access::Visible);
    }

    fn folder(parent: Option<&str>, lock: Option<&str>, stamp: &str) -> FolderDoc {
        let mut d = FolderDoc::default();
        d.parent = parent.map(Into::into);
        d.lock = lock.map(Into::into);
        d.h.insert("parent".into(), stamp.to_string());
        d
    }

    /// VERIFY_FINDINGS C1–C3 on the tree (Vault.lean `cycle_unlocks_example`,
    /// `two_locks_counterexample`, `nested_counterexample`).
    #[test]
    fn lock_scope_follows_stored_parents_and_every_lock() {
        // C1: 1 is locked (K10); G=2 moved into 1 while 1 was moved into 2.
        // The cycle rule lifts 2 on screen; its items stay under 1's lock.
        let mut m = BTreeMap::new();
        m.insert("1".to_string(), (folder(Some("2"), Some("k10"), "0000000000000001a"), 1));
        m.insert("2".to_string(), (folder(Some("1"), None, "0000000000000002a"), 1));
        let t = Tree::build(&m);
        assert_eq!(t.lifted, ["2"]);
        assert_eq!(t.folders["2"].parent, None, "shown at the top");
        assert_eq!(t.key_of(&["2".to_string()]).as_deref(), Some("k10"), "still sealed with the lock above it");
        assert_eq!(t.locks_of(&["2".to_string()]), ["k10".to_string()].into());
        // C2: an item in two locked folders needs both keys.
        let mut m = BTreeMap::new();
        m.insert("1".to_string(), (folder(None, Some("k10"), "1"), 1));
        m.insert("2".to_string(), (folder(None, Some("k20"), "1"), 1));
        let t = Tree::build(&m);
        let fs = ["1".to_string(), "2".to_string()];
        assert_eq!(t.key_of(&fs).as_deref(), Some("k10"), "one key seals");
        assert_eq!(t.locks_of(&fs), ["k10".to_string(), "k20".to_string()].into());
        // C3: a locked folder inside a locked folder: both.
        let mut m = BTreeMap::new();
        m.insert("1".to_string(), (folder(None, Some("k10"), "1"), 1));
        m.insert("2".to_string(), (folder(Some("1"), Some("k20"), "1"), 1));
        let t = Tree::build(&m);
        assert_eq!(t.key_of(&["2".to_string()]).as_deref(), Some("k20"), "the nearest seals");
        assert_eq!(t.locks_of(&["2".to_string()]), ["k10".to_string(), "k20".to_string()].into());
        // A cycle of three with no lock ends (each folder visited once).
        let mut m = BTreeMap::new();
        m.insert("a".to_string(), (folder(Some("b"), None, "1"), 1));
        m.insert("b".to_string(), (folder(Some("c"), None, "2"), 1));
        m.insert("c".to_string(), (folder(Some("a"), None, "3"), 1));
        let t = Tree::build(&m);
        assert_eq!((t.key_of(&["a".to_string()]), t.locks_of(&["a".to_string()]).len()), (None, 0));
    }

    #[test]
    fn item_doc_wire_form() {
        let mut c = Clock::new("A");
        let x = base(&mut c);
        let json = serde_json::to_string(&x).unwrap();
        assert!(json.contains("\"_h\"") && json.contains("\"_tags\":{\"a\":[") && json.contains("null]") && json.contains("\"ext\":\"jpg\""));
        assert_eq!(serde_json::from_str::<ItemDoc>(&json).unwrap(), x);
    }

    /// A newer app's item: `mood`, a field of its own (stamped in `_h`), and
    /// `depth`, a field of the file group (no stamp of its own).
    fn newer(mood: &str, mood_at: &str, depth: u32, file_at: &str) -> ItemDoc {
        let mut v = serde_json::json!({"name": "x", "ext": "png", "added": 1, "_h": {"name": "0", "file": file_at, "mood": mood_at}});
        v["mood"] = mood.into();
        v["depth"] = depth.into();
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn unknown_item_fields_are_kept_and_merge_by_their_stamp_or_the_file_group() {
        let d = newer("calm", "5", 16, "3");
        assert_eq!(d.rest.keys().collect::<Vec<_>>(), ["depth", "mood"]);
        assert_eq!((d.file.ext.as_str(), d.name.as_str()), ("png", "x"), "known fields are not in `rest`");
        // Written back after the known fields, and read again as they were.
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.ends_with(r#""_h":{"file":"3","mood":"5","name":"0"},"depth":16,"mood":"calm"}"#), "{json}");
        assert_eq!(serde_json::to_string(&serde_json::from_str::<ItemDoc>(&json).unwrap()).unwrap(), json);
        // An edit here keeps them.
        let mut e = merge_item(&[(Dot::new("A", 1), d.clone())]).unwrap();
        e.set_name("y", &mut Clock::new("B"), 10);
        assert_eq!(e.rest, d.rest);
        // A field with its own stamp: the larger stamp; a file field: the file group's winner.
        let (x, y) = (newer("calm", "5", 16, "3"), newer("wild", "4", 32, "6"));
        let m = merge_item(&[(Dot::new("A", 1), x.clone()), (Dot::new("B", 1), y.clone())]).unwrap();
        assert_eq!((&m.rest["mood"], &m.rest["depth"], m.file.ext.as_str()), (&serde_json::json!("calm"), &serde_json::json!(32), "png"));
        let n = merge_item(&[(Dot::new("B", 1), y.clone()), (Dot::new("A", 1), x.clone())]).unwrap();
        assert_eq!(serde_json::to_string(&n).unwrap(), serde_json::to_string(&m).unwrap());
        // The winner without the field (an older app rewrote the file group): it is gone with the group.
        let mut old = y.clone();
        old.rest.clear();
        let m = merge_item(&[(Dot::new("A", 1), x.clone()), (Dot::new("B", 1), old)]).unwrap();
        assert_eq!(m.rest.keys().collect::<Vec<_>>(), ["mood"]);
        // An entry of two records: the representative's file fields; an
        // edit of the entry keeps each member's own.
        let m = crate::dedupe::merge_entry(&[("r2", &y), ("r1", &x)]).unwrap();
        assert_eq!((&m.rest["mood"], &m.rest["depth"]), (&serde_json::json!("calm"), &serde_json::json!(16)));
        let (w, _) = crate::dedupe::plan_edit(&[("r1".into(), x.clone()), ("r2".into(), y.clone())], &mut Clock::new("C"), 20, |d, c, now| d.set_name("z", c, now));
        assert_eq!(w.iter().map(|(_, d)| (d.rest["mood"].clone(), d.rest["depth"].clone())).collect::<Vec<_>>(), [(serde_json::json!("calm"), serde_json::json!(16)), (serde_json::json!("calm"), serde_json::json!(32))]);
    }

    #[test]
    fn cite_is_an_item_field_merged_by_its_own_stamp() {
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let x = base(&mut ca);
        assert!(!serde_json::to_string(&x).unwrap().contains("\"cite\""));
        let first = crate::cite::Cite {
            r#type: "article-journal".into(),
            title: "First paper".into(),
            author: vec![crate::cite::Name { family: "Kim".into(), given: "Mina".into(), literal: String::new() }],
            issued: "2024-05".into(),
            ..Default::default()
        };
        let mut a = x.clone();
        a.set_cite(Some(first.clone()), &mut ca, 200);
        assert_eq!(a.cite.as_ref(), Some(&first));
        assert!(a.h.contains_key("cite"), "its own stamp");
        assert_ne!(a.h.get("cite"), a.h.get("file"), "not the file group's stamp");
        let json = serde_json::to_string(&a).unwrap();
        assert!(json.contains("\"cite\":{"));
        assert!(json.contains("\"cite\":\""), "the stamp is in _h");
        assert_eq!(serde_json::from_str::<ItemDoc>(&json).unwrap(), a);

        let mut b = x.clone();
        b.set_cite(Some(crate::cite::Cite { title: "Second paper".into(), ..Default::default() }), &mut cb, 300);
        let m = merge_item(&[(d("A", 1), a.clone()), (d("B", 1), b.clone())]).unwrap();
        assert_eq!(m.cite.as_ref().unwrap().title, "Second paper", "larger stamp wins the whole value");
        assert_eq!(merge_item(&[(d("B", 1), b.clone()), (d("A", 1), a.clone())]).unwrap().cite, m.cite, "order-free");

        // A later clear (None) wins too.
        let mut c = x.clone();
        c.set_cite(None, &mut ca, 400);
        let m = merge_item(&[(d("A", 1), b), (d("B", 1), c)]).unwrap();
        assert_eq!(m.cite, None);

        // What the view hands on is filtered like `Cite::shown`.
        let mut bad = a;
        bad.cite = Some(crate::cite::Cite { title: "a\u{0001}\n b".into(), ..Default::default() });
        let view = bad.view("x");
        assert_eq!(view.cite.unwrap().title, "a b");
        assert_eq!(bad.cite.unwrap().title, "a\u{0001}\n b", "the stored value is not changed");
    }

    #[test]
    fn old_app_keeps_cite_in_rest_and_it_survives_a_rewrite_and_merge() {
        let mut c = Clock::new("A");
        let mut new = base(&mut c);
        let cite = crate::cite::Cite {
            r#type: "paper-conference".into(),
            title: "Attention Is All You Need".into(),
            author: vec![crate::cite::Name { literal: "OpenAI".into(), ..Default::default() }],
            issued: "2017".into(),
            ..Default::default()
        };
        new.set_cite(Some(cite.clone()), &mut c, 200);
        let cite_stamp = new.h.get("cite").cloned().unwrap();

        // An app that does not know `cite` keeps it in `rest` (and `_h.cite`
        // stays in its stamps), renames the item and writes the record back.
        let mut old = new.clone();
        let kept = serde_json::to_value(old.cite.take()).unwrap();
        old.rest.insert("cite".into(), kept);
        old.set_name("renamed by old", &mut c, 300);
        let json = serde_json::to_string(&old).unwrap();
        assert!(json.contains("\"cite\":{"), "{json}");
        assert!(json.contains(&format!("\"cite\":\"{cite_stamp}\"")), "{json}");

        // The new app reads its rewrite: the field is recognized again, not rest.
        let back: ItemDoc = serde_json::from_str(&json).unwrap();
        assert_eq!(back.cite.as_ref(), Some(&cite));
        assert_eq!(back.h.get("cite"), Some(&cite_stamp));
        assert!(back.rest.is_empty(), "no longer an unknown field: {:?}", back.rest);
        assert_eq!(back.name, "renamed by old");

        // Merging with another device's edit keeps it, and a newer cite wins.
        let mut co = Clock::new("B");
        let mut other = new.clone();
        other.set_name("renamed elsewhere", &mut co, 250);
        let m = merge_item(&[(d("A", 1), back.clone()), (d("B", 1), other)]).unwrap();
        assert_eq!(m.cite.as_ref(), Some(&cite));
        assert_eq!(m.name, "renamed by old");

        let mut newer = new.clone();
        let mut cb = Clock::new("B");
        newer.set_cite(Some(crate::cite::Cite { title: "newer paper".into(), ..Default::default() }), &mut cb, 400);
        let m = merge_item(&[(d("A", 1), back), (d("B", 1), newer)]).unwrap();
        assert_eq!(m.cite.unwrap().title, "newer paper");
    }

    #[test]
    fn merged_entry_takes_the_representatives_cite() {
        let mut c = Clock::new("A");
        let mut r1 = base(&mut c);
        r1.set_cite(Some(crate::cite::Cite { title: "representative".into(), ..Default::default() }), &mut c, 200);
        let mut r2 = base(&mut c);
        let mut cb = Clock::new("B");
        r2.set_cite(Some(crate::cite::Cite { title: "newer member".into(), ..Default::default() }), &mut cb, 400);
        let m = crate::dedupe::merge_entry(&[("r2", &r2), ("r1", &r1)]).unwrap();
        assert_eq!(m.cite.as_ref().unwrap().title, "representative");
        assert_eq!(m.h.get("cite"), r1.h.get("cite"));
    }

    fn seal(key: Option<&str>, plain: &impl Serialize) -> String {
        format!("{}|{}", key.unwrap_or("DK"), serde_json::to_string(plain).unwrap())
    }
    fn opener(keys: &BTreeSet<String>) -> impl FnMut(&Record, &Version) -> Option<String> + '_ {
        move |_, x| {
            let (k, p) = x.v.split_once('|')?;
            let ok = match &x.k {
                None => k == "DK",
                Some(kk) => k == kk && keys.contains(kk),
            };
            ok.then(|| p.to_string())
        }
    }
    fn keys(k: &[&str]) -> BTreeSet<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    /// Folder F has password `e1` and holds item x. Device A unlocks F,
    /// deletes it, or gives it a new password (re-sealing x in the same
    /// commit), while device B, which has not seen that, edits x and seals it
    /// with `e1`. The old password stays known (vault record `e1`), so x is
    /// reported as needing it, never broken or lost, and is re-sealed with
    /// the current key once it is entered.
    fn concurrent_with_old_key(change: &str) {
        use crate::store::{Op, Replica};
        let (mut ca, mut cb) = (Clock::new("A"), Clock::new("B"));
        let (mut a, mut b) = (Replica::new("L", "A"), Replica::new("L", "B"));
        let vault = |salt: &str| VaultDoc { folder: "F".into(), lock: FolderLock { salt: salt.into(), iter: 1, check: "c".into() }, created: 1 };
        let mut f = FolderDoc::new("F", None, &mut ca, 1);
        f.set_lock(Some("e1"), &mut ca, 2);
        let mut item = ItemDoc::new("pic", FileInfo::default(), &mut ca, 3);
        item.add_folder("F", &mut ca, 3);
        let put = |id: &str, kind: &str, key: Option<&str>, v: String| Op::Put { id: id.into(), kind: kind.into(), v, k: key.map(Into::into) };
        a.commit(&[put("e1", VAULT, None, seal(None, &vault("s1"))), put("F", "f", None, seal(None, &f)), put("x", "i", Some("e1"), seal(Some("e1"), &item))]).unwrap();
        b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        let mut ib = item.clone();
        ib.set_name("renamed by B", &mut cb, 10);
        b.put("x", "i", &seal(Some("e1"), &ib), Some("e1")).unwrap();
        let mut f2 = f.clone();
        let ops = match change {
            "unlock" => {
                f2.set_lock(None, &mut ca, 11);
                vec![put("F", "f", None, seal(None, &f2)), put("x", "i", None, seal(None, &item))]
            }
            "delete" => vec![Op::Delete { id: "F".into() }, put("x", "i", None, seal(None, &item))],
            _ => {
                f2.set_lock(Some("e2"), &mut ca, 11);
                vec![put("e2", VAULT, None, seal(None, &vault("s2"))), put("F", "f", None, seal(None, &f2)), put("x", "i", Some("e2"), seal(Some("e2"), &item))]
            }
        };
        a.commit(&ops).unwrap();
        let (da, db) = (a.delta_for(b.vector()).unwrap(), b.delta_for(a.vector()).unwrap());
        a.apply_delta(&db).unwrap();
        b.apply_delta(&da).unwrap();
        assert_eq!(a.digest(), b.digest());
        let target = (change == "change").then(|| "e2".to_string());
        let now: BTreeSet<String> = target.iter().cloned().collect();
        // With only the current key (or none): x needs the old password.
        let v = view(&a, &now, opener(&now));
        assert!(v.broken.is_empty(), "{change}: {:?}", v.broken);
        assert_eq!(v.needs_key.get("x"), Some(&keys(&["e1"])), "{change}");
        assert!(!v.items.contains_key("x"));
        assert_eq!(v.vaults["e1"].folder, "F");
        assert_eq!(v.vaults["e1"].lock.salt, "s1", "the old password can still be checked");
        if change == "change" {
            // Without any key the current lock wins: hidden, not "needs key".
            assert!(view(&a, &BTreeSet::new(), opener(&BTreeSet::new())).hidden.contains("x"));
        }
        // The old password entered: x opens, merges both edits, and is re-sealed once.
        let mut k = now.clone();
        k.insert("e1".into());
        let v = view(&a, &k, opener(&k));
        assert_eq!(v.reseal.get("x"), Some(&target), "{change}");
        assert_eq!(v.items["x"].name, "renamed by B");
        let doc = merge_item(&decode::<ItemDoc>(a.record("x").unwrap(), &mut opener(&k)).unwrap()).unwrap();
        a.put("x", "i", &seal(target.as_deref(), &doc), target.as_deref()).unwrap();
        let v = view(&a, &now, opener(&now));
        assert!(v.reseal.is_empty() && v.needs_key.is_empty() && v.hidden.is_empty(), "{change}");
        assert_eq!(v.items["x"].name, "renamed by B");
        assert_eq!(v.items["x"].vault.is_some(), change == "change");
    }

    #[test]
    fn unlock_concurrent_with_sealing_under_the_old_key() {
        concurrent_with_old_key("unlock");
    }

    #[test]
    fn folder_deletion_concurrent_with_sealing_under_the_old_key() {
        concurrent_with_old_key("delete");
    }

    #[test]
    fn password_change_concurrent_with_sealing_under_the_old_key() {
        concurrent_with_old_key("change");
    }

    #[test]
    fn what_may_be_shown() {
        for id in ["library", "abcdefghij2345", "x", "k2m4n6p8q9r3s50\u{31}_abcdefgh"] {
            assert!(safe_id(id), "{id}");
        }
        for id in ["", "a b", "a\"b", "<b>", "../x", "a.b", "a,b", "é", &"a".repeat(65)] {
            assert!(!safe_id(id), "{id}");
        }
        assert!(["jpg", "MP4", "url", "gleanash"].iter().all(|e| safe_ext(e)));
        assert!(!["", "a.b", "p\\..\\x", "jpg ", "abcdefghijk", "한"].iter().any(|e| safe_ext(e)));
        assert!(["image/jpeg", "image/svg+xml", "application/vnd.ms-excel.sheet.macroenabled.12"].iter().all(|m| safe_mime(m)));
        for m in ["", "image", "/png", "image/", "a/b/c", "image/png;charset=x", "text/html,image/png", "image/png ", "IMAGE/PNG", "image/\"><img>"] {
            assert!(!safe_mime(m), "{m}");
        }
        assert!(safe_color("#8a5a44") && safe_color("#FF0000"));
        for c in ["", "red", "#fff", "#1234567", "#12345g", "#123456;position:fixed", "8a5a44"] {
            assert!(!safe_color(c), "{c}");
        }
    }

    /// A hostile peer's ids, `ext`, `mime`, `color` and clip source: the
    /// delta is merged as it is (the replicas stay equal), the view and the
    /// incremental view hold safe values only, and the stored documents keep
    /// what was written.
    #[test]
    fn hostile_values_are_merged_and_not_shown() {
        use crate::store::Op;
        let mut c = Clock::new("a");
        let (mut a, mut b) = (Replica::new("L", "a"), Replica::new("L", "b"));
        let bad_id = "\"><meta http-equiv=refresh>";
        let evil = "\"><x>";

        let mut bad_folder = FolderDoc::new("evil", None, &mut c, 1);
        bad_folder.set_lock(None, &mut c, 1);
        let mut folder = FolderDoc::new("trips", Some(bad_id), &mut c, 2);
        folder.set_color("#000000;position:fixed;inset:0", &mut c, 2);
        let clip = crate::clip::ClipRef { src: evil.into(), sch: String::new(), a: 0, b: 1000 };
        let file = FileInfo { ext: evil.into(), mime: "text/html,image/png".into(), fk: "k".into(), clip: Some(clip), ..Default::default() };
        let mut item = ItemDoc::new("cat", file.clone(), &mut c, 3);
        item.add_folder(bad_id, &mut c, 3);
        item.add_folder("good", &mut c, 3);

        let put = |id: &str, kind: &str, v: String| Op::Put { id: id.into(), kind: kind.into(), v, k: None };
        a.commit(&[
            put(bad_id, "f", seal(None, &bad_folder)),
            put("good", "f", seal(None, &folder)),
            put("item", "i", seal(None, &item)),
            put(evil, "i", seal(None, &item)),
            put("a b", VAULT, seal(None, &VaultDoc::default())),
            put("<d>", "d", seal(None, &MetaDoc::default())),
        ])
        .unwrap();

        let none = BTreeSet::new();
        let mut merger = Merger::new();
        merger.update(&b, None, &none, opener(&none));
        let applied = b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
        assert_eq!(applied.changed.len(), 6, "nothing is refused");
        assert_eq!(a.digest(), b.digest());

        let v = view(&b, &none, opener(&none));
        merger.update(&b, Some(&mut applied.changed.iter().map(String::as_str)), &none, opener(&none));
        assert_eq!(*merger.view(), v);

        assert_eq!(v.items.keys().collect::<Vec<_>>(), ["item"]);
        assert_eq!(v.tree.folders.keys().collect::<Vec<_>>(), ["good"]);
        assert!(v.vaults.is_empty() && v.meta.is_empty() && v.broken.is_empty());
        let (i, f) = (&v.items["item"], &v.tree.folders["good"]);
        assert_eq!((i.file.ext.as_str(), i.file.mime.as_str(), i.file.clip.as_ref().unwrap().src.as_str()), ("", "", ""));
        assert_eq!(i.folders, ["good"]);
        assert_eq!((f.color.as_str(), f.parent.as_deref()), ("", None));

        let stored = merge_item(&decode::<ItemDoc>(b.record("item").unwrap(), &mut opener(&none)).unwrap()).unwrap();
        assert_eq!(stored.file, file, "only the view is checked");

        // Colours past what `set_palette` records.
        let colours = |n: usize, w: Vec<u8>| FileInfo { palette: vec![[1, 2, 3]; n], palette_w: w, ..Default::default() }.shown();
        for bad in [colours(9, vec![]), colours(2, vec![101, 0])] {
            assert!(bad.palette.is_empty() && bad.palette_w.is_empty());
        }
        assert_eq!(colours(8, vec![100; 8]).palette_w.len(), 8);
        // Another length is left to the readers (and to the back-fill).
        assert_eq!(colours(2, vec![100]).palette.len(), 2);
    }
}
