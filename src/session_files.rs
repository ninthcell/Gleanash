//! Sealed files, streaming (docs/FILE_FORMAT.md): opening a held preview or
//! original for ranged reads, streaming it out (export, open, drag), sealing
//! a large file into the store while hashing it, and the checks the sync
//! engine asks for (whole file, and segments of a download as they arrive).
//! No function here holds a whole segmented original in memory.

use super::*;
use gleanash_fileseal::{self as fileseal, Opener, PrefixVerifier, ReadAt, SealReader};
use gleanash_sync::native::{BlobSrc, SegFeed};
use std::io::{Read, Write};

/// A held file opened for reading: ranges decrypt only the segments they
/// cover; the source is the original's file or the preview's bytes.
pub type FileReader = Opener<Box<dyn ReadAt + Send + Sync>>;

/// Files up to this size are imported from memory (decoded for their
/// preview); larger ones are sealed while they are read, without a preview of
/// their own (a video's, of any size, comes from the shell: `shellthumb`).
pub const INLINE_IMPORT: u64 = 64 << 20;

fn which_name(kind: BlobKind) -> &'static str {
    match kind {
        BlobKind::Thumb => "thumb",
        BlobKind::Original => "original",
    }
}

fn kind_of(which: &str) -> BlobKind {
    if which == "thumb" {
        BlobKind::Thumb
    } else {
        BlobKind::Original
    }
}

/// Does `src` open under the item's file key (`fk` as the record holds it)?
/// Streaming: one segment in memory.
pub(crate) fn verify_src(fk_b64: &str, id: &str, kind: BlobKind, src: BlobSrc) -> bool {
    let Some(fk) = crypto::b64d(fk_b64).and_then(|b| crypto::key_from(&b)) else { return false };
    let aad = crypto::file_aad(id, which_name(kind));
    match src {
        BlobSrc::Probe => false,
        BlobSrc::Mem(b) => fileseal::verify(b, &fk, &aad).is_ok(),
        BlobSrc::File(f, _) => fileseal::verify(f, &fk, &aad).is_ok(),
    }
}

/// A finished download no key makes acceptable: a large file of the legacy
/// format, which only opens whole in memory (`fileseal::LEGACY_PEER_MAX`).
pub(crate) fn refuse_download(f: &std::fs::File) -> bool {
    fileseal::refused_from_peer(f).unwrap_or(true)
}

/// The segment check of a download ([`SegFeed`] over [`PrefixVerifier`]).
struct Feed(PrefixVerifier);

impl SegFeed for Feed {
    fn feed(&mut self, data: &[u8]) -> Result<Option<u64>, ()> {
        self.0.feed(data).map_err(|_| ())
    }
    fn more_follows(&mut self) -> Result<Option<u64>, ()> {
        self.0.more_follows().map_err(|_| ())
    }
}

/// A segment check for a download of record `id`'s file, if its key is known here.
pub(crate) fn seg_feed(fk_b64: &str, id: &str, kind: BlobKind) -> Option<Box<dyn SegFeed>> {
    let fk = crypto::key_from(&crypto::b64d(fk_b64)?)?;
    Some(Box::new(Feed(PrefixVerifier::new(&fk, &crypto::file_aad(id, which_name(kind))))))
}

/// An original still arriving, as a source of sealed bytes
/// (`gleanash_store::PartReader`): its size is the sealed length the finished
/// file will have; only the verified prefix reads, the rest is `NotYet`.
struct PartSrc(Arc<gleanash_store::PartReader>);

impl ReadAt for PartSrc {
    fn size(&self) -> std::io::Result<u64> {
        Ok(self.0.size())
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        self.0.read_exact_at(buf, off)
    }
}

/// Why an original that is still arriving could not be opened for reading.
#[derive(Debug)]
pub enum PartOpenError {
    /// Nothing of this entry is being received (or it does not publish yet).
    None,
    /// Not even the header is verified yet; `generation` is the download's.
    NotYet { generation: u64 },
    /// The download was discarded, restarted or finished while opening.
    Changed { generation: u64 },
    Failed(String),
}

impl PartOpenError {
    /// An `io::Error` from the part's reader, or the opener's other errors.
    fn of(e: fileseal::Error) -> PartOpenError {
        let part = match &e {
            fileseal::Error::Io(io) => gleanash_store::part_error(io),
            _ => None,
        };
        match part {
            Some(gleanash_store::PartError::NotYet { generation, .. }) => PartOpenError::NotYet { generation },
            Some(gleanash_store::PartError::Changed { generation }) => PartOpenError::Changed { generation },
            // Not the held file: no quarantine, no re-fetch from here.
            _ => PartOpenError::Failed(e.to_string()),
        }
    }
}

/// An original being received, opened for ranged reads: the record whose
/// part it is, the reader (the published prefix) and the opened file.
pub struct PartFile {
    pub record: String,
    pub part: Arc<gleanash_store::PartReader>,
    pub file: FileReader,
}

impl Session {
    /// The record of entry `id` whose original is being received here and
    /// can be read as it arrives (it published its total).
    pub fn part_source(&self, id: &str) -> Option<String> {
        self.entry_records(id).into_iter().find(|r| self.store.part_pub(r).is_some_and(|p| p.state().live && p.state().total > 0))
    }

    /// Open the original of entry `id` that is still arriving, for ranged
    /// reads of the part that is verified so far.
    /// Only segments whose tags passed are ever returned; the rest
    /// is `NotYet`. A part is never quarantined or healed from here: it is
    /// not a held file.
    pub fn open_part(&self, id: &str, tag: Option<&str>) -> Result<PartFile, PartOpenError> {
        let record = self.part_source(id).ok_or(PartOpenError::None)?;
        let fk = self.item_of(&record).map(|i| i.fk).filter(|k| !k.is_empty()).ok_or(PartOpenError::None)?;
        let fk = crypto::b64d(&fk).and_then(|b| crypto::key_from(&b)).ok_or(PartOpenError::None)?;
        let part = match self.store.part_reader(&record) {
            Ok(p) => Arc::new(p.with_tag(tag.map(String::from))),
            Err(e) => {
                return Err(match gleanash_store::part_error(&e) {
                    Some(gleanash_store::PartError::Changed { generation }) => PartOpenError::Changed { generation },
                    _ if e.kind() == std::io::ErrorKind::NotFound => PartOpenError::None,
                    _ => PartOpenError::Failed(e.to_string()),
                })
            }
        };
        let src: Box<dyn ReadAt + Send + Sync> = Box::new(PartSrc(part.clone()));
        match Opener::new(src, &fk, &crypto::file_aad(&record, "original")) {
            Ok(file) => Ok(PartFile { record, part, file }),
            Err(e) => Err(PartOpenError::of(e)),
        }
    }

    /// A player asks for the segment `seg` of the original of `record` that is
    /// still arriving, and it is not in the verified front: ask the peers for a
    /// window of segments from there into the memory ranges of its playback
    /// Asks nothing when the segment is less
    /// than `RANGE_NEAR` past the verified front, the range is asked for already, the playback holds its limit, or earlier requests failed
    /// (the player then waits for the main download, as without ranges).
    pub fn ask_part_range(&self, record: &str, part: &gleanash_store::PartReader, g: fileseal::Geometry, seg: u64) {
        use gleanash_store::{range_window, RangeClaim};
        let Some((off, len)) = range_window(part.size(), g.seg_log, g.segment_offset(seg)) else { return };
        let share = part.share();
        if !share.range_is_far(off) {
            return; // the download is about to bring it
        }
        if let RangeClaim::Ask { off, len } = share.range_claim(part.tag(), off, len) {
            if !self.want_range(record, off, len) {
                // No sync engine: nothing will come.
                share.range_failed(off, "offline");
            }
        }
    }

    /// Ask the sync engine for sealed bytes `off..off+len` of the original of
    /// `record` (a range preview). False: it does not run.
    fn want_range(&self, record: &str, off: u64, len: u64) -> bool {
        let mut sent = false;
        self.with_node(|n| {
            n.want_range(record, off, len);
            sent = true;
        });
        sent
    }

    /// Open the held file of **record** `id` with its record's file key.
    /// A file that does not open is put aside and fetched again (A3).
    pub fn open_record_file(&self, id: &str, which: &str) -> Res<FileReader> {
        let kind = kind_of(which);
        let fk = self.item_of(id).map(|i| i.fk).filter(|k| !k.is_empty()).ok_or(tr("파일 키가 없습니다"))?;
        let fk = crypto::b64d(&fk).and_then(|b| crypto::key_from(&b)).ok_or(tr("파일 키가 없습니다"))?;
        if kind == BlobKind::Original && self.is_cache() {
            self.store.touch_original(id); // the ones not opened for the longest time go first (session_cache.rs)
        }
        let src: Box<dyn ReadAt + Send + Sync> = match self.store.open_blob(id, kind) {
            Ok(gleanash_store::BlobData::File(f)) => Box::new(f),
            Ok(gleanash_store::BlobData::Mem(b)) => Box::new(b),
            Err(_) => return Err(tr("이 파일은 아직 이 기기에 없습니다").into()),
        };
        match Opener::new(src, &fk, &crypto::file_aad(id, which)) {
            Ok(o) => Ok(o),
            Err(e) => Err(self.file_failed(id, kind, e)),
        }
    }

    /// The held file of entry `id` (of a merged entry: whichever of its
    /// records has it here), opened for streaming reads; and that record.
    pub fn file_reader(&self, id: &str, which: &str) -> Res<(String, FileReader)> {
        let src = self.blob_source(id, kind_of(which));
        let r = self.open_record_file(&src, which)?;
        Ok((src, r))
    }

    /// A read of an opened file failed: damaged (put aside, fetched again)
    /// or an I/O error. The message for the user.
    pub fn file_failed(&self, record: &str, kind: BlobKind, e: fileseal::Error) -> String {
        if e.not_authentic() {
            // Damaged, or sealed with another file key: fetch it again.
            self.heal_blob(record, kind);
            tr("파일이 손상되어 다른 기기에서 다시 받아 옵니다").into()
        } else {
            e.to_string()
        }
    }

    /// Stream the decrypted file of entry `id` into `w`, a segment at a
    /// time (export, open in another program, drag out). Returns its length.
    pub fn copy_file_to(&self, id: &str, which: &str, w: &mut dyn Write) -> Res<u64> {
        let (rec, r) = self.file_reader(id, which)?;
        r.copy_to(w).map_err(|e| self.file_failed(&rec, kind_of(which), e))
    }

    /// Write the decrypted original of entry `id` to `path` (through a new
    /// temporary file next to it, renamed when complete), with the Mark of
    /// the Web.
    pub fn write_original_to(&self, id: &str, path: &Path) -> Res<u64> {
        let (tmp, f) = crate::export::create_part(path).map_err(|e| e.to_string())?;
        let res = (|| {
            let mut f = std::io::BufWriter::with_capacity(1 << 16, f);
            let n = self.copy_file_to(id, "original", &mut f)?;
            f.flush().map_err(|e| e.to_string())?;
            drop(f);
            crate::export::mark_from_internet(&tmp);
            std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
            Ok(n)
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res
    }

    /// Seal an original from a stream into the store (`tmp/`, fsynced, put
    /// in place), hashing its plaintext in the same pass. Returns its
    /// length and content hash (`ch`).
    pub(crate) fn seal_original_from(&self, id: &str, fk: &Key, src: &mut dyn Read) -> Res<(u64, String)> {
        let mut r = SealReader::new(fk, &crypto::file_aad(id, "original"), src).hashing();
        self.store.put_original(id, &mut r).map_err(|e| e.to_string())?;
        let h = r.sha256().ok_or("the original was not read to its end")?;
        Ok((r.plain_len(), crypto::b64e(&h)))
    }

    /// Add a file from disk. Small files go through [`Session::add_file_ex`]
    /// (decoded for a preview); larger ones are sealed while they are read,
    /// never held in memory, and get no preview. Videos always take that way:
    /// their frame is the shell's thumbnail of the file on disk, taken once
    /// the file is known to be new.
    pub fn add_path(&self, path: &Path, folder: Option<&str>, url: &str) -> Res<(Item, bool)> {
        let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let len = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
        if len <= INLINE_IMPORT && !crate::shellthumb::is_video(path) {
            let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            return self.add_file_ex(&b, &name, folder, url);
        }
        let id = gleanash_store::new_id();
        let (stem, mut file) = self.seal_path_streaming(&id, path)?;
        // Already in the library: the copy just sealed goes.
        let tree = self.tree().0;
        let folder = folder.filter(|f| tree.folders.contains_key(*f));
        let scope = folder.and_then(|f| tree.scope_of(&[f.to_string()]));
        let existing = lock(&self.merger).find(scope.as_deref(), &file.ch).map(String::from);
        if let Some(rep) = existing {
            let _ = self.store.drop_blob(&id, BlobKind::Original);
            let folders: Vec<String> = folder.map(String::from).into_iter().collect();
            self.edit_items(&[rep.clone()], &|d, c, now| {
                dedupe::apply_add(d, &folders, &[], url, c, now);
                Ok(())
            })?;
            let id = lock(&self.merger).view().shown_as(&rep).unwrap_or(&rep).to_string();
            return self.item_of(&id).map(|it| (it, true)).ok_or_else(|| tr("항목이 없습니다").into());
        }
        self.attach_video_frame(&id, &mut file, path);
        match self.commit_new_file(&id, stem, file, folder, url) {
            Ok(it) => Ok((it, false)),
            Err(e) => {
                let _ = self.store.drop_blob(&id, BlobKind::Original);
                let _ = self.store.drop_blob(&id, BlobKind::Thumb);
                Err(e)
            }
        }
    }

    /// Seal `made` (bytes, width, height, palette, shares) as the preview of new item `id` and record it in
    /// `file`. False when the key is unreadable or the store refuses (the item then has none).
    pub(crate) fn attach_preview(&self, id: &str, file: &mut FileInfo, made: crate::backend::MadePreview) -> bool {
        let Some(fk) = crypto::b64d(&file.fk).and_then(|k| crypto::key_from(&k)) else { return false };
        let (thumb, w, h, pal, pal_w) = made;
        if self.store.put_preview(id, &crypto::seal_file(&fk, id, "thumb", &thumb)).is_err() {
            return false;
        }
        file.has_thumb = true;
        file.width = w;
        file.height = h;
        file.set_palette(pal, pal_w);
        true
    }

    /// A video added from `path` gets the frame the shell makes of it as its preview, in the same
    /// commit as the item. Nothing is done for another kind of file, a file
    /// that has a preview already, or a video the shell makes no picture of: the page then makes
    /// the frame when the card is shown (`web/js/5h-video.js`).
    pub(crate) fn attach_video_frame(&self, id: &str, file: &mut FileInfo, path: &Path) {
        if file.has_thumb || !file.mime.starts_with("video/") {
            return;
        }
        if let Some(made) = crate::shellthumb::video_frame(path).and_then(|img| crate::backend::preview_of(&img)) {
            self.attach_preview(id, file, made);
        }
    }

    /// Seal the original of new item `id` from a file on disk while it is
    /// read (never whole in memory; no preview), hashing it in the same pass.
    /// Returns the name (the file's stem) and the file fields (`added` = now;
    /// the date taken is read from the file's metadata).
    pub(crate) fn seal_path_streaming(&self, id: &str, path: &Path) -> Res<(String, FileInfo)> {
        let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (name, mut file) = self.seal_stream(id, &name, Box::new(f))?;
        if let Some(t) = super::taken_of_path(path, now_ms() as i64) {
            file.taken = t.taken;
            file.taken_off = t.taken_off;
        }
        Ok((name, file))
    }

    /// [`Session::seal_path_streaming`] from any stream (an archive's
    /// original, decrypted a segment at a time): `name` is its file name.
    pub(crate) fn seal_stream(&self, id: &str, name: &str, mut f: Box<dyn Read>) -> Res<(String, FileInfo)> {
        let name = crate::names::composed(name);
        let mut head = vec![0u8; 64];
        let mut hn = 0;
        while hn < head.len() {
            match f.read(&mut head[hn..]).map_err(|e| e.to_string())? {
                0 => break,
                k => hn += k,
            }
        }
        head.truncate(hn);
        let mut src = std::io::Cursor::new(head.clone()).chain(std::io::BufReader::with_capacity(1 << 16, f));
        let fk: Key = crypto::random();
        let (size, ch) = self.seal_original_from(id, &fk, &mut src)?;
        let (stem, mut ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && !e.is_empty() && e.len() <= 5 => (s.to_string(), e.to_ascii_lowercase()),
            _ => (name.clone(), String::new()),
        };
        if ext.is_empty() {
            ext = image::guess_format(&head).ok().and_then(|g| g.extensions_str().first().copied()).unwrap_or("").to_string();
        }
        if ext == "jpeg" {
            ext = "jpg".into();
        }
        let now = now_ms() as i64;
        let file = FileInfo {
            mime: image::guess_format(&head).map(|g| g.to_mime_type().to_string()).unwrap_or_else(|_| mime_for_ext(&ext).to_string()),
            ext,
            size,
            added: now,
            fk: crypto::b64e(&fk),
            ch,
            ..Default::default()
        };
        let name = if stem.trim().is_empty() { format!("file-{}", now / 1000) } else { stem.trim().to_string() };
        Ok((name, file))
    }
}

#[cfg(test)]
#[path = "session_files_tests.rs"]
mod tests;
