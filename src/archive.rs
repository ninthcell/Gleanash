//! The Gleanash archive: the content of a library in one file, in
//! two forms that carry neither the room's keys (`keys.json`, `keyring.json`) nor any store state.
//!
//! ```text
//! file  = MAGIC(8) ‖ VERSION(1) ‖ LEN(4, BE) ‖ head JSON ‖ BODY
//! E3a   head = {lib, salt, iter, wrapped_ak, aid}        wrapped_ak = seal(KEK(archive password), AK)
//!       BODY = a segmented sealed file (docs/FILE_FORMAT.md) under AK,
//!              aad "gleanash:archive:" ‖ hex(SHA-256(everything before BODY))
//! E3b   head = {lib, plain: true}
//!       BODY = the entries as they are, then the end mark with a SHA-256 of them
//! plain = ('E' ‖ name_len(2) ‖ name ‖ method(1) ‖ stored_len(8) ‖ raw_len(8) ‖ bytes)*
//!         ‖ 'Z' ‖ count(8) ‖ raw_total(8) [‖ sha256(32), E3b]
//! ```
//!
//! The entries: `dump.json` (the documents, `backup::Dump`: deflated JSON), then for E3a `thumbs.idx`
//! (deflated) and `thumbs.pack`, for E3b the plain previews of items that have no original of their
//! own (`previews/xx/<id>.bin`), then the originals `files/xx/<id>.bin` in the order of their names.
//! E3a keeps the originals and the previews sealed under their items' file keys, as the library has
//! them. E3b holds the originals unsealed (a closed locked folder's items stay sealed bytes, as the
//! dump says). The first format (VERSION 1: `keys` and `keyring` in the head, opened by the
//! library's password) is read, not written.
//!
//! The body of E3a gives integrity through its segments: a changed byte, a reordering, a changed
//! head and a cut (an export that did not end) all fail authentication. E3b has the end mark and its
//! hash: a cut or a changed byte is found when the file is read to its end.

use crate::backup::{Dump, DUMP_VERSION};
use crate::crypto::{self, Key};
use crate::eagle::{ImportMap, Outcome, ProtectedFolder};
use crate::export::{file_name, part_of, remove_all, write_error, ExportOutcome, ExportProgress, Part};
use crate::i18n::tr;
use crate::member::{KeyRing, Ring};
use crate::session::session_import::{Added, Batch, EFolder, ImportBytes, ImportErr, ImportMeta, ImportPreview, ImportSrc};
use crate::session::{Locked, Res, Session};
use gleanash_fileseal::{self as fileseal, FileCipher, Header, Opener, ReadAt};
use gleanash_shared::{Folder, Item};
use gleanash_store::backup::{original_name, DumpIn, Previews};
use gleanash_store::KeyBundle;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

pub const MAGIC: [u8; 8] = [0x89, b'G', b'L', b'A', b'R', b'C', b'\r', b'\n'];
/// The version of the archives written now (E3a and E3b).
pub const VERSION: u8 = 2;
/// The first format: the library's keys in the head. Read only.
const VERSION_V1: u8 = 1;
/// The file name extension.
pub const EXT: &str = "gleanash";
const MAX_HEAD: u32 = 1 << 20;
const STORED: u8 = 0;
const DEFLATE: u8 = 1;
/// The largest content of a metadata entry; `None` for the files (originals, the preview pack, plain
/// previews), which are stored, never deflated. A small deflated stream can name gigabytes, and the
/// reader keeps these entries whole. A document is about 2 KB, so 1 GiB is some 500,000 items.
fn meta_max(name: &str) -> Option<u64> {
    Some(match name {
        "keys.json" => 1 << 20,
        "keyring.json" => 16 << 20,
        "graves.json" => 64 << 20,
        "thumbs.idx" => 256 << 20,
        "library.json" => 1 << 30,
        "dump.json" => 1 << 30,
        _ => return None,
    })
}
/// The previews of a plain archive are held in memory while the originals are read.
const MAX_PREVIEW: u64 = 64 << 20;
const MAX_PREVIEWS: u64 = 1 << 30;
/// Items per commit, and bytes (as the Eagle import).
const CHUNK: usize = crate::eagle::CHUNK;
const CHUNK_BYTES: u64 = crate::eagle::CHUNK_BYTES;

/// What kind of archive a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// E3a: sealed under a password of its own.
    Encrypted,
    /// E3b: no password.
    Plain,
    /// The first format: the library's keys in the head, opened by the library's password.
    Legacy,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Encrypted => "encrypted",
            Kind::Plain => "plain",
            Kind::Legacy => "legacy",
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The archive's head (readable without the password).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Head {
    pub lib: String,
    /// E3b.
    #[serde(skip_serializing_if = "is_false")]
    pub plain: bool,
    /// E3a: the password's salt and iterations, AK sealed under the key they make
    /// (`seal(KEK, "gleanash:archive:<aid>", AK)`, base64), and 16 random bytes (base64) naming the archive.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub salt: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub iter: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub wrapped_ak: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub aid: String,
    /// The first format only: `keys.json` and `keyring.json` of the library, and AK sealed under a library key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keys: Option<KeyBundle>,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub keyring: Value,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ak: String,
}

fn ak_aad(aid: &str) -> String {
    format!("gleanash:archive:{aid}")
}

fn body_aad(head: &[u8]) -> String {
    let h = sha2::Sha256::digest(head);
    format!("gleanash:archive:{}", h.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn damaged() -> String {
    tr("아카이브가 손상되었거나 끝까지 쓰이지 않았습니다").to_string()
}

fn not_archive() -> String {
    tr("Gleanash 아카이브가 아닙니다").to_string()
}

fn wrong_password() -> String {
    tr("비밀번호가 틀렸습니다").to_string()
}

/// The name of a file of `dir` (`files`, `previews`) in an archive: `<dir>/ab/<id>.bin`.
fn shard_name(dir: &str, id: &str) -> String {
    format!("{dir}/{}/{id}.bin", id.get(..2).unwrap_or("__"))
}

// ---------------------------------------------------------------- writing

/// Where the entries go: `digest` is the hash of what was written so far, when the body is not sealed
/// (the end mark carries it).
trait Out: Write {
    fn digest(&self) -> Option<[u8; 32]> {
        None
    }
}

/// The body as it is written: plaintext in, sealed segments out. A segment
/// is sealed only once more follows (or at the end, as the final one).
struct SealWriter<W: Write> {
    out: W,
    cipher: FileCipher,
    seg: usize,
    buf: Vec<u8>,
    i: u64,
}

impl<W: Write> SealWriter<W> {
    fn new(mut out: W, ak: &Key, aad: &str) -> std::io::Result<SealWriter<W>> {
        let h = Header::random(fileseal::SEG_LOG);
        out.write_all(&h.to_bytes())?;
        let seg = h.seg_size() as usize;
        Ok(SealWriter { out, cipher: FileCipher::new(ak, aad, &h), seg, buf: Vec::with_capacity(2 * seg), i: 0 })
    }
    fn finish(mut self) -> std::io::Result<W> {
        let mut last = std::mem::take(&mut self.buf);
        self.cipher.seal_segment(self.i, true, &mut last);
        self.out.write_all(&last)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

impl<W: Write> Write for SealWriter<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        // At most one segment at a time, so the buffer stays below two.
        let b = &b[..b.len().min(self.seg)];
        self.buf.extend_from_slice(b);
        while self.buf.len() > self.seg {
            if self.i + 1 >= fileseal::MAX_SEGMENTS {
                return Err(std::io::Error::other("archive too large"));
            }
            let rest = self.buf.split_off(self.seg);
            let mut cur = std::mem::replace(&mut self.buf, rest);
            self.cipher.seal_segment(self.i, false, &mut cur);
            self.out.write_all(&cur)?;
            self.i += 1;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<W: Write> Out for SealWriter<W> {}

/// The body of a plain archive as it is written, hashed.
struct HashWriter<W: Write> {
    out: W,
    h: sha2::Sha256,
}

impl<W: Write> Write for HashWriter<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.out.write(b)?;
        self.h.update(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

impl<W: Write> Out for HashWriter<W> {
    fn digest(&self) -> Option<[u8; 32]> {
        Some(self.h.clone().finalize().into())
    }
}

/// Entries into the body.
struct Entries<W: Out> {
    w: W,
    count: u64,
    raw_total: u64,
}

impl<W: Out> Entries<W> {
    fn head(&mut self, name: &str, method: u8, stored: u64, raw: u64) -> std::io::Result<()> {
        let mut h = Vec::with_capacity(name.len() + 20);
        h.push(b'E');
        h.extend_from_slice(&(name.len() as u16).to_be_bytes());
        h.extend_from_slice(name.as_bytes());
        h.push(method);
        h.extend_from_slice(&stored.to_be_bytes());
        h.extend_from_slice(&raw.to_be_bytes());
        self.w.write_all(&h)?;
        self.count += 1;
        self.raw_total += raw;
        Ok(())
    }
    /// A metadata entry, deflated.
    fn bytes(&mut self, name: &str, raw: &[u8]) -> std::io::Result<()> {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(raw)?;
        let c = z.finish()?;
        self.head(name, DEFLATE, c.len() as u64, raw.len() as u64)?;
        for chunk in c.chunks(1 << 16) {
            self.w.write_all(chunk)?;
        }
        Ok(())
    }
    /// A small file held in memory, stored.
    fn stored(&mut self, name: &str, b: &[u8]) -> std::io::Result<()> {
        self.head(name, STORED, b.len() as u64, b.len() as u64)?;
        self.w.write_all(b)
    }
    /// `len` bytes of `r`, stored (it must give exactly that many).
    fn stream(&mut self, name: &str, r: &mut dyn Read, len: u64) -> std::io::Result<()> {
        self.head(name, STORED, len, len)?;
        let mut buf = vec![0u8; 1 << 16];
        let mut left = len;
        while left > 0 {
            let want = (buf.len() as u64).min(left) as usize;
            let k = r.read(&mut buf[..want])?;
            if k == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            self.w.write_all(&buf[..k])?;
            left -= k as u64;
        }
        Ok(())
    }
    /// The first `len` bytes of a file, stored. `Ok(None)`: the file is not
    /// there (an original swept meanwhile: its record is dead past its grace).
    fn file(&mut self, name: &str, path: &Path, len: Option<u64>) -> std::io::Result<Option<u64>> {
        let f = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let n = match len {
            Some(n) => n,
            None => f.metadata()?.len(),
        };
        self.stream(name, &mut f.take(n), n)?;
        Ok(Some(n))
    }
    /// The end mark; the writer is given back (a sealed body is finished by its owner).
    fn end(mut self) -> std::io::Result<W> {
        let mut z = vec![b'Z'];
        z.extend_from_slice(&self.count.to_be_bytes());
        z.extend_from_slice(&self.raw_total.to_be_bytes());
        // The hash covers what came before the mark (an unsealed body only).
        let d = self.w.digest();
        self.w.write_all(&z)?;
        if let Some(d) = d {
            self.w.write_all(&d)?;
        }
        Ok(self.w)
    }
}

/// How an archive is made.
pub struct Make<'a> {
    /// E3b: no password, the originals unsealed.
    pub plain: bool,
    /// E3a: the archive's own password (not the library's).
    pub password: &'a str,
}

/// The file key of an item's original in the dump, by item id: `Some(fk)` for a document in the clear,
/// `None` for one that is sealed (its file is carried as it is).
fn file_keys(d: &Dump) -> HashMap<&str, Option<&str>> {
    let docs = d.docs.iter().map(|x| (x.kind.as_str(), x.id.as_str(), x.doc.as_ref(), !x.sealed.is_empty()));
    let recent = d.recent.iter().map(|x| (x.kind.as_str(), x.id.as_str(), x.doc.as_ref(), !x.sealed.is_empty()));
    docs.chain(recent)
        .filter(|(k, ..)| *k == gleanash_core::merge::kind::ITEM)
        .filter_map(|(_, id, doc, sealed)| match (doc, sealed) {
            (Some(doc), _) => Some((id, Some(doc.pointer("/fk").and_then(|v| v.as_str()).unwrap_or("")))),
            (None, true) => Some((id, None)),
            _ => None,
        })
        .collect()
}

/// A link item or a clip: no original, its preview is what it shows (a plain archive carries it, unsealed).
fn preview_only(doc: &Value) -> bool {
    let has = |p: &str| doc.pointer(p).is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
    has("/has_thumb") && (has("/link") || has("/clip"))
}

/// The archive of the whole library into `dir`: E3a, or E3b with `m.plain`.
pub fn export(s: &Session, dir: &Path, m: &Make, cancel: &AtomicBool, progress: &dyn Fn(&ExportProgress)) -> Res<ExportOutcome> {
    if !m.plain {
        crate::open::check_new_password(m.password, m.password)?;
    }
    let set = s.store().freeze_for_archive().map_err(|e| match e {
        gleanash_store::Error::Full(f) => trf!("{0} 드라이브에 공간이 없어 내보내지 못했습니다", f.drive),
        e => e.to_string(),
    })?;
    let (dump, _unreadable, _) = s.dump_state(&DumpIn { lib: &set.lib, rep: &set.rep, kept: &set.kept, now: set.now }, m.plain);
    let dump_json = serde_json::to_vec(&dump).map_err(|e| e.to_string())?;
    let (head, ak) = if m.plain {
        (Head { lib: set.lib.clone(), plain: true, ..Default::default() }, None)
    } else {
        let ak: Key = crypto::random();
        let salt = crypto::b64e(&crypto::random::<16>());
        let aid = crypto::b64e(&crypto::random::<16>());
        let kek = crypto::kek(m.password, &salt, crypto::ITER).ok_or_else(damaged)?;
        (Head { lib: set.lib.clone(), salt, iter: crypto::ITER, wrapped_ak: crypto::seal_b64(&kek, &ak_aad(&aid), &ak), aid, ..Default::default() }, Some(ak))
    };
    let json = serde_json::to_vec(&head).map_err(|e| e.to_string())?;
    let mut head_bytes = MAGIC.to_vec();
    head_bytes.push(VERSION);
    head_bytes.extend_from_slice(&(json.len() as u32).to_be_bytes());
    head_bytes.extend_from_slice(&json);

    let lib_name = file_name(&s.library().name);
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let base = format!("{} {date}{}", if lib_name == "file" { "Gleanash" } else { &lib_name }, if m.plain { " (plain)" } else { "" });
    let mut fin = dir.join(format!("{base}.{EXT}"));
    let mut i = 2;
    while fin.exists() {
        fin = dir.join(format!("{base} ({i}).{EXT}"));
        i += 1;
    }
    let part = Part::new(fin);
    // A link item, a clip, a mood board or an address-only item has no original to leave out.
    let mut out = ExportOutcome { items: set.live_items, skipped_missing: set.missing.saturating_sub(s.without_original()), ..Default::default() };
    // The files in the order of their names (a reader takes them in one pass).
    let mut originals = set.originals.clone();
    originals.sort_by_cached_key(|(_, id)| original_name(id));
    let keys = file_keys(&dump);
    let total = originals.len();
    let written = (|| -> Result<(), String> {
        let werr = |e: std::io::Error| write_error(dir, &e);
        let mut f = BufWriter::with_capacity(1 << 20, std::fs::OpenOptions::new().write(true).create_new(true).open(&part.part).map_err(werr)?);
        f.write_all(&head_bytes).map_err(werr)?;
        let mut cancelled = false;
        match &ak {
            Some(ak) => {
                let mut en = Entries { w: SealWriter::new(f, ak, &body_aad(&head_bytes)).map_err(werr)?, count: 0, raw_total: 0 };
                // Metadata first: a reader takes the dump before the files.
                en.bytes("dump.json", &dump_json).map_err(werr)?;
                let mut idx = vec![];
                if set.idx.1 > 0 {
                    File::open(&set.idx.0).and_then(|f| f.take(set.idx.1).read_to_end(&mut idx)).map_err(werr)?;
                }
                en.bytes("thumbs.idx", &idx).map_err(werr)?;
                if set.pack.1 > 0 {
                    en.file("thumbs.pack", &set.pack.0, Some(set.pack.1)).map_err(werr)?;
                }
                for (k, (path, id)) in originals.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        break;
                    }
                    progress(&ExportProgress { phase: "items", done: k, total, bytes: out.bytes });
                    if let Some(n) = en.file(&original_name(id), path, None).map_err(werr)? {
                        out.files += 1;
                        out.bytes += n;
                    }
                }
                if cancelled {
                    out.cancelled = true;
                    return Ok(());
                }
                let f = en.end().map_err(werr)?.finish().map_err(werr)?;
                let f = f.into_inner().map_err(|e| werr(e.into_error()))?;
                f.sync_all().map_err(werr)?;
            }
            None => {
                let mut en = Entries { w: HashWriter { out: f, h: sha2::Sha256::new() }, count: 0, raw_total: 0 };
                en.bytes("dump.json", &dump_json).map_err(werr)?;
                // The preview of an item that has no original is what it shows: carried in the clear.
                let mut previews: Vec<(String, String)> = dump
                    .docs
                    .iter()
                    .filter_map(|d| Some((d.id.as_str(), d.doc.as_ref()?)))
                    .filter(|(_, doc)| preview_only(doc))
                    .filter_map(|(id, doc)| Some((id.to_string(), doc.pointer("/fk")?.as_str()?.to_string())))
                    .collect();
                previews.sort_by_cached_key(|(id, _)| shard_name("previews", id));
                for (id, fk) in &previews {
                    let plain = crypto::b64d(fk).and_then(|k| crypto::key_from(&k)).and_then(|k| s.store().read_blob(id, gleanash_store::BlobKind::Thumb, 0, usize::MAX).ok().and_then(|b| gleanash_fileseal::open_bytes(&k, &crypto::file_aad(id, "thumb"), &b).ok()));
                    if let Some(p) = plain {
                        en.stored(&shard_name("previews", id), &p).map_err(werr)?;
                    }
                }
                for (k, (path, id)) in originals.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        break;
                    }
                    progress(&ExportProgress { phase: "items", done: k, total, bytes: out.bytes });
                    let name = original_name(id);
                    match keys.get(id.as_str()) {
                        // A document that could not be read has no key to open its file with: left out.
                        None => {}
                        // Sealed (a closed locked folder's item): the file as it is.
                        Some(None) => {
                            if let Some(n) = en.file(&name, path, None).map_err(werr)? {
                                out.files += 1;
                                out.bytes += n;
                            }
                        }
                        Some(Some(fk)) => {
                            let Some(key) = crypto::b64d(fk).and_then(|k| crypto::key_from(&k)) else {
                                out.failed += 1;
                                continue;
                            };
                            let f = match File::open(path) {
                                Ok(f) => f,
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                                Err(e) => return Err(write_error(dir, &e)),
                            };
                            // A file that does not open with its key is damaged here: left out, counted.
                            let Ok(o) = Opener::new(f, &key, &crypto::file_aad(id, "original")) else {
                                out.failed += 1;
                                continue;
                            };
                            let len = o.len();
                            let mut r = OpenerRead::new(o);
                            let mut fail: Option<String> = None;
                            let mut reading = ReadGuard { inner: &mut r, failed: &mut fail };
                            match en.stream(&name, &mut reading, len) {
                                Ok(()) => {}
                                Err(_) if fail.is_some() => return Err(tr("스크랩북의 원본 하나가 손상되어 있어 내보내지 못했습니다").to_string()),
                                Err(e) => return Err(write_error(dir, &e)),
                            }
                            out.files += 1;
                            out.bytes += len;
                        }
                    }
                }
                if cancelled {
                    out.cancelled = true;
                    return Ok(());
                }
                let w = en.end().map_err(werr)?;
                let f = w.out.into_inner().map_err(|e| werr(e.into_error()))?;
                f.sync_all().map_err(werr)?;
            }
        }
        Ok(())
    })();
    if let Err(e) = written {
        out.stopped = e;
        return Ok(out);
    }
    if out.cancelled {
        return Ok(out);
    }
    // Verify: the file reads to its end, the dump is the frozen state's, the files are all there.
    progress(&ExportProgress { phase: "verify", done: 0, total, bytes: out.bytes });
    let a = read_head(&part.part)?;
    let unlocked = match ak {
        Some(k) => Unlocked::Key(k),
        None => Unlocked::Plain,
    };
    let mut r = a.reader(&unlocked)?;
    let first = r.next()?.filter(|e| e.name == "dump.json").ok_or_else(damaged)?;
    let back = parse_dump(&r.read_all(&first)?, &set.lib)?;
    if back.sum != dump.sum {
        out.stopped = tr("내보낸 아카이브를 열어 보니 스크랩북과 다릅니다. 다시 내보내세요").into();
        return Ok(out);
    }
    let mut files = 0;
    while let Some(e) = r.next()? {
        files += e.name.starts_with("files/") as usize;
        r.skip(&e)?;
    }
    if files != out.files {
        out.stopped = damaged();
        return Ok(out);
    }
    out.bytes = std::fs::metadata(&part.part).map(|m| m.len()).unwrap_or(out.bytes);
    out.path = part.keep()?.to_string_lossy().into_owned();
    Ok(out)
}

/// A reader whose failure is remembered (to tell a damaged original from a failing write).
struct ReadGuard<'a, R: Read> {
    inner: &'a mut R,
    failed: &'a mut Option<String>,
}

impl<R: Read> Read for ReadGuard<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf).inspect_err(|e| *self.failed = Some(e.to_string()))
    }
}

/// The dump `bytes` hold, whole and of library `lib`.
fn parse_dump(bytes: &[u8], lib: &str) -> Res<Dump> {
    let d: Dump = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if d.v != DUMP_VERSION || d.lib != lib || d.sum != d.checksum() {
        return Err(damaged());
    }
    Ok(d)
}

// ---------------------------------------------------------------- reading

/// A file from an offset on, read at positions.
struct At {
    f: File,
    base: u64,
}

impl ReadAt for At {
    fn size(&self) -> std::io::Result<u64> {
        Ok(self.f.metadata()?.len().saturating_sub(self.base))
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        ReadAt::read_exact_at(&self.f, buf, off + self.base)
    }
}

/// The plaintext of an opened sealed file as a stream, a segment at a time.
pub struct OpenerRead<R: ReadAt> {
    o: Opener<R>,
    pos: u64,
    seg: u64,
}

impl<R: ReadAt> OpenerRead<R> {
    pub fn new(o: Opener<R>) -> OpenerRead<R> {
        let seg = o.geometry().map(|g| g.seg_size()).unwrap_or(1 << 16);
        OpenerRead { o, pos: 0, seg }
    }
}

impl<R: ReadAt> Read for OpenerRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let len = self.o.len();
        if self.pos >= len || buf.is_empty() {
            return Ok(0);
        }
        let n = (buf.len() as u64).min(self.seg - self.pos % self.seg).min(len - self.pos);
        let v = self.o.read_range(self.pos, n).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        buf[..v.len()].copy_from_slice(&v);
        self.pos += v.len() as u64;
        Ok(v.len())
    }
}

/// An archive file whose head was read.
pub struct Archive {
    pub head: Head,
    kind: Kind,
    path: PathBuf,
    head_bytes: Vec<u8>,
}

/// What opens an archive's body.
pub enum Unlocked {
    Plain,
    /// E3a: the archive key.
    Key(Key),
    /// The first format: the library's keys and the archive key.
    Legacy(Ring, Key),
}

/// Read and check an archive's head (no password needed).
pub fn read_head(path: &Path) -> Res<Archive> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut pre = [0u8; 13];
    f.read_exact(&mut pre).map_err(|_| not_archive())?;
    if pre[..8] != MAGIC {
        return Err(not_archive());
    }
    if pre[8] != VERSION && pre[8] != VERSION_V1 {
        return Err(trf!("이 아카이브는 이 앱이 모르는 형식(버전 {0})입니다. 앱을 업데이트하세요", pre[8]));
    }
    let n = u32::from_be_bytes([pre[9], pre[10], pre[11], pre[12]]);
    if n == 0 || n > MAX_HEAD {
        return Err(damaged());
    }
    let mut json = vec![0u8; n as usize];
    f.read_exact(&mut json).map_err(|_| damaged())?;
    let head: Head = serde_json::from_slice(&json).map_err(|_| damaged())?;
    // What the head says must be one kind of archive and no other: an archive of the new format has no
    // library keys (a head that carries them is not one this app wrote).
    let kind = match (pre[8], head.plain, head.keys.is_some()) {
        (VERSION_V1, false, true) if !head.ak.is_empty() => Kind::Legacy,
        (VERSION, true, false) if head.wrapped_ak.is_empty() && head.keyring.is_null() && head.ak.is_empty() => Kind::Plain,
        (VERSION, false, false) if !head.wrapped_ak.is_empty() && !head.aid.is_empty() && head.keyring.is_null() && head.ak.is_empty() => Kind::Encrypted,
        _ => return Err(damaged()),
    };
    // Iterations out of bounds (a head made by someone else): refused before any key derivation.
    match kind {
        Kind::Encrypted if !crypto::iter_ok(head.iter) => return Err(damaged()),
        Kind::Legacy if head.keys.as_ref().is_some_and(|k| !crypto::iter_ok(k.iter)) => return Err(damaged()),
        _ => {}
    }
    let mut head_bytes = pre.to_vec();
    head_bytes.extend_from_slice(&json);
    Ok(Archive { head, kind, path: path.to_path_buf(), head_bytes })
}

impl Archive {
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// What the password opens. E3b has no password. E3a: the archive key, if the password is the archive's.
    /// The first format: the library keys, as a library folder opens with `keys.json` and `keyring.json`,
    /// and the archive key.
    pub fn unlock(&self, password: &str) -> Res<Unlocked> {
        match self.kind {
            Kind::Plain => Ok(Unlocked::Plain),
            Kind::Encrypted => {
                let kek = crypto::kek(password, &self.head.salt, self.head.iter).ok_or_else(damaged)?;
                let ak = crypto::open_b64(&kek, &ak_aad(&self.head.aid), &self.head.wrapped_ak).and_then(|b| crypto::key_from(&b)).ok_or_else(wrong_password)?;
                Ok(Unlocked::Key(ak))
            }
            Kind::Legacy => {
                let b = self.head.keys.as_ref().ok_or_else(damaged)?;
                let kr: KeyRing = serde_json::from_value(self.head.keyring.clone()).unwrap_or_default();
                let ring = crate::member::open_with_password(password, &self.head.lib, b, &kr)?;
                // The password opened the library keys: an archive key that does not open is damage.
                let ak = ring.iter().rev().find_map(|k| crypto::open_b64(k, &ak_aad(&self.head.aid), &self.head.ak)).and_then(|b| crypto::key_from(&b)).ok_or_else(damaged)?;
                Ok(Unlocked::Legacy(ring, ak))
            }
        }
    }

    /// The body's entries, read in order.
    pub fn reader(&self, u: &Unlocked) -> Res<Reader> {
        match (self.kind, u) {
            (Kind::Plain, Unlocked::Plain) => self.body_plain(),
            (Kind::Encrypted, Unlocked::Key(ak)) | (Kind::Legacy, Unlocked::Legacy(_, ak)) => self.body(ak),
            _ => Err(damaged()),
        }
    }

    fn body(&self, ak: &Key) -> Res<Reader> {
        let f = File::open(&self.path).map_err(|e| e.to_string())?;
        let at = At { f, base: self.head_bytes.len() as u64 };
        let o = Opener::new(at, ak, &body_aad(&self.head_bytes)).map_err(|_| damaged())?;
        // The final segment first (one segment: cheap): an archive cut short
        // (an export that did not end, a download not finished) is refused
        // before anything is read, also by a probe that reads only the front.
        let last = o.geometry().map(|g| g.segments).unwrap_or(0);
        if o.is_legacy() || last == 0 || o.segment(last - 1).is_err() {
            return Err(damaged());
        }
        Ok(Reader::new(Box::new(OpenerRead::new(o)), self.kind, false))
    }

    fn body_plain(&self) -> Res<Reader> {
        use std::io::{Seek, SeekFrom};
        let mut f = File::open(&self.path).map_err(|e| e.to_string())?;
        let len = f.metadata().map_err(|e| e.to_string())?.len();
        // The end mark and the hash are the last 49 bytes: a file cut short is refused before anything is
        // read (the hash of everything is checked when the end is reached).
        if len < self.head_bytes.len() as u64 + 49 {
            return Err(damaged());
        }
        let mut tail = [0u8; 1];
        f.seek(SeekFrom::Start(len - 49)).and_then(|_| f.read_exact(&mut tail)).map_err(|_| damaged())?;
        if tail[0] != b'Z' {
            return Err(damaged());
        }
        f.seek(SeekFrom::Start(self.head_bytes.len() as u64)).map_err(|e| e.to_string())?;
        Ok(Reader::new(Box::new(f), self.kind, true))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn file_len(&self) -> u64 {
        std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }
}

/// One entry's header.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    method: u8,
    stored: u64,
    pub raw: u64,
}

/// An entry name is one of the files of its kind of archive (never a path of the reader's choosing: no
/// `..`, no separators but the `files/xx/` and `previews/xx/` ones).
fn valid_name(n: &str, kind: Kind) -> bool {
    let top: &[&str] = match kind {
        Kind::Legacy => &["keys.json", "keyring.json", "graves.json", "library.json", "thumbs.idx", "thumbs.pack"],
        Kind::Encrypted => &["dump.json", "thumbs.idx", "thumbs.pack"],
        Kind::Plain => &["dump.json"],
    };
    if top.contains(&n) {
        return true;
    }
    let parts: Vec<&str> = n.split('/').collect();
    let (dir, id) = match parts.as_slice() {
        [d @ ("files" | "previews"), _, f] => (*d, f.strip_suffix(".bin").unwrap_or("")),
        _ => return false,
    };
    if dir == "previews" && kind != Kind::Plain {
        return false;
    }
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') && shard_name(dir, id) == n
}

#[cfg(test)]
pub fn tests_valid_name(n: &str, kind: Kind) -> bool {
    valid_name(n, kind)
}

/// A body of forged entries `(name, method, stored bytes, stated length)`, sealed properly under a key of
/// its own, and its reader.
#[cfg(test)]
pub fn tests_body(path: &Path, kind: Kind, entries: &[(&str, u8, &[u8], u64)]) -> Reader {
    let (ak, head_bytes): (Key, Vec<u8>) = (crypto::random(), b"test head".to_vec());
    let mut f = File::create(path).unwrap();
    f.write_all(&head_bytes).unwrap();
    let mut en = Entries { w: SealWriter::new(f, &ak, &body_aad(&head_bytes)).unwrap(), count: 0, raw_total: 0 };
    for (name, method, stored, raw) in entries {
        en.head(name, *method, stored.len() as u64, 0).unwrap();
        // The head just written ends in the stated length: set it.
        let at = en.w.buf.len() - 8;
        en.w.buf[at..].copy_from_slice(&raw.to_be_bytes());
        en.raw_total = en.raw_total.wrapping_add(*raw);
        en.w.write_all(stored).unwrap();
    }
    en.end().unwrap().finish().unwrap();
    let head = Head::default();
    Archive { head, kind, path: path.to_path_buf(), head_bytes }.body(&ak).unwrap()
}

/// An archive of the first format (VERSION 1) made from a folder of the old backup format (`library.json`,
/// `keys.json`, `keyring.json`, the files), its archive key sealed under `wrap`: what the app wrote before
/// E3a and E3b, for the tests of reading it.
#[cfg(test)]
pub fn tests_write_legacy(folder: &Path, wrap: &Key, lib: &str, out: &Path) {
    let keys: KeyBundle = serde_json::from_slice(&std::fs::read(folder.join("keys.json")).unwrap()).unwrap();
    let keyring: Value = std::fs::read(folder.join("keyring.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let ak: Key = crypto::random();
    let aid = crypto::b64e(&crypto::random::<16>());
    let head = Head { lib: lib.into(), keys: Some(keys), keyring, ak: crypto::seal_b64(wrap, &ak_aad(&aid), &ak), aid, ..Default::default() };
    let json = serde_json::to_vec(&head).unwrap();
    let mut head_bytes = MAGIC.to_vec();
    head_bytes.push(VERSION_V1);
    head_bytes.extend_from_slice(&(json.len() as u32).to_be_bytes());
    head_bytes.extend_from_slice(&json);
    let mut f = File::create(out).unwrap();
    f.write_all(&head_bytes).unwrap();
    let mut en = Entries { w: SealWriter::new(f, &ak, &body_aad(&head_bytes)).unwrap(), count: 0, raw_total: 0 };
    for name in ["keys.json", "keyring.json", "graves.json", "library.json", "thumbs.idx"] {
        if let Ok(b) = std::fs::read(folder.join(name)) {
            en.bytes(name, &b).unwrap();
        }
    }
    en.file("thumbs.pack", &folder.join("thumbs.pack"), None).unwrap();
    let mut files: Vec<(String, PathBuf)> = vec![];
    for shard in std::fs::read_dir(folder.join("files")).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(shard.path()).into_iter().flatten().flatten() {
            let n = f.file_name().to_string_lossy().into_owned();
            if let Some(id) = n.strip_suffix(".bin") {
                files.push((original_name(id), f.path()));
            }
        }
    }
    files.sort();
    for (name, path) in &files {
        en.file(name, path, None).unwrap();
    }
    en.end().unwrap().finish().unwrap().flush().unwrap();
}

/// A tap on the body: what is read through it is hashed (an unsealed body).
struct Tap<'a> {
    r: &'a mut BufReader<Box<dyn Read + Send>>,
    h: &'a mut Option<sha2::Sha256>,
}

impl Read for Tap<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(buf)?;
        if let Some(h) = self.h.as_mut() {
            h.update(&buf[..n]);
        }
        Ok(n)
    }
}

/// The body's entries in order.
pub struct Reader {
    r: BufReader<Box<dyn Read + Send>>,
    kind: Kind,
    seen: BTreeSet<String>,
    count: u64,
    raw_total: u64,
    ended: bool,
    /// An unsealed body: the hash of what was read, to be checked against the end mark's.
    hash: Option<sha2::Sha256>,
    /// The group (0 top level, 1 previews, 2 files) and name of the last entry.
    last: (u8, String),
}

impl Reader {
    fn new(src: Box<dyn Read + Send>, kind: Kind, hashed: bool) -> Reader {
        Reader { r: BufReader::with_capacity(1 << 16, src), kind, seen: BTreeSet::new(), count: 0, raw_total: 0, ended: false, hash: hashed.then(sha2::Sha256::new), last: (0, String::new()) }
    }

    fn read_n(&mut self, b: &mut [u8]) -> Res<()> {
        self.r.read_exact(b).map_err(|_| damaged())?;
        if let Some(h) = self.hash.as_mut() {
            h.update(&*b);
        }
        Ok(())
    }

    /// The next entry's header; `None` after the end mark (checked: the
    /// count and total match, the hash of an unsealed body too, and nothing follows).
    pub fn next(&mut self) -> Res<Option<Entry>> {
        if self.ended {
            return Ok(None);
        }
        let mut t = [0u8; 1];
        self.r.read_exact(&mut t).map_err(|_| damaged())?;
        match t[0] {
            b'Z' => {
                let mut z = [0u8; 16];
                self.r.read_exact(&mut z).map_err(|_| damaged())?;
                let count = u64::from_be_bytes(z[..8].try_into().unwrap());
                let raw = u64::from_be_bytes(z[8..].try_into().unwrap());
                let mut want = [0u8; 32];
                if self.hash.is_some() {
                    self.r.read_exact(&mut want).map_err(|_| damaged())?;
                }
                let mut extra = [0u8; 1];
                let trailing = self.r.read(&mut extra).map_err(|_| damaged())?;
                if count != self.count || raw != self.raw_total || trailing != 0 {
                    return Err(damaged());
                }
                if let Some(h) = self.hash.take() {
                    if <[u8; 32]>::from(h.finalize()) != want {
                        return Err(damaged());
                    }
                }
                self.ended = true;
                Ok(None)
            }
            b'E' => {
                if let Some(h) = self.hash.as_mut() {
                    h.update(t);
                }
                let mut l = [0u8; 2];
                self.read_n(&mut l)?;
                let n = u16::from_be_bytes(l) as usize;
                let mut name = vec![0u8; n];
                self.read_n(&mut name)?;
                let mut m = [0u8; 17];
                self.read_n(&mut m)?;
                let name = String::from_utf8(name).map_err(|_| damaged())?;
                let e = Entry { name, method: m[0], stored: u64::from_be_bytes(m[1..9].try_into().unwrap()), raw: u64::from_be_bytes(m[9..].try_into().unwrap()) };
                let max = meta_max(&e.name);
                let ok = valid_name(&e.name, self.kind) && self.seen.insert(e.name.clone()) && max.is_none_or(|m| e.raw <= m) && match e.method {
                    STORED => e.stored == e.raw,
                    DEFLATE => max.is_some(),
                    _ => false,
                } && self.in_order(&e.name);
                if !ok {
                    return Err(damaged());
                }
                self.count += 1;
                self.raw_total = self.raw_total.checked_add(e.raw).ok_or_else(damaged)?;
                Ok(Some(e))
            }
            _ => Err(damaged()),
        }
    }

    /// The files come last, the previews before them, and the names of each group in order (a reader of the
    /// new format takes the previews and the files in one pass). The first format has no such order.
    fn in_order(&mut self, name: &str) -> bool {
        if self.kind == Kind::Legacy {
            return true;
        }
        let rank = match name.split_once('/') {
            None => 0u8,
            Some(("previews", _)) => 1,
            Some(_) => 2,
        };
        let (prank, prev) = std::mem::replace(&mut self.last, (rank, name.to_string()));
        rank > prank || (rank == prank && (rank == 0 || name > prev.as_str()))
    }

    /// The whole content of an entry (metadata).
    pub fn read_all(&mut self, e: &Entry) -> Res<Vec<u8>> {
        let mut out = Vec::with_capacity(e.raw.min(64 << 20) as usize);
        self.copy(e, &mut out).map_err(|x| x.text(Path::new("")))?;
        Ok(out)
    }

    /// Copy an entry to `w` (or read it past, `w` a sink), a buffer at a
    /// time: deflated ones are inflated, and no further than one byte past
    /// their stated length, which they must have exactly.
    pub fn copy(&mut self, e: &Entry, w: &mut dyn Write) -> Result<u64, CopyErr> {
        let mut src = Tap { r: &mut self.r, h: &mut self.hash }.take(e.stored);
        let n = if e.method == DEFLATE {
            let mut d = flate2::read::DeflateDecoder::new(src);
            let n = pump(&mut (&mut d).take(e.raw.saturating_add(1)), w)?;
            // The deflate stream must use all of its stored bytes.
            std::io::copy(&mut d.into_inner(), &mut std::io::sink()).map_err(|_| CopyErr::Read(damaged()))?;
            n
        } else {
            pump(&mut src, w)?
        };
        if n != e.raw {
            return Err(CopyErr::Read(damaged()));
        }
        Ok(n)
    }

    /// A stored entry's bytes given to `f` as a stream of exactly `raw` bytes; what `f` leaves unread is
    /// read past (the next entry follows).
    pub fn stream<T>(&mut self, e: &Entry, f: impl FnOnce(u64, &mut dyn Read) -> T) -> Res<T> {
        if e.method != STORED {
            return Err(damaged());
        }
        let mut src = Tap { r: &mut self.r, h: &mut self.hash }.take(e.stored);
        let out = f(e.raw, &mut src);
        std::io::copy(&mut src, &mut std::io::sink()).map_err(|_| damaged())?;
        if src.limit() != 0 {
            return Err(damaged());
        }
        Ok(out)
    }

    pub fn skip(&mut self, e: &Entry) -> Res<()> {
        self.copy(e, &mut std::io::sink()).map(|_| ()).map_err(|e| e.text(Path::new("")))
    }
}

fn pump(src: &mut dyn Read, w: &mut dyn Write) -> Result<u64, CopyErr> {
    let mut buf = vec![0u8; 1 << 16];
    let mut n = 0u64;
    loop {
        let k = src.read(&mut buf).map_err(|_| CopyErr::Read(damaged()))?;
        if k == 0 {
            return Ok(n);
        }
        w.write_all(&buf[..k]).map_err(CopyErr::Write)?;
        n += k as u64;
    }
}

/// A copy out of the archive failed reading it or writing the copy.
pub enum CopyErr {
    Read(String),
    Write(std::io::Error),
}

impl CopyErr {
    fn text(self, to: &Path) -> String {
        match self {
            CopyErr::Read(s) => s,
            CopyErr::Write(e) => write_error(to, &e),
        }
    }
}

// ---------------------------------------------------------------- an archive of the dump kinds, in one pass

/// A temp folder that goes when it is dropped (sealed bytes only: the preview pack of E3a).
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Res<TempDir> {
        let base = std::env::temp_dir().join("gleanash-archive");
        // Copies left by a run that did not end (the app was killed).
        if let Ok(rd) = std::fs::read_dir(&base) {
            for d in rd.flatten() {
                let old = d.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() > 6 * 3600);
                if old {
                    remove_all(&d.path());
                }
            }
        }
        let dir = base.join(gleanash_store::new_id());
        std::fs::create_dir_all(&dir).map_err(|e| write_error(&base, &e))?;
        Ok(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        remove_all(&self.0);
    }
}

/// An archive of E3a or E3b opened: its dump, its previews and its files, read in one pass.
pub struct Stream {
    r: Reader,
    /// A `files/` entry read and not used yet.
    next: Option<Entry>,
    ended: bool,
    /// E3b.
    pub plain: bool,
    /// E3b: the previews carried in the clear, by item id.
    previews: HashMap<String, Vec<u8>>,
    /// E3a: the preview pack, on disk (sealed bytes).
    pack: Option<(TempDir, Previews)>,
}

/// The dump of an archive of E3a or E3b, and nothing else read (what `archive_probe` counts).
pub fn read_dump(a: &Archive, u: &Unlocked) -> Res<Dump> {
    if a.kind == Kind::Legacy {
        return Err(damaged());
    }
    let mut r = a.reader(u)?;
    let first = r.next()?.filter(|e| e.name == "dump.json").ok_or_else(damaged)?;
    parse_dump(&r.read_all(&first)?, &a.head.lib)
}

/// Open an archive of E3a or E3b: its head, its dump and a stream of the rest.
pub fn open_dump(a: &Archive, u: &Unlocked) -> Res<(Dump, Stream)> {
    if a.kind == Kind::Legacy {
        return Err(damaged());
    }
    let mut r = a.reader(u)?;
    let first = r.next()?.filter(|e| e.name == "dump.json").ok_or_else(damaged)?;
    let dump = parse_dump(&r.read_all(&first)?, &a.head.lib)?;
    let mut st = Stream { r, next: None, ended: false, plain: a.kind == Kind::Plain, previews: HashMap::new(), pack: None };
    let mut tmp: Option<TempDir> = None;
    let mut have_pack = false;
    let mut preview_bytes = 0u64;
    while let Some(e) = st.r.next()? {
        match e.name.as_str() {
            "thumbs.idx" | "thumbs.pack" => {
                if tmp.is_none() {
                    tmp = Some(TempDir::new()?);
                }
                let dir = &tmp.as_ref().expect("a temp folder").0;
                let dst = dir.join(&e.name);
                let mut f = BufWriter::with_capacity(1 << 16, File::create(&dst).map_err(|x| write_error(dir, &x))?);
                st.r.copy(&e, &mut f).map_err(|x| x.text(dir))?;
                f.flush().map_err(|x| write_error(dir, &x))?;
                have_pack |= e.name == "thumbs.pack";
            }
            n if n.starts_with("previews/") => {
                preview_bytes = preview_bytes.saturating_add(e.raw);
                if e.raw > MAX_PREVIEW || preview_bytes > MAX_PREVIEWS {
                    return Err(damaged());
                }
                let id = n.rsplit('/').next().and_then(|f| f.strip_suffix(".bin")).unwrap_or("").to_string();
                let b = st.r.read_all(&e)?;
                st.previews.insert(id, b);
            }
            n if n.starts_with("files/") => {
                st.next = Some(e);
                break;
            }
            _ => st.r.skip(&e)?,
        }
    }
    st.ended = st.next.is_none();
    if let (Some(t), true) = (tmp, have_pack) {
        if let Some(p) = Previews::open(&t.0) {
            st.pack = Some((t, p));
        }
    }
    Ok((dump, st))
}

impl Stream {
    /// The original of `id`, given to `f` as a stream of its stored bytes (E3a: sealed under the item's file key;
    /// E3b: as they are, unless the item is sealed). `None`: the archive has none. Files come in the order of
    /// their names, so what comes before `id` is read past.
    pub fn original<T>(&mut self, id: &str, f: impl FnOnce(u64, &mut dyn Read) -> T) -> Res<Option<T>> {
        let want = original_name(id);
        let mut f = Some(f);
        loop {
            let e = match self.next.take() {
                Some(e) => e,
                None if self.ended => return Ok(None),
                None => match self.r.next()? {
                    Some(e) => e,
                    None => {
                        self.ended = true;
                        return Ok(None);
                    }
                },
            };
            match e.name.as_str().cmp(want.as_str()) {
                std::cmp::Ordering::Less => self.r.skip(&e)?,
                std::cmp::Ordering::Equal => return self.r.stream(&e, f.take().expect("used once")).map(Some),
                std::cmp::Ordering::Greater => {
                    self.next = Some(e);
                    return Ok(None);
                }
            }
        }
    }

    /// The rest of the archive read to its end mark: counts, and an unsealed body's hash, are checked.
    pub fn finish(&mut self) -> Res<()> {
        while !self.ended {
            let e = match self.next.take() {
                Some(e) => Some(e),
                None => self.r.next()?,
            };
            match e {
                Some(e) => self.r.skip(&e)?,
                None => self.ended = true,
            }
        }
        Ok(())
    }

    /// The preview of `id` (E3b: plain, an item that has no original; E3a: sealed under its file key).
    pub fn preview(&self, id: &str) -> Option<Vec<u8>> {
        match &self.pack {
            Some((_, p)) => p.get(id),
            None => self.previews.get(id).cloned(),
        }
    }
}

// ---------------------------------------------------------------- the first format, as a library

/// A copy of an archive as a library of its own, in a temp folder (only sealed bytes are written there),
/// closed and removed on drop.
pub(crate) struct Copy {
    dir: PathBuf,
    s: Option<Arc<Session>>,
}

impl Copy {
    fn base() -> Res<PathBuf> {
        let base = std::env::temp_dir().join("gleanash-archive");
        // Copies left by a run that did not end (the app was killed).
        if let Ok(rd) = std::fs::read_dir(&base) {
            for d in rd.flatten() {
                let old = d.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() > 6 * 3600);
                if old {
                    remove_all(&d.path());
                }
            }
        }
        Ok(base)
    }

    /// An archive of the first format, written out and opened with the library keys it holds.
    pub(crate) fn legacy(a: &Archive, ring: Ring, ak: &Key, cancel: &AtomicBool, progress: &dyn Fn(usize, u64)) -> Res<Option<Copy>> {
        let base = Copy::base()?;
        let dir = base.join(gleanash_store::new_id());
        let lib = dir.join("lib");
        std::fs::create_dir_all(&lib).map_err(|e| write_error(&base, &e))?;
        let mut c = Copy { dir, s: None };
        if !extract(a, &Unlocked::Legacy(ring.clone(), *ak), &lib, cancel, progress)? {
            return Ok(None);
        }
        let locked = Locked::open(&lib, &c.dir.join("app"))?;
        c.s = Some(locked.unlock(ring)?);
        Ok(Some(c))
    }

    /// An archive of E3a or E3b made into a library of its own in the temp folder: the documents under a
    /// key of its own, the originals sealed (E3b: under new file keys) and the previews as a new library
    /// from a dump has them (`newlib`).
    pub(crate) fn from_dump(a: &Archive, u: &Unlocked, cancel: &AtomicBool, progress: &(dyn Fn(usize, usize) + Sync)) -> Res<Option<Copy>> {
        let base = Copy::base()?;
        let dir = base.join(gleanash_store::new_id());
        let (lib, app) = (dir.join("lib"), dir.join("app"));
        std::fs::create_dir_all(&app).map_err(|e| write_error(&base, &e))?;
        let mut c = Copy { dir, s: None };
        let src = crate::newlib::Source::from_archive_file(a, u)?;
        let pw = crypto::b64e(&crypto::random::<24>());
        match crate::newlib::create(&src, &crate::newlib::Make { dir: &lib, app: &app, password: &pw, cancel, progress: &|_, done, total| progress(done, total) }) {
            Ok((s, _)) => {
                c.s = Some(s);
                Ok(Some(c))
            }
            Err(_) if cancel.load(Ordering::Relaxed) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn session(&self) -> &Arc<Session> {
        self.s.as_ref().expect("opened")
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        if let Some(s) = self.s.take() {
            s.stop_sync();
            let _ = s.store().shut();
            drop(s);
        }
        remove_all(&self.dir);
    }
}

/// Write the files of an archive of the first format into the folder `to` (each through a temp name;
/// `library.json` last, so a cut extraction is no library). On failure what was written is removed.
fn extract(a: &Archive, u: &Unlocked, to: &Path, cancel: &AtomicBool, progress: &dyn Fn(usize, u64)) -> Res<bool> {
    let mut written: Vec<PathBuf> = vec![];
    let r = (|| -> Res<bool> {
        let mut r = a.reader(u)?;
        // Where library.json waits for the rest.
        let mut library: Option<PathBuf> = None;
        let (mut files, mut bytes) = (0usize, 0u64);
        while let Some(e) = r.next()? {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let dst = to.join(e.name.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p).map_err(|x| write_error(to, &x))?;
            }
            let tmp = part_of(&dst);
            let mut f = BufWriter::with_capacity(1 << 16, File::create(&tmp).map_err(|x| write_error(to, &x))?);
            written.push(tmp.clone());
            r.copy(&e, &mut f).map_err(|x| x.text(to))?;
            let f = f.into_inner().map_err(|x| write_error(to, x.error()))?;
            f.sync_all().map_err(|x| write_error(to, &x))?;
            drop(f);
            if e.name == "library.json" {
                library = Some(tmp);
                continue;
            }
            std::fs::rename(&tmp, &dst).map_err(|x| write_error(to, &x))?;
            written.pop();
            written.push(dst);
            files += 1;
            bytes += e.raw;
            progress(files, bytes);
        }
        let tmp = library.ok_or_else(damaged)?;
        let dst = to.join("library.json");
        std::fs::rename(&tmp, &dst).map_err(|x| write_error(to, &x))?;
        written.push(dst);
        Ok(true)
    })();
    if !matches!(r, Ok(true)) {
        for p in written.iter().rev() {
            let _ = std::fs::remove_file(p);
        }
        // Empty shard folders and `files/`.
        if let Ok(rd) = std::fs::read_dir(to.join("files")) {
            for d in rd.flatten() {
                let _ = std::fs::remove_dir(d.path());
            }
        }
        let _ = std::fs::remove_dir(to.join("files"));
    }
    r
}

// ---------------------------------------------------------------- what an archive is, before its password

/// `archive_head`: what kind of archive a file is (E3b opens without a password).
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ArchiveHead {
    /// `encrypted` (E3a), `plain` (E3b) or `legacy` (the first format: the library's password).
    pub kind: String,
    pub lib: String,
    pub same_library: bool,
    pub bytes: u64,
}

pub fn head(path: &Path, into: Option<&Session>) -> Res<ArchiveHead> {
    let a = read_head(path)?;
    Ok(ArchiveHead { kind: a.kind.as_str().into(), lib: a.head.lib.clone(), same_library: into.is_some_and(|t| t.lib_id() == a.head.lib), bytes: a.file_len() })
}

// ---------------------------------------------------------------- I3 §6.2: into the open library

/// A locked folder of an archive.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct LockedFolder {
    pub id: String,
    pub name: String,
}

/// What an archive holds (`archive_probe`), after its password.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ArchiveProbe {
    /// `encrypted`, `plain` or `legacy`.
    pub kind: String,
    /// The archive's library id, and whether it is the open library's.
    pub lib: String,
    pub same_library: bool,
    pub name: String,
    /// Items not in the trash, and in the trash (readable without a folder password).
    pub items: usize,
    pub trashed: usize,
    pub folders: usize,
    /// Folders with a password of their own (asked for by `archive_import`).
    pub locked: Vec<LockedFolder>,
    /// Items in those (counted, not readable without their password).
    pub locked_items: usize,
    /// The archive file's size.
    pub bytes: u64,
    /// Items an earlier import of this archive's library brought here.
    pub already: usize,
}

/// `archive_probe`: open the archive (E3a with its password, E3b with none, the first format with the
/// library's) and count what its documents hold; no file is read.
pub fn probe(path: &Path, password: &str, into: Option<&Session>) -> Res<ArchiveProbe> {
    let a = read_head(path)?;
    let u = a.unlock(password)?;
    let mut p = ArchiveProbe { kind: a.kind.as_str().into(), lib: a.head.lib.clone(), bytes: a.file_len(), ..Default::default() };
    let mut ids: Vec<String> = vec![];
    if let Unlocked::Legacy(ring, ak) = &u {
        let never = AtomicBool::new(false);
        let c = Copy::legacy(&a, ring.clone(), ak, &never, &|_, _| {})?.ok_or_else(damaged)?;
        let s = c.session();
        let lib = s.library();
        let locked_ids = s.locked_folders();
        p.name = lib.name.clone();
        p.folders = lib.folders.len();
        p.locked_items = s.closed_items();
        p.locked = lib.folders.iter().filter(|f| locked_ids.contains(&f.id)).map(|f| LockedFolder { id: f.id.clone(), name: f.name.clone() }).collect();
        for it in &lib.items {
            if it.deleted {
                p.trashed += 1;
            } else {
                p.items += 1;
            }
            ids.push(it.id.clone());
        }
    } else {
        let dump = read_dump(&a, &u)?;
        p.name = dump.name.clone();
        for d in &dump.docs {
            match d.kind.as_str() {
                gleanash_core::merge::kind::FOLDER => {
                    p.folders += 1;
                    if let Some(f) = d.doc.clone().and_then(|v| serde_json::from_value::<gleanash_core::merge::FolderDoc>(v).ok()).filter(|f| f.lock.is_some()) {
                        p.locked.push(LockedFolder { id: d.id.clone(), name: f.name });
                    }
                }
                gleanash_core::merge::kind::ITEM if !d.sealed.is_empty() => p.locked_items += 1,
                gleanash_core::merge::kind::ITEM => {
                    let trashed = d.doc.as_ref().and_then(|v| v.get("deleted")).and_then(|v| v.as_i64()).is_some_and(|x| x > 0);
                    if trashed {
                        p.trashed += 1;
                    } else {
                        p.items += 1;
                    }
                    ids.push(d.id.clone());
                }
                _ => {}
            }
        }
        p.locked.sort_by(|x, y| x.name.cmp(&y.name).then(x.id.cmp(&y.id)));
    }
    if let Some(t) = into {
        p.same_library = t.lib_id() == a.head.lib;
        let map = ImportMap::load(&crate::eagle::map_file(&t.app, "archive-import", &t.lib_id(), &a.head.lib));
        p.already = ids.iter().filter(|i| map.items.contains_key(*i)).count();
    }
    Ok(p)
}

/// `archive_import`'s choices.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ImportOptions {
    /// The archive's trash goes to this library's trash (default: left out).
    pub include_deleted: bool,
    /// Passwords of the archive's locked folders, by folder id: those folders
    /// come in as ordinary folders (the result lists them for "비밀번호 걸기…").
    pub passwords: BTreeMap<String, String>,
}

/// Folders, parents before children (a parent not in the set: at the top).
fn ordered(folders: &[Folder]) -> Vec<&Folder> {
    let ids: BTreeSet<&str> = folders.iter().map(|f| f.id.as_str()).collect();
    let mut out: Vec<&Folder> = vec![];
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut level: Vec<&Folder> = folders.iter().filter(|f| f.parent.as_deref().is_none_or(|p| !ids.contains(p))).collect();
    while !level.is_empty() && out.len() < folders.len() {
        for f in &level {
            done.insert(&f.id);
        }
        out.extend(level.iter().copied());
        level = folders.iter().filter(|f| !done.contains(f.id.as_str()) && f.parent.as_deref().is_some_and(|p| done.contains(p))).collect();
    }
    out
}

/// The plaintext of an item's original in the copy, a segment at a time.
fn stream_of(src: &Arc<Session>, id: &str) -> Res<(u64, crate::session::session_import::OpenStream)> {
    let (_, r) = src.file_reader(id, "original")?;
    let len = r.len();
    let (src, id) = (src.clone(), id.to_string());
    let open: crate::session::session_import::OpenStream = Box::new(move || {
        let (_, r) = src.file_reader(&id, "original")?;
        Ok(Box::new(OpenerRead::new(r)) as Box<dyn Read>)
    });
    Ok((len, open))
}

/// `archive_import`: the archive's items into the open library as new items
/// Idempotent and resumable like the Eagle
/// import (a map per archive library; content hashes otherwise).
///
/// The archive's dump is made a library of its own in a temp folder first (sealed bytes only: E3b's
/// originals are sealed there under keys of the copy), and the items are taken from it one by one.
pub fn import(s: &Session, path: &Path, password: &str, o: &ImportOptions, cancel: &AtomicBool, progress: &(dyn Fn(&crate::eagle::Progress) + Sync)) -> Res<Outcome> {
    let t0 = Instant::now();
    let a = read_head(path)?;
    let u = a.unlock(password)?;
    let mut out = Outcome::default();
    progress(&out.progress("extract", 0, 0));
    let copy = match &u {
        Unlocked::Legacy(ring, ak) => Copy::legacy(&a, ring.clone(), ak, cancel, &|n, _| progress(&Outcome::default().progress("extract", n, 0)))?,
        _ => Copy::from_dump(&a, &u, cancel, &|n, total| progress(&Outcome::default().progress("extract", n, total)))?,
    };
    let Some(c) = copy else {
        out.cancelled = true;
        return Ok(out);
    };
    let src = c.session();
    // Locked folders: those whose password was given (and right) open.
    let locked_ids = src.locked_folders();
    let names: BTreeMap<String, String> = src.library().folders.iter().map(|f| (f.id.clone(), f.name.clone())).collect();
    for id in &locked_ids {
        let name = names.get(id).cloned().unwrap_or_default();
        match o.passwords.get(id).filter(|p| !p.is_empty()) {
            Some(pw) => {
                if src.unlock_folder(id, pw).is_err() {
                    out.wrong_password.push(name.clone());
                    out.locked_closed.push(name);
                }
            }
            None => out.locked_closed.push(name),
        }
    }
    src.refresh();
    let lib = src.library();
    let readable = src.readable_folders();
    out.skipped_protected = src.closed_items();
    let folders: Vec<Folder> = lib.folders.iter().filter(|f| readable.contains(&f.id)).cloned().collect();
    progress(&out.progress("folders", 0, folders.len()));
    let mp = crate::eagle::map_file(&s.app, "archive-import", &s.lib_id(), &a.head.lib);
    let mut map = ImportMap::load(&mp);
    let want: Vec<EFolder> = ordered(&folders).into_iter().map(|f| EFolder { eid: f.id.clone(), name: f.name.clone(), parent: f.parent.clone().filter(|p| readable.contains(p)) }).collect();
    let plan = s.import_folders(&want, &map.folders).map_err(|e| e.msg)?;
    out.folders_created = plan.created;
    out.folders_reused = plan.reused;
    for (eid, gid) in &plan.map {
        map.folders.insert(eid.clone(), gid.clone());
    }
    map.save(&mp)?;
    out.protected = folders.iter().filter(|f| locked_ids.contains(&f.id)).filter_map(|f| plan.map.get(&f.id).map(|g| ProtectedFolder { id: g.clone(), name: f.name.clone() })).collect();

    out.total = lib.items.len();
    let mut batch = Batch::default();
    let mut boards: Vec<(&gleanash_shared::Item, ImportMeta)> = vec![];
    let mut stop: Option<String> = None;
    let flush = |batch: &mut Batch, map: &mut ImportMap, out: &mut Outcome| -> Option<String> {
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
    for (i, it) in lib.items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        if s.stopping() {
            stop = Some(tr("스크랩북이 닫혔습니다").to_string());
            break;
        }
        progress(&out.progress("items", i, out.total));
        if map.items.contains_key(&it.id) {
            out.unchanged += 1;
            continue;
        }
        if it.deleted && !o.include_deleted {
            out.skipped_deleted += 1;
            continue;
        }
        let folders: Vec<String> = it.folders.iter().filter_map(|f| plan.map.get(f).cloned()).collect::<BTreeSet<_>>().into_iter().collect();
        let meta = ImportMeta { name: it.name.clone(), tags: it.tags.clone(), folders, star: it.star, annotation: it.annotation.clone(), url: it.url.clone(), added: it.added, trashed: it.deleted };
        if it.board.is_some() {
            boards.push((it, meta)); // after every item, so that its elements point at the items as they came in
            continue;
        }
        if it.fk.is_empty() || it.link {
            // A link item or an address-only item (no original): added again with its fields.
            match import_address(src, s, it, &meta) {
                Ok(gid) => {
                    out.added += 1;
                    out.trashed += meta.trashed as usize;
                    map.items.insert(it.id.clone(), gid);
                }
                Err(e) if s.store().full().is_some() || s.store().is_read_only() => {
                    stop = Some(e);
                    break;
                }
                Err(_) => out.fail(it.id.clone(), "file"),
            }
            continue;
        }
        let Ok((len, open)) = stream_of(src, &it.id) else {
            out.fail(it.id.clone(), "original");
            continue;
        };
        let preview = if it.has_thumb { src.read_file(&it.id, "thumb").ok().map(|b| ImportPreview::Ready((b, it.width, it.height, it.palette.clone(), it.palette_w.clone()))) } else { None };
        let isrc = ImportSrc { original: ImportBytes::Stream { name: it.full_name(), len, open }, preview };
        match s.import_add(&mut batch, &it.id, &isrc, &meta) {
            Ok(Added::New) => {
                out.added += 1;
                out.bookmarks += (it.ext == "url") as usize;
                out.trashed += meta.trashed as usize;
            }
            Ok(Added::Merged(gid)) => {
                out.merged += 1;
                map.items.insert(it.id.clone(), gid);
            }
            Ok(Added::Unchanged(gid)) => {
                out.unchanged += 1;
                map.items.insert(it.id.clone(), gid);
            }
            Err(ImportErr { stop: true, msg }) => {
                stop = Some(msg);
                break;
            }
            Err(ImportErr { stop: false, .. }) => out.fail(it.id.clone(), "file"),
        }
        if batch.len() >= CHUNK || batch.bytes() >= CHUNK_BYTES {
            if let Some(e) = flush(&mut batch, &mut map, &mut out) {
                stop = Some(e);
                break;
            }
        }
    }
    if let Some(e) = flush(&mut batch, &mut map, &mut out) {
        stop.get_or_insert(e);
    }
    // Mood boards: new boards whose pictures point at the items of this library.
    // An element names a record of the archive; `moved` says which item here that record became.
    let moved: BTreeMap<String, String> = lib.items.iter().filter_map(|it| Some((it, map.items.get(&it.id)?))).flat_map(|(it, g)| it.records().into_iter().map(move |r| (r, g.clone()))).collect();
    let left = boards.len();
    for (i, (it, meta)) in boards.into_iter().enumerate() {
        if stop.is_some() || out.cancelled || cancel.load(Ordering::Relaxed) {
            out.cancelled |= cancel.load(Ordering::Relaxed);
            break;
        }
        progress(&out.progress("items", out.total - left + i, out.total));
        // The archive's own library: the board is here under its id already (boards have no content hash).
        if s.item_of(&it.id).is_some_and(|x| x.board.is_some()) {
            out.unchanged += 1;
            map.items.insert(it.id.clone(), it.id.clone());
        } else {
            let Ok(mut c) = src.board_get(&it.id) else {
                out.fail(it.id.clone(), "file");
                continue;
            };
            for e in c.elements.values_mut() {
                if let Some(g) = moved.get(&e.src) {
                    e.src = g.clone();
                }
            }
            match s.import_board(&meta, c.elements) {
                Ok(gid) => {
                    out.added += 1;
                    out.trashed += meta.trashed as usize;
                    map.items.insert(it.id.clone(), gid);
                }
                Err(ImportErr { stop: true, msg }) => {
                    stop = Some(msg);
                    break;
                }
                Err(ImportErr { stop: false, .. }) => out.fail(it.id.clone(), "file"),
            }
        }
        if let Err(e) = map.save(&mp) {
            stop = Some(e);
        }
    }
    out.bookmarks = out.bookmarks.min(out.added);
    out.trashed = out.trashed.min(out.added);
    out.stopped = stop.unwrap_or_default();
    out.seconds = t0.elapsed().as_secs_f64();
    progress(&out.progress("done", out.total, out.total));
    drop(c);
    Ok(out)
}

/// A link item or an address-only item of the archive `src`: a new one of the
/// same kind with its fields (a link item with its preview).
fn import_address(src: &Session, s: &Session, it: &Item, m: &ImportMeta) -> Res<String> {
    let id = if it.link {
        let preview = if it.has_thumb { src.read_file(&it.id, "thumb").ok().map(|b| (b, it.width, it.height, it.palette.clone(), it.palette_w.clone())) } else { None };
        let id = gleanash_store::new_id();
        let title = src.link_title(&it.id);
        if !s.write_link(&id, crate::session::LinkWrite { url: &it.url, name: &m.name, title: &title, preview, folders: &m.folders, ..Default::default() })? {
            return Err(tr("항목이 없습니다").into());
        }
        id
    } else {
        let folder = m.folders.first().map(|f| f.as_str());
        s.add_address(&it.url, folder)?.id
    };
    let p = gleanash_shared::ItemPatch { name: Some(m.name.clone()), tags: Some(m.tags.clone()), folders: Some(m.folders.clone()), annotation: Some(m.annotation.clone()), star: Some(m.star), url: None };
    s.patch(&id, &p)?;
    if m.trashed {
        s.batch(&gleanash_shared::BatchRequest { ids: vec![id.clone()], action: "trash".into(), ..Default::default() })?;
    }
    Ok(id)
}
