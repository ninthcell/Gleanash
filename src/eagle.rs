//! Importing an Eagle (eagle.cool) `.library` folder into the open library
//! Desktop only.
//!
//! The import is a batch of ordinary local adds (`session_import.rs` uses the
//! same sealing, content hash and dedupe as `add`): no new record kind, no
//! format change. It is idempotent and resumable: a local, non-synced map in
//! the app data folder remembers, per Eagle library, which Eagle folder became
//! which Gleanash folder and which Eagle items are done; without the map,
//! folders are matched by their path of names and files by content hash.
//!
//! Everything read from the Eagle folder is untrusted. Files are only opened
//! for reading. An item's original is chosen by listing its `.info` folder,
//! never by building a path from the names in its metadata; symbolic links
//! and junctions (to anywhere) are not followed. Eagle's folder passwords are
//! read only as "set or not": the value and its hint are never kept, logged or
//! returned.

use crate::i18n::tr;
use crate::session::session_import::{Added, Batch, EFolder, ImportBytes, ImportErr, ImportMeta, ImportPreview, ImportSrc};
use crate::session::{Res, Session};
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Items sealed per commit (the hash back-fill commits 500 at a time; an
/// import's items carry more fields and their files are written first).
pub const CHUNK: usize = 200;
/// Original bytes sealed per commit at most (a chunk of large files commits sooner).
pub const CHUNK_BYTES: u64 = 512 << 20;
/// Largest `metadata.json` read (an item's is a few KB; the library's grows with its folders).
const MAX_META: u64 = 16 << 20;
/// Largest thumbnail read for a bookmark's preview.
const MAX_THUMB: u64 = 32 << 20;
/// Failures listed by id in a result (all are counted).
const MAX_LISTED: usize = 200;

// ---------------------------------------------------------------- lenient parsing

/// How much a JSON value holds, without keeping it: a string's length, the
/// number of elements or entries, 1 for `true` or a non-zero number.
struct Size;

impl<'de> Visitor<'de> for Size {
    type Value = usize;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<usize, E> {
        Ok(v as usize)
    }
    fn visit_i64<E>(self, v: i64) -> Result<usize, E> {
        Ok((v != 0) as usize)
    }
    fn visit_u64<E>(self, v: u64) -> Result<usize, E> {
        Ok((v != 0) as usize)
    }
    fn visit_f64<E>(self, v: f64) -> Result<usize, E> {
        Ok((v != 0.0) as usize)
    }
    fn visit_str<E>(self, v: &str) -> Result<usize, E> {
        Ok(v.trim().len())
    }
    fn visit_unit<E>(self) -> Result<usize, E> {
        Ok(0)
    }
    fn visit_none<E>(self) -> Result<usize, E> {
        Ok(0)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<usize, A::Error> {
        let mut n = 0;
        while s.next_element::<IgnoredAny>()?.is_some() {
            n += 1;
        }
        Ok(n)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<usize, A::Error> {
        let mut n = 0;
        while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {
            n += 1;
        }
        Ok(n)
    }
}

fn size<'de, D: Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    d.deserialize_any(Size)
}

/// A string, or "" for anything else (numbers, null, objects).
fn text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    })
}

/// A number, or 0 for anything else.
fn num<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        Value::Bool(b) => b as u8 as f64,
        _ => 0.0,
    })
}

/// The strings of a list (other elements dropped).
fn strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(v) => v.into_iter().filter_map(|x| match x {
            Value::String(s) => Some(s),
            _ => None,
        }).collect(),
        _ => vec![],
    })
}

/// A list of folders; an element that is not a folder object is skipped.
fn folder_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<RawFolder>, D::Error> {
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Vec<RawFolder>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of folders")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<Self::Value, A::Error> {
            let mut out = vec![];
            while let Some(MaybeFolder(x)) = s.next_element::<MaybeFolder>()? {
                out.extend(x);
            }
            Ok(out)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Self::Value, A::Error> {
            while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(vec![])
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(vec![])
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(vec![])
        }
        fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok(vec![])
        }
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok(vec![])
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok(vec![])
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok(vec![])
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok(vec![])
        }
    }
    d.deserialize_any(V)
}

/// An element of a folder list: a folder object, or nothing for anything else.
struct MaybeFolder(Option<RawFolder>);

impl<'de> Deserialize<'de> for MaybeFolder {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = MaybeFolder;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a folder")
            }
            fn visit_map<A: MapAccess<'de>>(self, m: A) -> Result<MaybeFolder, A::Error> {
                RawFolder::deserialize(de::value::MapAccessDeserializer::new(m)).map(|f| MaybeFolder(Some(f)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<MaybeFolder, A::Error> {
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(MaybeFolder(None))
            }
            fn visit_unit<E: de::Error>(self) -> Result<MaybeFolder, E> {
                Ok(MaybeFolder(None))
            }
            fn visit_none<E: de::Error>(self) -> Result<MaybeFolder, E> {
                Ok(MaybeFolder(None))
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<MaybeFolder, E> {
                Ok(MaybeFolder(None))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<MaybeFolder, E> {
                Ok(MaybeFolder(None))
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<MaybeFolder, E> {
                Ok(MaybeFolder(None))
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<MaybeFolder, E> {
                Ok(MaybeFolder(None))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<MaybeFolder, E> {
                Ok(MaybeFolder(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// A folder of the library's `metadata.json`. `password` is read as "set or
/// not" only (its value is never kept); `passwordTips` is not read at all.
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawFolder {
    #[serde(deserialize_with = "text")]
    id: String,
    #[serde(deserialize_with = "text")]
    name: String,
    #[serde(deserialize_with = "size")]
    description: usize,
    #[serde(deserialize_with = "folder_list")]
    children: Vec<RawFolder>,
    #[serde(deserialize_with = "size")]
    tags: usize,
    #[serde(deserialize_with = "size")]
    password: usize,
}

/// The library's `metadata.json`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawLibrary {
    #[serde(deserialize_with = "folder_list")]
    folders: Vec<RawFolder>,
    #[serde(rename = "smartFolders", deserialize_with = "size")]
    smart_folders: usize,
    #[serde(rename = "quickAccess", deserialize_with = "size")]
    quick_access: usize,
    #[serde(rename = "tagsGroups", deserialize_with = "size")]
    tag_groups: usize,
    #[serde(rename = "applicationVersion", deserialize_with = "text")]
    app_version: String,
}

/// An item's `metadata.json` (the fields used; the rest is skipped).
#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct RawItem {
    #[serde(deserialize_with = "text")]
    pub name: String,
    #[serde(deserialize_with = "text")]
    pub ext: String,
    #[serde(deserialize_with = "num")]
    pub btime: f64,
    #[serde(rename = "modificationTime", deserialize_with = "num")]
    pub modification_time: f64,
    #[serde(deserialize_with = "strings")]
    pub tags: Vec<String>,
    #[serde(deserialize_with = "strings")]
    pub folders: Vec<String>,
    #[serde(rename = "isDeleted", deserialize_with = "num")]
    pub is_deleted: f64,
    #[serde(deserialize_with = "text")]
    pub url: String,
    #[serde(deserialize_with = "text")]
    pub annotation: String,
    #[serde(deserialize_with = "num")]
    pub star: f64,
    #[serde(deserialize_with = "size")]
    pub palettes: usize,
    #[serde(deserialize_with = "size")]
    pub comments: usize,
}

impl RawItem {
    pub fn deleted(&self) -> bool {
        self.is_deleted != 0.0
    }
    pub fn is_bookmark(&self) -> bool {
        self.ext.eq_ignore_ascii_case("url")
    }
}

// ---------------------------------------------------------------- the Eagle folder

/// A file or folder entry that is really there: not a symbolic link or a
/// junction (Rust's `is_symlink` covers both on Windows), of the wanted type.
fn plain(p: &Path, dir: bool) -> bool {
    match std::fs::symlink_metadata(p) {
        Ok(m) => !m.file_type().is_symlink() && if dir { m.is_dir() } else { m.is_file() },
        Err(_) => false,
    }
}

/// Read a small file whole (refused above `max`).
fn read_small(p: &Path, max: u64) -> Option<Vec<u8>> {
    if !plain(p, false) {
        return None;
    }
    let len = std::fs::metadata(p).ok()?.len();
    if len > max {
        return None;
    }
    std::fs::read(p).ok()
}

/// An Eagle item id: the `.info` folder's name without the suffix. Eagle's
/// ids are 13 upper-case letters and digits; anything plain is accepted.
fn item_id(dir_name: &str) -> Option<String> {
    let id = dir_name.strip_suffix(".info")?;
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then(|| id.to_string())
}

/// The files of one `.info` folder, chosen from its listing.
#[derive(Debug, Default)]
pub struct InfoFiles {
    pub original: Option<PathBuf>,
    pub thumb: Option<PathBuf>,
}

/// Pick the original and the thumbnail of an item from the listing of its
/// `.info` folder (never a path made from `name`/`ext`: those come from disk
/// and may hold `..` or separators). The original: the entry named exactly
/// `<name>.<ext>`, else the only entry with extension `ext` that is not a
/// thumbnail. Links, junctions and folders are skipped.
pub fn pick_files(dir: &Path, it: &RawItem) -> InfoFiles {
    let mut out = InfoFiles::default();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    let ext = it.ext.trim().to_ascii_lowercase();
    let exact = format!("{}.{}", it.name, it.ext).to_lowercase();
    let thumb_exact = format!("{}_thumbnail.png", it.name).to_lowercase();
    let (mut by_ext, mut thumbs) = (vec![], vec![]);
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let low = name.to_lowercase();
        if low == "metadata.json" || !plain(&e.path(), false) {
            continue;
        }
        if low.ends_with("_thumbnail.png") {
            if low == thumb_exact {
                out.thumb = Some(e.path());
            }
            thumbs.push(e.path());
            // A png original named like a thumbnail is still found below by its exact name.
            if low != exact {
                continue;
            }
        }
        if low == exact {
            out.original = Some(e.path());
        } else if !ext.is_empty() && low.rsplit_once('.').is_some_and(|(s, x)| !s.is_empty() && x == ext) {
            by_ext.push(e.path());
        }
    }
    if out.original.is_none() && by_ext.len() == 1 {
        out.original = by_ext.pop();
    }
    if out.thumb.is_none() && thumbs.len() == 1 {
        out.thumb = thumbs.pop();
    }
    out
}

/// One folder of the tree, flattened (parents before children).
#[derive(Clone, Debug)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    /// This folder had a password in Eagle.
    pub protected: bool,
    /// This folder or one above it had a password in Eagle.
    pub under_protected: bool,
}

/// What the import leaves out, by kind (counts), said in every summary.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct NotImported {
    pub smart_folders: usize,
    pub saved_filters: usize,
    pub tag_groups: usize,
    pub quick_access: usize,
    /// Folders with a description (Gleanash folders have none).
    pub folder_descriptions: usize,
    /// Folders with tags of their own (Eagle's automatic tags for new items).
    pub folder_tags: usize,
    /// Items with comments or marked regions.
    pub comments: usize,
    /// Items with Eagle's colour palette (Gleanash computes its own).
    pub palettes: usize,
    /// Eagle's thumbnails (Gleanash makes its own; a bookmark's is used as its picture).
    pub thumbnails: usize,
}

/// The library folder of Eagle, opened for reading.
pub struct Library {
    pub root: PathBuf,
    pub name: String,
    pub app_version: String,
    pub folders: Vec<Folder>,
    pub not_imported: NotImported,
}

impl Library {
    /// Open `<name>.library`: its `metadata.json` and `images/` must be there.
    pub fn open(root: &Path) -> Res<Library> {
        if !root.is_dir() {
            return Err(tr("Eagle 라이브러리 폴더가 아닙니다").to_string());
        }
        let meta = root.join("metadata.json");
        let images = root.join("images");
        if !plain(&images, true) {
            return Err(tr("Eagle 라이브러리 폴더가 아닙니다").to_string());
        }
        let bytes = read_small(&meta, MAX_META).ok_or_else(|| tr("Eagle 라이브러리 폴더가 아닙니다").to_string())?;
        let raw: RawLibrary = serde_json::from_slice(&bytes).map_err(|_| tr("Eagle 라이브러리의 metadata.json을 읽을 수 없습니다").to_string())?;
        drop(bytes);
        let mut folders = vec![];
        let mut ni = NotImported { smart_folders: raw.smart_folders, quick_access: raw.quick_access, tag_groups: raw.tag_groups, ..Default::default() };
        let mut seen = BTreeSet::new();
        fn walk(fs: &[RawFolder], parent: Option<&str>, above: bool, out: &mut Vec<Folder>, ni: &mut NotImported, seen: &mut BTreeSet<String>, depth: usize) {
            if depth > 64 {
                return;
            }
            for f in fs {
                let id = f.id.trim().to_string();
                if id.is_empty() || !seen.insert(id.clone()) {
                    continue; // no id, or the same id twice: not a folder that can be followed
                }
                ni.folder_descriptions += (f.description > 0) as usize;
                ni.folder_tags += (f.tags > 0) as usize;
                let protected = f.password > 0;
                let name = f.name.trim();
                out.push(Folder { id: id.clone(), name: if name.is_empty() { id.clone() } else { name.to_string() }, parent: parent.map(String::from), protected, under_protected: protected || above });
                walk(&f.children, Some(&id), protected || above, out, ni, seen, depth + 1);
            }
        }
        walk(&raw.folders, None, false, &mut folders, &mut ni, &mut seen, 0);
        if let Some(b) = read_small(&root.join("saved-filters.json"), MAX_META) {
            ni.saved_filters = serde_json::from_slice::<Value>(&b).ok().map_or(0, |v| match v {
                Value::Array(a) => a.len(),
                Value::Object(o) => o.values().map(|x| x.as_array().map_or(1, |a| a.len())).sum(),
                _ => 0,
            });
        }
        let name = root.file_name().map(|n| n.to_string_lossy().trim_end_matches(".library").to_string()).unwrap_or_default();
        Ok(Library { root: root.to_path_buf(), name, app_version: raw.app_version, folders, not_imported: ni })
    }

    /// The `.info` folders, by name, sorted (names only: memory stays small).
    pub fn entries(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.root.join("images")).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".info")).collect()).unwrap_or_default();
        v.sort();
        v
    }

    /// One item: its id, metadata and files. `Err(reason)`: "entry" (not a
    /// plain folder or a bad name: a link or junction), "metadata" (missing or
    /// not readable).
    pub fn item(&self, entry: &str) -> Result<(String, RawItem, PathBuf), (String, &'static str)> {
        let id = item_id(entry).ok_or_else(|| (entry.chars().take(80).collect::<String>(), "entry"))?;
        let dir = self.root.join("images").join(entry);
        if !plain(&dir, true) {
            return Err((id, "entry"));
        }
        let b = read_small(&dir.join("metadata.json"), MAX_META).ok_or((id.clone(), "metadata"))?;
        let it: RawItem = serde_json::from_slice(&b).map_err(|_| (id.clone(), "metadata"))?;
        Ok((id, it, dir))
    }
}


// ---------------------------------------------------------------- the local map

/// What one Eagle library became in this Gleanash library (app data, never
/// synced): Eagle folder id → folder id, Eagle item id → item id.
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct ImportMap {
    pub folders: BTreeMap<String, String>,
    pub items: BTreeMap<String, String>,
}

/// Where the map of the Eagle library at `root` is kept for library `lib`.
pub fn map_path(app: &Path, lib: &str, root: &Path) -> PathBuf {
    let canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    map_file(app, "eagle-import", lib, &canon.to_string_lossy().to_lowercase())
}

/// The map of one source (`key`: a path, an archive's library id) in
/// library `lib`, in app data folder `kind` (`eagle-import`,
/// `folder-import`, `archive-import`): `<kind>\<lib>\<hash of key>.json`.
pub fn map_file(app: &Path, kind: &str, lib: &str, key: &str) -> PathBuf {
    use sha2::Digest;
    let h = sha2::Sha256::digest(key.as_bytes());
    let hex: String = h.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let lib: String = lib.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
    app.join(kind).join(lib).join(format!("{hex}.json"))
}

impl ImportMap {
    pub fn load(p: &Path) -> ImportMap {
        std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    /// Written whole through a temporary file (a crash leaves the old map).
    pub fn save(&self, p: &Path) -> Res<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, p).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------- probe

/// What an import would bring (`eagle_probe`), without importing.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Probe {
    pub name: String,
    pub app_version: String,
    pub items: usize,
    pub images: usize,
    pub videos: usize,
    pub bookmarks: usize,
    pub other: usize,
    /// Items per extension.
    pub exts: BTreeMap<String, usize>,
    /// Items in Eagle's trash (skipped unless asked for).
    pub deleted: usize,
    pub starred: usize,
    pub tagged: usize,
    pub annotated: usize,
    pub with_url: usize,
    pub in_folders: usize,
    /// Items in more than one folder.
    pub multi_folder: usize,
    pub folders: usize,
    /// Folders that had a password in Eagle (names shown to the person only).
    pub protected: Vec<String>,
    /// Items in such a folder or below one.
    pub protected_items: usize,
    /// Bytes of the originals.
    pub bytes: u64,
    /// Items whose metadata cannot be read, whose original is missing, or
    /// whose folder is a link: listed by Eagle id.
    pub unreadable: usize,
    pub missing: usize,
    pub problems: Vec<String>,
    /// Items an earlier import of this Eagle library already brought (the map).
    pub already: usize,
    pub not_imported: NotImported,
}

pub fn probe(app: &Path, lib_id: &str, root: &Path) -> Res<Probe> {
    let lib = Library::open(root)?;
    let map = ImportMap::load(&map_path(app, lib_id, root));
    let mut p = Probe { name: lib.name.clone(), app_version: lib.app_version.clone(), folders: lib.folders.len(), not_imported: lib.not_imported.clone(), ..Default::default() };
    p.protected = lib.folders.iter().filter(|f| f.protected).map(|f| f.name.clone()).collect();
    let under: BTreeSet<&str> = lib.folders.iter().filter(|f| f.under_protected).map(|f| f.id.as_str()).collect();
    let ids: BTreeSet<&str> = lib.folders.iter().map(|f| f.id.as_str()).collect();
    for e in lib.entries() {
        let (id, it, dir) = match lib.item(&e) {
            Ok(x) => x,
            Err((id, _)) => {
                p.items += 1;
                p.unreadable += 1;
                if p.problems.len() < MAX_LISTED {
                    p.problems.push(id);
                }
                continue;
            }
        };
        p.items += 1;
        if map.items.contains_key(&id) {
            p.already += 1;
        }
        let files = pick_files(&dir, &it);
        match &files.original {
            Some(o) => p.bytes += std::fs::metadata(o).map(|m| m.len()).unwrap_or(0),
            None => {
                p.missing += 1;
                if p.problems.len() < MAX_LISTED {
                    p.problems.push(id.clone());
                }
            }
        }
        let ext = it.ext.trim().to_ascii_lowercase();
        *p.exts.entry(ext.clone()).or_default() += 1;
        let mime = gleanash_shared::mime_for_ext(&ext);
        if it.is_bookmark() {
            p.bookmarks += 1;
        } else if mime.starts_with("image/") {
            p.images += 1;
        } else if mime.starts_with("video/") {
            p.videos += 1;
        } else {
            p.other += 1;
        }
        p.deleted += it.deleted() as usize;
        p.starred += (it.star >= 1.0) as usize;
        p.tagged += it.tags.iter().any(|t| !t.trim().is_empty()) as usize;
        p.annotated += !it.annotation.trim().is_empty() as usize;
        p.with_url += !it.url.trim().is_empty() as usize;
        let known: BTreeSet<&str> = it.folders.iter().map(|f| f.as_str()).filter(|f| ids.contains(f)).collect();
        p.in_folders += !known.is_empty() as usize;
        p.multi_folder += (known.len() > 1) as usize;
        p.protected_items += known.iter().any(|f| under.contains(f)) as usize;
        p.not_imported.comments += (it.comments > 0) as usize;
        p.not_imported.palettes += (it.palettes > 0) as usize;
        p.not_imported.thumbnails += (files.thumb.is_some() && !it.is_bookmark()) as usize;
    }
    Ok(p)
}

// ---------------------------------------------------------------- import

/// The person's choices (`eagle_import`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Options {
    /// "휴지통 항목도 가져오기": Eagle's deleted items go to the trash here.
    pub include_deleted: bool,
    /// Leave out the folders that had a password in Eagle (and everything in them).
    pub skip_protected: bool,
}

/// Where an import is (`import` events).
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Progress {
    /// "folders", "items", "done".
    pub phase: &'static str,
    pub done: usize,
    pub total: usize,
    pub added: usize,
    pub merged: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Failure {
    /// The Eagle item id (never its name).
    pub id: String,
    /// "entry" (a link, a junction or a bad name), "metadata", "original", "file" (could not be read or added).
    pub why: &'static str,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ProtectedFolder {
    pub id: String,
    pub name: String,
}

/// The result of an import (`eagle_import`'s answer).
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Outcome {
    /// `.info` folders seen.
    pub total: usize,
    /// New items (pictures, videos, other files, bookmarks).
    pub added: usize,
    /// Of `added`: bookmarks (link items) and items put in the trash.
    pub bookmarks: usize,
    pub trashed: usize,
    /// The same file was already in the library: its tags, folders and empty
    /// fields were added to that entry.
    pub merged: usize,
    /// Already brought by an earlier import of this Eagle library, or the
    /// same file already there with nothing to add.
    pub unchanged: usize,
    pub skipped_deleted: usize,
    pub skipped_protected: usize,
    pub failed: usize,
    pub failures: Vec<Failure>,
    pub folders_created: usize,
    pub folders_reused: usize,
    /// Folders that had a password in Eagle, imported as ordinary folders.
    pub protected: Vec<ProtectedFolder>,
    pub protected_skipped: usize,
    /// An archive's locked folders not opened for this import (no password,
    /// or a wrong one): their names; their items are not imported
    /// (`skipped_protected` counts them). Empty for Eagle.
    pub locked_closed: Vec<String>,
    /// Of those, the ones whose password was wrong.
    pub wrong_password: Vec<String>,
    /// Cancelled by the person (what was done is kept; import again to go on).
    pub cancelled: bool,
    /// Stopped by an error that ends the batch (out of space, library closed); "" otherwise.
    pub stopped: String,
    pub seconds: f64,
    pub not_imported: NotImported,
}

impl Outcome {
    pub(crate) fn fail(&mut self, id: String, why: &'static str) {
        self.failed += 1;
        if self.failures.len() < MAX_LISTED {
            self.failures.push(Failure { id, why });
        }
    }
    pub(crate) fn progress(&self, phase: &'static str, done: usize, total: usize) -> Progress {
        Progress { phase, done, total, added: self.added, merged: self.merged + self.unchanged, skipped: self.skipped_deleted + self.skipped_protected, failed: self.failed }
    }
}

/// Eagle's time (ms since 1970) if it is plausible.
fn time_ms(x: f64) -> Option<i64> {
    let now = gleanash_store::now_ms() as f64;
    (x.is_finite() && x > 1e11 && x < now + 86_400_000.0).then_some(x as i64)
}

/// Import the Eagle library at `root` into `s`. Stops between items when
/// `cancel` is set (or the library closes); every chunk is committed before
/// it returns, so an import started again goes on where this one stopped.
pub fn import(s: &Session, root: &Path, opts: &Options, cancel: &AtomicBool, progress: &dyn Fn(&Progress)) -> Res<Outcome> {
    let t0 = Instant::now();
    let lib = Library::open(root)?;
    let mp = map_path(&s.app, &s.lib_id(), root);
    let mut map = ImportMap::load(&mp);
    let mut out = Outcome { not_imported: lib.not_imported.clone(), ..Default::default() };
    progress(&out.progress("folders", 0, lib.folders.len()));

    // ---- folders (one commit for every folder to create)
    let skipped: BTreeSet<String> = if opts.skip_protected { lib.folders.iter().filter(|f| f.under_protected).map(|f| f.id.clone()).collect() } else { BTreeSet::new() };
    out.protected_skipped = lib.folders.iter().filter(|f| f.protected && skipped.contains(&f.id)).count();
    let wanted: Vec<EFolder> = lib.folders.iter().filter(|f| !skipped.contains(&f.id)).map(|f| EFolder { eid: f.id.clone(), name: f.name.clone(), parent: f.parent.clone() }).collect();
    let plan = s.import_folders(&wanted, &map.folders).map_err(|e| e.msg)?;
    out.folders_created = plan.created;
    out.folders_reused = plan.reused;
    for (eid, gid) in &plan.map {
        map.folders.insert(eid.clone(), gid.clone());
    }
    map.save(&mp)?;
    out.protected = lib.folders.iter().filter(|f| f.protected && !skipped.contains(&f.id)).filter_map(|f| plan.map.get(&f.id).map(|g| ProtectedFolder { id: g.clone(), name: f.name.clone() })).collect();

    // ---- items
    let entries = lib.entries();
    out.total = entries.len();
    let mut batch = Batch::default();
    let mut stop: Option<String> = None;
    let flush = |s: &Session, batch: &mut Batch, map: &mut ImportMap, out: &mut Outcome| -> Option<String> {
        let r = s.import_flush(batch);
        for (eid, gid) in &r.done {
            map.items.insert(eid.clone(), gid.clone());
        }
        for eid in r.failed {
            out.added -= 1;
            out.fail(eid, "file");
        }
        if let Err(e) = map.save(&mp) {
            return Some(e);
        }
        r.stop
    };
    for (i, e) in entries.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        if s.stopping() {
            stop = Some(tr("스크랩북이 닫혔습니다").to_string());
            break;
        }
        // Every entry (the caller thins them out for its events).
        progress(&out.progress("items", i, out.total));
        let (id, it, dir) = match lib.item(e) {
            Ok(x) => x,
            Err((id, why)) => {
                out.fail(id, why);
                continue;
            }
        };
        // What stays behind, counted as the probe counts it.
        let files = pick_files(&dir, &it);
        out.not_imported.comments += (it.comments > 0) as usize;
        out.not_imported.palettes += (it.palettes > 0) as usize;
        out.not_imported.thumbnails += (files.thumb.is_some() && !it.is_bookmark()) as usize;
        if map.items.contains_key(&id) {
            out.unchanged += 1;
            continue;
        }
        if it.deleted() && !opts.include_deleted {
            out.skipped_deleted += 1;
            continue;
        }
        if it.folders.iter().any(|f| skipped.contains(f)) {
            out.skipped_protected += 1;
            continue;
        }
        let Some(original) = files.original else {
            out.fail(id, "original");
            continue;
        };
        let bookmark = it.is_bookmark();
        let mut url = it.url.trim().to_string();
        if bookmark && url.is_empty() {
            // The address from the `.url` file itself ([InternetShortcut] URL=…).
            if let Some(b) = read_small(&original, 1 << 20) {
                url = String::from_utf8_lossy(&b).lines().find_map(|l| l.trim().strip_prefix("URL=").map(|u| u.trim().to_string())).unwrap_or_default();
            }
        }
        let preview = if bookmark { files.thumb.filter(|t| std::fs::metadata(t).is_ok_and(|m| m.len() <= MAX_THUMB)) } else { None };
        let folders: Vec<String> = it.folders.iter().filter_map(|f| plan.map.get(f).cloned()).collect::<BTreeSet<_>>().into_iter().collect();
        let name = it.name.trim();
        let meta = ImportMeta {
            name: if name.is_empty() { original.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { name.chars().take(1000).collect() },
            tags: it.tags.iter().map(|t| gleanash_shared::clean_tag(t)).filter(|t| !t.is_empty()).take(1000).collect::<BTreeSet<_>>().into_iter().collect(),
            folders,
            star: it.star.clamp(0.0, 5.0) as u8,
            annotation: it.annotation.trim().to_string(),
            url,
            added: time_ms(it.btime).or_else(|| time_ms(it.modification_time)).unwrap_or(0),
            trashed: it.deleted(),
        };
        let src = ImportSrc { original: ImportBytes::Path(original), preview: preview.map(ImportPreview::Picture) };
        match s.import_add(&mut batch, &id, &src, &meta) {
            Ok(Added::New) => {
                out.added += 1;
                out.bookmarks += bookmark as usize;
                out.trashed += meta.trashed as usize;
            }
            Ok(Added::Merged(gid)) => {
                out.merged += 1;
                map.items.insert(id, gid);
            }
            Ok(Added::Unchanged(gid)) => {
                out.unchanged += 1;
                map.items.insert(id, gid);
            }
            Err(ImportErr { stop: true, msg }) => {
                stop = Some(msg);
                break;
            }
            Err(ImportErr { stop: false, .. }) => out.fail(id, "file"),
        }
        if batch.len() >= CHUNK || batch.bytes() >= CHUNK_BYTES {
            if let Some(e) = flush(s, &mut batch, &mut map, &mut out) {
                stop = Some(e);
                break;
            }
        }
    }
    // Whatever stopped the loop, what was sealed is committed (or, out of
    // space, left for the store to save when it can).
    if let Some(e) = flush(s, &mut batch, &mut map, &mut out) {
        stop.get_or_insert(e);
    }
    // Bookmarks and trashed ones that failed in the last flush were counted as added.
    out.bookmarks = out.bookmarks.min(out.added);
    out.trashed = out.trashed.min(out.added);
    out.stopped = stop.unwrap_or_default();
    out.seconds = t0.elapsed().as_secs_f64();
    progress(&out.progress("done", out.total, out.total));
    Ok(out)
}

#[cfg(test)]
#[path = "eagle_tests.rs"]
mod tests;
