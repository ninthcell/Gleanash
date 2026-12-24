//! The session's side of an import from another program (`eagle.rs`):
//! the folders in one commit, then the files as
//! ordinary local adds, committed in chunks. A file is sealed exactly as
//! `add` seals it (content hash, preview, segmented original; files larger
//! than [`INLINE_IMPORT`] are sealed while read), equal content already in
//! the library is not added again, and every chunk is one
//! commit through the own-edit log like any other user commit. No new record
//! kind, no new field: the item's added time is the file group's `added`.

use super::session_files::INLINE_IMPORT;
use super::*;
use std::io::Read;

/// A folder to have (Eagle's id, its name, its parent's Eagle id), parents
/// before their children.
#[derive(Clone, Debug)]
pub struct EFolder {
    pub eid: String,
    pub name: String,
    pub parent: Option<String>,
}

/// Which folder each Eagle folder became.
#[derive(Clone, Debug, Default)]
pub struct FolderPlan {
    pub map: BTreeMap<String, String>,
    pub created: usize,
    pub reused: usize,
}

/// A failure of one item (`stop: false`) or of the whole batch (`stop`: out
/// of space, read-only, the library closing).
#[derive(Clone, Debug)]
pub struct ImportErr {
    pub stop: bool,
    pub msg: String,
}

/// Opens the plaintext of an original that is not a file on disk.
pub type OpenStream = Box<dyn Fn() -> Res<Box<dyn Read>>>;

/// Where the bytes of an imported original come from.
pub enum ImportBytes {
    /// A file on disk (chosen by the caller from a listing).
    Path(PathBuf),
    /// A stream: an archive's original, decrypted a segment at a time
    /// (never written to disk in plaintext).
    Stream { name: String, len: u64, open: OpenStream },
}

/// A preview to use when the original gives none.
pub enum ImportPreview {
    /// A picture to make the preview from (a bookmark's thumbnail; the
    /// original is its `.url` file).
    Picture(PathBuf),
    /// A finished preview (an archive's, e.g. a video's frame): its bytes,
    /// width, height, palette and the share of each colour.
    Ready(crate::backend::MadePreview),
}

/// The files of one item.
pub struct ImportSrc {
    pub original: ImportBytes,
    pub preview: Option<ImportPreview>,
}

/// The fields of one item.
#[derive(Clone, Debug, Default)]
pub struct ImportMeta {
    pub name: String,
    pub tags: Vec<String>,
    /// Folder ids in this library.
    pub folders: Vec<String>,
    pub star: u8,
    pub annotation: String,
    pub url: String,
    /// When it was added there (ms; 0 = now).
    pub added: i64,
    /// Into the trash.
    pub trashed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Added {
    /// A new item, waiting in the batch for its commit.
    New,
    /// The same file was there: missing tags, folders and empty fields added (entry id).
    Merged(String),
    /// The same file was there with nothing to add (entry id).
    Unchanged(String),
}

struct Pending {
    eid: String,
    id: String,
    doc: ItemDoc,
}

/// Items sealed and not committed yet.
#[derive(Default)]
pub struct Batch {
    items: Vec<Pending>,
    by_ch: HashMap<(Option<String>, String), usize>,
    bytes: u64,
}

impl Batch {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.items.len()
    }
    /// Original bytes sealed for the pending items.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// What a commit of the batch did: (source id, item id) committed, source
/// ids that failed, and an error that ends the import.
#[derive(Default, Debug)]
pub struct Flushed {
    pub done: Vec<(String, String)>,
    pub failed: Vec<String>,
    pub stop: Option<String>,
}

/// Add what `m` has and `d` lacks: folders, tags, and the address, note and
/// rating where `d` has none. Never renames, never moves in or out of the trash.
fn fill(d: &mut ItemDoc, m: &ImportMeta, c: &mut Clock, now: u64) -> bool {
    let mut changed = false;
    let have = d.folder_list();
    for f in m.folders.iter().filter(|f| !have.contains(f)) {
        d.add_folder(f, c, now);
        changed = true;
    }
    let have = d.tag_list();
    for t in m.tags.iter().filter(|t| !have.contains(t)) {
        d.add_tag(t, c, now);
        changed = true;
    }
    if d.url.is_empty() && !m.url.is_empty() {
        d.set_url(&m.url, c, now);
        changed = true;
    }
    if d.annotation.is_empty() && !m.annotation.is_empty() {
        d.set_annotation(&m.annotation, c, now);
        changed = true;
    }
    if d.star == 0 && m.star > 0 {
        d.set_star(m.star, c, now);
        changed = true;
    }
    changed
}

impl Session {
    /// Folders whose items can be read now: not under a locked folder, or
    /// under locked folders that are all open here.
    pub(crate) fn readable_folders(&self) -> BTreeSet<String> {
        let keys = self.keys();
        let tree = self.tree().0;
        tree.folders.keys().filter(|f| tree.locks_of(&[f.to_string()]).iter().all(|k| keys.vaults.contains_key(k))).cloned().collect()
    }

    /// Folders that have a password of their own.
    pub(crate) fn locked_folders(&self) -> BTreeSet<String> {
        self.tree().0.folders.values().filter(|f| f.lock.is_some()).map(|f| f.id.clone()).collect()
    }

    /// Locked folders whose own password is not open here while every locked folder above them is:
    /// the ones a person can open now, `(id, name)` by name. A locked folder inside a closed one
    /// is not listed (its name is not shown while the outer one is closed).
    pub(crate) fn closed_locks(&self) -> Vec<(String, String)> {
        let keys = self.keys();
        let tree = self.tree().0;
        let mut out: Vec<(String, String)> = tree
            .folders
            .values()
            .filter(|f| f.lock.as_ref().is_some_and(|k| !keys.vaults.contains_key(k)))
            .filter(|f| f.raw_parent.as_ref().is_none_or(|p| tree.locks_of(&[p.clone()]).iter().all(|k| keys.vaults.contains_key(k))))
            .map(|f| (f.id.clone(), f.name.clone()))
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        out
    }

    /// Live item records that cannot be read now (in a locked folder that is not open here).
    pub(crate) fn closed_items(&self) -> usize {
        let keys = self.keys();
        let open: BTreeSet<String> = keys.vaults.keys().cloned().collect();
        self.store.with(|rep| rep.records().filter(|r| r.kind == kind::ITEM && r.is_live() && !merge::readable(&r.vers, &open)).count())
    }

    /// The library is closing: an import stops between items.
    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn import_error(&self, msg: String) -> ImportErr {
        ImportErr { stop: self.store.full().is_some() || self.store.is_read_only() || self.stopping(), msg }
    }

    /// Have the folders `want`: a folder `known` names (an earlier import)
    /// if it is still there, else one with the same name under the same
    /// parent that existed before and no other source folder took, else a
    /// new one. The same name is one that looks the same (`names::composed`;
    /// a folder may be stored with the letters of its name apart), the one
    /// spelled exactly so first. Folders inside a locked folder not open now
    /// are not used. Every new folder in one commit.
    pub(crate) fn import_folders(&self, want: &[EFolder], known: &BTreeMap<String, String>) -> Result<FolderPlan, ImportErr> {
        let keys = self.keys();
        let before = self.store.with(|rep| self.folder_docs(&keys, rep));
        let tree = Tree::build(&before);
        let usable = |gid: &str| tree.folders.contains_key(gid) && tree.locks_of(&[gid.to_string()]).iter().all(|k| keys.vaults.contains_key(k));
        let have: Vec<_> = tree.folders.values().map(|v| (crate::names::composed(&v.name), v)).collect();
        let mut plan = FolderPlan::default();
        let mut claimed: HashSet<String> = known.values().filter(|g| before.contains_key(*g)).cloned().collect();
        let mut new: Vec<(String, String, Option<String>)> = vec![];
        for f in want {
            // A parent that is not had (left out, or a broken tree): at the top.
            let parent = f.parent.as_ref().and_then(|p| plan.map.get(p)).cloned();
            if let Some(g) = known.get(&f.eid).filter(|g| usable(g)) {
                plan.map.insert(f.eid.clone(), g.clone());
                plan.reused += 1;
                continue;
            }
            let name = crate::names::composed(&f.name);
            let same = have.iter().filter(|(n, v)| *n == name && v.parent == parent && !claimed.contains(&v.id) && usable(&v.id));
            let found = same.min_by_key(|(_, v)| v.name != f.name).map(|(_, v)| v.id.clone());
            if let Some(g) = found {
                claimed.insert(g.clone());
                plan.map.insert(f.eid.clone(), g);
                plan.reused += 1;
                continue;
            }
            let gid = gleanash_store::new_id();
            new.push((gid.clone(), name, parent));
            plan.map.insert(f.eid.clone(), gid);
            plan.created += 1;
        }
        if !new.is_empty() {
            self.edit_folders(&mut |fs, _, _, c, now| {
                for (gid, name, parent) in &new {
                    fs.insert(gid.clone(), (FolderDoc::new(name, parent.as_deref(), c, now), 1));
                }
                Ok(())
            })
            .map_err(|e| ImportErr { stop: true, msg: e })?;
        }
        Ok(plan)
    }

    /// The same file already in the batch or the library: fill in what the
    /// import has that the entry lacks. None: it is new.
    fn import_hit(&self, b: &mut Batch, scope: &Option<String>, ch: &str, m: &ImportMeta) -> Result<Option<Added>, ImportErr> {
        if let Some(&i) = b.by_ch.get(&(scope.clone(), ch.to_string())) {
            let p = &mut b.items[i];
            let mut c = lock(&self.clock);
            let now = now_ms();
            let mut changed = !m.trashed && fill(&mut p.doc, m, &mut c, now);
            // Live in one item of the source, deleted in another: live.
            if !m.trashed && p.doc.deleted > 0 {
                p.doc.set_trashed(false, &mut c, now);
                changed = true;
            }
            return Ok(Some(if changed { Added::Merged(p.id.clone()) } else { Added::Unchanged(p.id.clone()) }));
        }
        let Some(rep) = lock(&self.merger).find(scope.as_deref(), ch).map(String::from) else { return Ok(None) };
        let shown = lock(&self.merger).view().shown_as(&rep).unwrap_or(&rep).to_string();
        let Some(cur) = self.item_of(&shown).filter(|_| !m.trashed) else { return Ok(Some(Added::Unchanged(shown))) };
        let lacks = m.folders.iter().any(|f| !cur.folders.contains(f))
            || m.tags.iter().any(|t| !cur.tags.contains(t))
            || (cur.url.is_empty() && !m.url.is_empty())
            || (cur.annotation.is_empty() && !m.annotation.is_empty())
            || (cur.star == 0 && m.star > 0);
        if !lacks {
            return Ok(Some(Added::Unchanged(shown)));
        }
        self.edit_items(&[rep], &|d, c, now| {
            fill(d, m, c, now);
            Ok(())
        })
        .map_err(|e| self.import_error(e))?;
        Ok(Some(Added::Merged(shown)))
    }

    /// Seal one file into the store as a new item of the batch (committed by
    /// [`Session::import_flush`]), or fill in the entry that already has it.
    pub(crate) fn import_add(&self, b: &mut Batch, eid: &str, src: &ImportSrc, m: &ImportMeta) -> Result<Added, ImportErr> {
        let tree = self.tree().0;
        let m = &ImportMeta { folders: m.folders.iter().filter(|f| tree.folders.contains_key(*f)).cloned().collect(), ..m.clone() };
        let scope = tree.scope_of(&m.folders);
        let (fname, len) = match &src.original {
            ImportBytes::Path(p) => (p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), std::fs::metadata(p).map_err(|e| self.import_error(e.to_string()))?.len()),
            ImportBytes::Stream { name, len, .. } => (name.clone(), *len),
        };
        let id = gleanash_store::new_id();
        // A video's frame is the shell's thumbnail of the file on disk, so a video from a
        // path is sealed from the file whatever its size, and asked for after the dedupe check.
        let video_path = match &src.original {
            ImportBytes::Path(p) if crate::shellthumb::is_video(p) => Some(p),
            _ => None,
        };
        let (stem, mut file) = if len <= INLINE_IMPORT && video_path.is_none() {
            let bytes = match &src.original {
                ImportBytes::Path(p) => std::fs::read(p).map_err(|e| self.import_error(e.to_string()))?,
                ImportBytes::Stream { open, .. } => {
                    let mut v = Vec::with_capacity(len as usize);
                    open().map_err(|e| self.import_error(e))?.read_to_end(&mut v).map_err(|e| self.import_error(e.to_string()))?;
                    v
                }
            };
            let ch = crypto::content_hash(&bytes);
            if let Some(a) = self.import_hit(b, &scope, &ch, m)? {
                return Ok(a);
            }
            self.store_blobs_hashed(&id, &bytes, &fname, ch).map_err(|e| self.import_error(e))?
        } else {
            let sealed = match &src.original {
                ImportBytes::Path(p) => self.seal_path_streaming(&id, p),
                ImportBytes::Stream { name, open, .. } => open().and_then(|r| self.seal_stream(&id, name, r)),
            };
            let (stem, file) = sealed.map_err(|e| self.import_error(e))?;
            match self.import_hit(b, &scope, &file.ch, m) {
                Ok(None) => (stem, file),
                r => {
                    let _ = self.store.drop_blob(&id, BlobKind::Original);
                    return r.map(|a| a.unwrap_or(Added::Unchanged(String::new())));
                }
            }
        };
        // A bookmark: its picture as the preview (the original is the `.url`
        // file); an archive's item: its own preview (a video's frame).
        if let Some(p) = src.preview.as_ref().filter(|_| !file.has_thumb) {
            let made = match p {
                ImportPreview::Picture(p) => std::fs::read(p).ok().and_then(|b| crate::backend::make_preview(&b)),
                ImportPreview::Ready(made) => Some(made.clone()),
            };
            if let Some(made) = made {
                self.attach_preview(&id, &mut file, made);
            }
        }
        if let Some(p) = video_path {
            self.attach_video_frame(&id, &mut file, p);
        }
        if m.added > 0 {
            file.added = m.added;
        }
        let ch = file.ch.clone();
        let doc = {
            let mut c = lock(&self.clock);
            let now = now_ms();
            let name = if m.name.trim().is_empty() { stem } else { crate::names::composed(&m.name) };
            let mut d = ItemDoc::new(&name, file, &mut c, now);
            for f in &m.folders {
                d.add_folder(f, &mut c, now);
            }
            for t in &m.tags {
                d.add_tag(t, &mut c, now);
            }
            if m.star > 0 {
                d.set_star(m.star, &mut c, now);
            }
            if !m.annotation.is_empty() {
                d.set_annotation(&m.annotation, &mut c, now);
            }
            if !m.url.is_empty() {
                d.set_url(&m.url, &mut c, now);
            }
            if m.trashed {
                d.set_trashed(true, &mut c, now);
            }
            d
        };
        b.bytes += len;
        b.by_ch.insert((scope, ch), b.items.len());
        b.items.push(Pending { eid: eid.to_string(), id, doc });
        Ok(Added::New)
    }

    /// A mood board of an archive as a new board here: the fields of `m` and
    /// the elements, in one commit; its id. A picture of an item here that is behind a lock the board
    /// is not stays out, as when it is put on by hand.
    pub(crate) fn import_board(&self, m: &ImportMeta, elements: board::Elements) -> Result<String, ImportErr> {
        let keys = self.keys();
        let id = gleanash_store::new_id();
        let fk = crypto::b64e(&crypto::random::<32>());
        self.commit_with(|rep| -> Res<Vec<Op>> {
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            let merger = lock(&self.merger);
            let mut c = lock(&self.clock);
            let now = now_ms();
            let added = if m.added > 0 { m.added } else { now as i64 };
            let file = FileInfo { ext: board::EXT.into(), mime: board::MIME.into(), added, fk: fk.clone(), board: Some(board::BoardInfo { v: board::VERSION }), ..Default::default() };
            let mut d = ItemDoc::new(&m.name, file, &mut c, now);
            for f in m.folders.iter().filter(|f| tree.folders.contains_key(*f)) {
                d.add_folder(f, &mut c, now);
            }
            for t in &m.tags {
                d.add_tag(t, &mut c, now);
            }
            if m.star > 0 {
                d.set_star(m.star, &mut c, now);
            }
            if !m.annotation.is_empty() {
                d.set_annotation(&m.annotation, &mut c, now);
            }
            if !m.url.is_empty() {
                d.set_url(&m.url, &mut c, now);
            }
            if m.trashed {
                d.set_trashed(true, &mut c, now);
            }
            let all = board::Edit { put: elements.clone(), del: vec![] };
            if board::edit(merger.view(), &mut d, &all, &mut c, now).is_err() {
                // One at a time: what the board may not take does not keep out the rest.
                for (eid, e) in &elements {
                    let one = board::Edit { put: [(eid.clone(), e.clone())].into(), del: vec![] };
                    let _ = board::edit(merger.view(), &mut d, &one, &mut c, now);
                }
            }
            Ok(vec![item_op(&keys, &id, &d, key_for(&tree, &d).as_deref())?])
        })
        .map_err(|e| self.import_error(store_err(e)))?
        .map_err(|e| self.import_error(e))?;
        self.after_local(std::slice::from_ref(&id));
        Ok(id)
    }

    /// Commit the batch's items in one commit. An item that cannot be sealed
    /// now (a locked folder closed meanwhile) fails alone and its files go.
    /// Out of space: the store keeps the commit and saves it when it can
    /// so the files stay; the import stops.
    pub(crate) fn import_flush(&self, b: &mut Batch) -> Flushed {
        let items = std::mem::take(&mut b.items);
        b.by_ch.clear();
        b.bytes = 0;
        if items.is_empty() {
            return Flushed::default();
        }
        let keys = self.keys();
        let mut bad: Vec<usize> = vec![];
        let r = self.commit_with(|rep| -> Res<Vec<Op>> {
            bad.clear();
            let tree = Tree::build(&self.folder_docs(&keys, rep));
            let mut ops = vec![];
            for (i, p) in items.iter().enumerate() {
                match item_op(&keys, &p.id, &p.doc, key_for(&tree, &p.doc).as_deref()) {
                    Ok(op) => ops.push(op),
                    Err(_) => bad.push(i),
                }
            }
            Ok(ops)
        });
        let drop_files = |p: &Pending| {
            let _ = self.store.drop_blob(&p.id, BlobKind::Original);
            let _ = self.store.drop_blob(&p.id, BlobKind::Thumb);
        };
        match r {
            Ok(Ok(_)) => {
                let mut out = Flushed::default();
                for (i, p) in items.into_iter().enumerate() {
                    if bad.contains(&i) {
                        drop_files(&p);
                        out.failed.push(p.eid);
                    } else {
                        out.done.push((p.eid, p.id));
                    }
                }
                self.after_local(&[]);
                out
            }
            Err(e) if e.is_full() => {
                self.refresh();
                Flushed { stop: Some(store_err(e)), ..Default::default() }
            }
            Ok(Err(e)) => {
                items.iter().for_each(drop_files);
                Flushed { failed: items.into_iter().map(|p| p.eid).collect(), stop: Some(e), done: vec![] }
            }
            Err(e) => {
                items.iter().for_each(drop_files);
                Flushed { failed: items.into_iter().map(|p| p.eid).collect(), stop: Some(store_err(e)), done: vec![] }
            }
        }
    }
}
