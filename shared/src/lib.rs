//! Plain (decrypted) data types of the desktop app's window model: items,
//! folders and the library as the user interface shows them, and the edit
//! requests it sends. Sealing and merging live in `core/` and `src/session.rs`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}
fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}
fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}
fn is_false(v: &bool) -> bool {
    !*v
}

/// A clip of a video: the span of another item's original this item shows
/// (`gleanash_core::clip::ClipRef`). Times are
/// milliseconds on the original's own timeline.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Clip {
    /// The record id of the original's entry when the clip was made.
    pub src: String,
    /// The original's content hash then ("" = not known).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sch: String,
    pub a: u64,
    pub b: u64,
}

/// What the list carries of a mood board (`gleanash_core::board::Summary`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Board {
    /// Pictures and texts on it.
    pub n: u32,
    /// `[x, y, w, h]` around them, in board units.
    pub bbox: [i64; 4],
    /// A hash of the elements shown.
    pub rev: String,
}

/// One author of a paper (`gleanash_core::cite::Name`): a person (`family`
/// and `given`) or an organization (`literal`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CiteName {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub family: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub given: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub literal: String,
}

/// Paper metadata of an item (`gleanash_core::cite::Cite`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Cite {
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub r#type: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub author: Vec<CiteName>,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub more: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub issued: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub container: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub volume: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub issue: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub page: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub publisher: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub doi: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arxiv: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pmcid: String,
    #[serde(rename = "abstract", skip_serializing_if = "String::is_empty")]
    pub r#abstract: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pdf: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub src: String,
}

/// One asset in the library (usually an image).
/// Empty fields are left out of the JSON to keep big libraries small.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Item {
    pub id: String,
    /// Display name without extension.
    pub name: String,
    /// Lower-case file extension, e.g. "jpg".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ext: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mime: String,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub size: u64,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub width: u32,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub height: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Folder ids this item belongs to (an item can be in several folders).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// Free-text note.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub annotation: String,
    /// Paper metadata, when the item is a paper.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cite: Option<Cite>,
    /// Source address (web page or image URL).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// 0..=5
    #[serde(skip_serializing_if = "is_zero_u8")]
    pub star: u8,
    /// Main colours, most common first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub palette: Vec<[u8; 3]>,
    /// The share of each colour of `palette`, percent; empty = not recorded.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub palette_w: Vec<u8>,
    /// Unix time in milliseconds.
    pub added: i64,
    pub modified: i64,
    /// The date taken from the file's metadata: the wall clock where it was
    /// taken, written as if it were UTC, in milliseconds (0 = not known).
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub taken: i64,
    /// UTC offset in minutes east of UTC where it was taken, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken_off: Option<i16>,
    /// In the trash.
    #[serde(skip_serializing_if = "is_false")]
    pub deleted: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub has_thumb: bool,
    /// Random key of this item's original and preview (base64, AES-256).
    /// Lives only inside the encrypted record.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fk: String,
    /// A clip of a video: its `fk` seals only its own preview, and it has no
    /// original of its own (see [`Item::has_original`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<Clip>,
    /// A link item: the web page at `url` is
    /// the content; `fk` seals only its preview, and it has no original.
    #[serde(skip_serializing_if = "is_false")]
    pub link: bool,
    /// A link item's content hash: that of the address its preview was made for
    /// (`gleanash_core::link::link_hash`). Empty for every other item.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ch: String,
    /// A mood board: no original, and its elements are read with `board_get`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<Board>,
    /// The locked folder this item belongs to.
    #[serde(skip)]
    pub vault: Option<String>,
    /// Records with equal content shown as this one entry,
    /// `id` first; empty for an entry of one record.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
}

impl Item {
    /// Does the item have a file of its own to hold and fetch? Not an
    /// address-only item (no `fk` yet), not a clip or a link item (its `fk` is for
    /// its preview) and not a board.
    pub fn has_original(&self) -> bool {
        !self.fk.is_empty() && self.clip.is_none() && !self.link && self.board.is_none()
    }
    /// The record ids behind this entry.
    pub fn records(&self) -> Vec<String> {
        if self.members.is_empty() {
            vec![self.id.clone()]
        } else {
            self.members.clone()
        }
    }
    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }
    pub fn is_video(&self) -> bool {
        self.mime.starts_with("video/")
    }
    pub fn is_audio(&self) -> bool {
        self.mime.starts_with("audio/")
    }
    pub fn full_name(&self) -> String {
        if self.ext.is_empty() {
            self.name.clone()
        } else {
            format!("{}.{}", self.name, self.ext)
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Folder {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Optional colour tag shown next to the folder, "#rrggbb" or empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    pub created: i64,
    /// Set when the folder has its own password (Eagle-style locked folder).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock: Option<FolderLock>,
}

/// What is needed to check a folder password and derive its key:
/// key = PBKDF2-SHA256(password, salt, iter); `check` = seal(key, "ok").
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FolderLock {
    pub salt: String,
    pub iter: u32,
    pub check: String,
}

/// The whole library as a client sees it (a "snapshot").
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    /// Increases on every change.
    pub rev: u64,
    pub name: String,
    pub folders: Vec<Folder>,
    pub items: Vec<Item>,
    /// id -> position in `items` (rebuilt on load; checked before use).
    #[serde(skip)]
    #[doc(hidden)]
    pub index: HashMap<String, usize>,
}

impl Library {
    pub fn reindex(&mut self) {
        self.index = self.items.iter().enumerate().map(|(i, it)| (it.id.clone(), i)).collect();
    }
    /// Position of an item, O(1) when the index is current.
    pub fn pos(&self, id: &str) -> Option<usize> {
        if let Some(&i) = self.index.get(id) {
            if self.items.get(i).map(|x| x.id == id).unwrap_or(false) {
                return Some(i);
            }
        }
        self.items.iter().position(|x| x.id == id)
    }
    pub fn folder(&self, id: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }
    pub fn item(&self, id: &str) -> Option<&Item> {
        self.pos(id).map(|i| &self.items[i])
    }
    pub fn item_mut(&mut self, id: &str) -> Option<&mut Item> {
        self.pos(id).map(move |i| &mut self.items[i])
    }
    /// Insert or replace an item; returns the previous version.
    pub fn put_item(&mut self, it: Item) -> Option<Item> {
        match self.pos(&it.id) {
            Some(i) => {
                self.index.insert(it.id.clone(), i);
                Some(std::mem::replace(&mut self.items[i], it))
            }
            None => {
                self.index.insert(it.id.clone(), self.items.len());
                self.items.push(it);
                None
            }
        }
    }
    pub fn remove_item(&mut self, id: &str) -> Option<Item> {
        let i = self.pos(id)?;
        let it = self.items.swap_remove(i);
        self.index.remove(id);
        if let Some(moved) = self.items.get(i) {
            self.index.insert(moved.id.clone(), i);
        }
        Some(it)
    }
    pub fn put_folder(&mut self, f: Folder) -> Option<Folder> {
        match self.folders.iter().position(|x| x.id == f.id) {
            Some(i) => Some(std::mem::replace(&mut self.folders[i], f)),
            None => {
                self.folders.push(f);
                None
            }
        }
    }
    pub fn remove_folder(&mut self, id: &str) -> Option<Folder> {
        let i = self.folders.iter().position(|x| x.id == id)?;
        Some(self.folders.remove(i))
    }
    /// Child folders of `parent` (None = top level), sorted by name.
    pub fn children(&self, parent: Option<&str>) -> Vec<&Folder> {
        let mut v: Vec<&Folder> = self
            .folders
            .iter()
            .filter(|f| f.parent.as_deref() == parent)
            .collect();
        v.sort_by_key(|f| f.name.to_lowercase());
        v
    }
    /// The folder and all of its descendants.
    pub fn subtree(&self, id: &str) -> Vec<String> {
        let mut out = vec![id.to_string()];
        let mut i = 0;
        while i < out.len() {
            let cur = out[i].clone();
            for f in &self.folders {
                if f.parent.as_deref() == Some(cur.as_str()) && !out.contains(&f.id) {
                    out.push(f.id.clone());
                }
            }
            i += 1;
        }
        out
    }
    /// All tags with their use counts (live items only), sorted by name.
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut map: std::collections::BTreeMap<String, usize> = Default::default();
        for it in self.items.iter().filter(|i| !i.deleted) {
            for t in &it.tags {
                *map.entry(t.clone()).or_default() += 1;
            }
        }
        map.into_iter().collect()
    }
}

/// Partial update of an item. Missing fields are left unchanged.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folders: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub star: Option<u8>,
}

/// An action applied to several items at once.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BatchRequest {
    pub ids: Vec<String>,
    /// trash | restore | delete | add_tags | remove_tags | add_folder | remove_folder | move_folder
    pub action: String,
    pub tags: Vec<String>,
    pub folder: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderRequest {
    pub name: Option<String>,
    /// Some(None) = move to top level.
    pub parent: Option<Option<String>>,
    pub color: Option<String>,
}

/// Normalise a tag: trim, collapse inner whitespace, drop a leading '#'.
pub fn clean_tag(t: &str) -> String {
    let t = t.trim().trim_start_matches('#').trim();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Human-friendly byte size.
pub fn human_size(n: u64) -> String {
    let f = n as f64;
    if f < 1024.0 {
        format!("{n} B")
    } else if f < 1024.0 * 1024.0 {
        format!("{:.1} KB", f / 1024.0)
    } else if f < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", f / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", f / 1024.0 / 1024.0 / 1024.0)
    }
}

/// Guess a MIME type from a file extension.
pub fn mime_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "asf" => "video/x-ms-asf",
        "flv" => "video/x-flv",
        "mpg" | "mpeg" => "video/mpeg",
        "3gp" => "video/3gpp",
        "3g2" => "video/3gpp2",
        "ogv" => "video/ogg",
        "mts" | "m2ts" => "video/mp2t",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "wma" => "audio/x-ms-wma",
        "pdf" => "application/pdf",
        "txt" | "md" => "text/plain; charset=utf-8",
        "json" => "application/json",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}


#[cfg(test)]
mod tests {
    use super::{mime_for_ext, Item};

    #[test]
    fn item_carries_taken_fields() {
        let it = Item { id: "x".into(), taken: 123, taken_off: Some(540), ..Default::default() };
        let v = serde_json::to_value(&it).unwrap();
        assert_eq!((v["taken"].as_i64(), v["taken_off"].as_i64()), (Some(123), Some(540)));
        let back: Item = serde_json::from_value(v).unwrap();
        assert_eq!((back.taken, back.taken_off), (123, Some(540)));
        let plain = serde_json::to_value(Item { id: "y".into(), ..Default::default() }).unwrap();
        assert!(plain.get("taken").is_none() && plain.get("taken_off").is_none());
    }

    /// A video the browser cannot name (mkv, avi, wmv, ...) must still be a video, or it gets no preview at all.
    #[test]
    fn video_extensions_have_video_types() {
        for ext in ["mp4", "m4v", "webm", "mov", "mkv", "avi", "wmv", "asf", "flv", "mpg", "mpeg", "3gp", "3g2", "ogv", "mts", "m2ts", "MKV"] {
            assert!(mime_for_ext(ext).starts_with("video/"), "{ext}");
        }
        // Audio files play in the viewer
        for ext in ["mp3", "wav", "ogg", "oga", "opus", "m4a", "aac", "flac", "wma", "MP3"] {
            assert!(mime_for_ext(ext).starts_with("audio/"), "{ext}");
        }
        assert_eq!(mime_for_ext("txt"), "text/plain; charset=utf-8");
        assert_eq!(mime_for_ext("ts"), "application/octet-stream"); // TypeScript as often as MPEG-TS
    }
}
