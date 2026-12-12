//! The sealed file format of originals and previews (docs/FILE_FORMAT.md).
//!
//! **Segmented v2** (written): the STREAM construction (Hoang–Reyhanitabar–
//! Rogaway–Vizár) over AES-256-GCM, in the shape of Tink's AES-GCM-HKDF
//! streaming:
//!
//! ```text
//! header    = MAGIC(8) ‖ 02 ‖ L(1) ‖ salt(16) ‖ prefix(7)                    33 bytes
//! K         = HKDF-SHA384(ikm fk, salt, info "gleanash:seg2:<L>:<aad>")
//! segment_i = AES-256-GCM(K, prefix ‖ BE32(i) ‖ last_i, P_i, aad = empty)  |P_i| + 16
//! ```
//!
//! with plaintext segments of `S = 2^L` bytes, the final one 1 … S bytes (an
//! empty file: one empty final segment). Total length and segment count
//! follow from the sealed length ([`Geometry::of_sealed`]).
//!
//! **Legacy** (read only): `nonce(12) ‖ AES-256-GCM(fk, nonce, bytes, aad)`.
//! A file is segmented iff it starts with `MAGIC ‖ 02` ([`is_segmented`]).
//! Segmented v1 (HKDF-SHA256, `seg1`) belonged to libraries of the earlier
//! formats, which the apps no longer open (docs/PQC_DESIGN.md §1, §6).
//!
//! Nothing here holds a whole segmented file: sealing keeps two segments,
//! opening a range decrypts only the segments covering it, verifying keeps
//! one. No function returns plaintext of a segment whose tag failed.

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use sha2::Digest;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

/// First 8 bytes of a segmented file: `\x89GLSEG\r\n`.
pub const MAGIC: [u8; 8] = [0x89, b'G', b'L', b'S', b'E', b'G', b'\r', b'\n'];
pub const VERSION: u8 = 2;
pub const HEADER_LEN: usize = 33;
pub const TAG_LEN: usize = 16;
/// log2 of the plaintext segment size written (64 KiB; FILE_FORMAT §2).
pub const SEG_LOG: u8 = 16;
/// Segment sizes a reader takes: 1 KiB … 16 MiB.
pub const MIN_SEG_LOG: u8 = 10;
pub const MAX_SEG_LOG: u8 = 24;
/// Segments per file (32-bit counter).
pub const MAX_SEGMENTS: u64 = 1 << 32;
/// Legacy files are decrypted whole; larger ones are refused.
pub const LEGACY_MAX: u64 = 1 << 30;
/// The largest legacy file taken from another device (a download), in sealed
/// bytes: opening one costs several times its size in memory, and the apps
/// have written only the segmented format since before the first library
/// they still open. Files already held are read up to [`LEGACY_MAX`].
pub const LEGACY_PEER_MAX: u64 = 8 << 20;
const LEGACY_NONCE: usize = 12;

/// Why a sealed file did not open.
#[derive(Debug)]
pub enum Error {
    /// Reading the bytes failed (gone, I/O): says nothing about the content.
    Io(std::io::Error),
    /// A length no file of this format has, or a header that does not parse.
    Malformed(String),
    /// Segment `i` did not authenticate (damaged, cut, moved, other key).
    Segment(u64),
    /// A legacy file that did not authenticate.
    Legacy,
    /// A range starting past the end.
    Range,
}

impl Error {
    /// The bytes are not an authentic file under this key ("bad", as
    /// opposed to an I/O failure or a range out of bounds).
    pub fn not_authentic(&self) -> bool {
        matches!(self, Error::Malformed(_) | Error::Segment(_) | Error::Legacy)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Malformed(s) => write!(f, "not a sealed file: {s}"),
            Error::Segment(i) => write!(f, "segment {i} does not open with this key"),
            Error::Legacy => write!(f, "the file does not open with this key"),
            Error::Range => write!(f, "range starts past the end"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::Io(e)
    }
}

impl From<Error> for std::io::Error {
    fn from(e: Error) -> std::io::Error {
        match e {
            Error::Io(e) => e,
            e => std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()),
        }
    }
}

pub type Key = [u8; 32];

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system random numbers");
    b
}

// ---------------------------------------------------------------- positional reads

/// A source of sealed bytes read at positions (a file, bytes in memory).
pub trait ReadAt {
    fn size(&self) -> std::io::Result<u64>;
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()>;
}

impl ReadAt for [u8] {
    fn size(&self) -> std::io::Result<u64> {
        Ok(self.len() as u64)
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        let s = usize::try_from(off).ok().filter(|s| s.checked_add(buf.len()).is_some_and(|e| e <= self.len())).ok_or(std::io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(&self[s..s + buf.len()]);
        Ok(())
    }
}

impl ReadAt for Vec<u8> {
    fn size(&self) -> std::io::Result<u64> {
        self.as_slice().size()
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        self.as_slice().read_exact_at(buf, off)
    }
}

impl ReadAt for std::fs::File {
    fn size(&self) -> std::io::Result<u64> {
        Ok(self.metadata()?.len())
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            FileExt::read_exact_at(self, buf, off)
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            let mut done = 0;
            while done < buf.len() {
                let n = self.seek_read(&mut buf[done..], off + done as u64)?;
                if n == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                done += n;
            }
            Ok(())
        }
    }
}

impl<T: ReadAt + ?Sized> ReadAt for &T {
    fn size(&self) -> std::io::Result<u64> {
        (**self).size()
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        (**self).read_exact_at(buf, off)
    }
}

impl<T: ReadAt + ?Sized> ReadAt for Box<T> {
    fn size(&self) -> std::io::Result<u64> {
        (**self).size()
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        (**self).read_exact_at(buf, off)
    }
}

impl<T: ReadAt + ?Sized> ReadAt for Arc<T> {
    fn size(&self) -> std::io::Result<u64> {
        (**self).size()
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        (**self).read_exact_at(buf, off)
    }
}

// ---------------------------------------------------------------- header and geometry

/// The header of a segmented file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub seg_log: u8,
    pub salt: [u8; 16],
    pub prefix: [u8; 7],
}

impl Header {
    /// A fresh header (random salt and nonce prefix) for segments of `2^seg_log`.
    pub fn random(seg_log: u8) -> Header {
        assert!((MIN_SEG_LOG..=MAX_SEG_LOG).contains(&seg_log), "segment size");
        Header { seg_log, salt: random(), prefix: random() }
    }
    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let mut b = [0u8; HEADER_LEN];
        b[..8].copy_from_slice(&MAGIC);
        b[8] = VERSION;
        b[9] = self.seg_log;
        b[10..26].copy_from_slice(&self.salt);
        b[26..33].copy_from_slice(&self.prefix);
        b
    }
    /// The header at the start of `b`, if it is one this reader takes.
    pub fn parse(b: &[u8]) -> Option<Header> {
        if b.len() < HEADER_LEN || !is_segmented(b) || !(MIN_SEG_LOG..=MAX_SEG_LOG).contains(&b[9]) {
            return None;
        }
        Some(Header { seg_log: b[9], salt: b[10..26].try_into().ok()?, prefix: b[26..33].try_into().ok()? })
    }
    pub fn seg_size(&self) -> u64 {
        1 << self.seg_log
    }
}

/// Is `src`, a file another device sent, one not to take whatever its key:
/// not segmented and over [`LEGACY_PEER_MAX`]? Reads only the first bytes.
pub fn refused_from_peer<R: ReadAt + ?Sized>(src: &R) -> std::io::Result<bool> {
    if src.size()? <= LEGACY_PEER_MAX {
        return Ok(false);
    }
    let mut head = [0u8; 9];
    src.read_exact_at(&mut head, 0)?;
    Ok(!is_segmented(&head))
}

/// Is this the start of a segmented file (`MAGIC ‖ VERSION`)? Otherwise it
/// is read as legacy (FILE_FORMAT §6).
pub fn is_segmented(start: &[u8]) -> bool {
    start.len() >= 9 && start[..8] == MAGIC && start[8] == VERSION
}

/// Where everything is in a segmented file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub seg_log: u8,
    pub plain_len: u64,
    pub segments: u64,
}

impl Geometry {
    pub fn of_plain(seg_log: u8, plain_len: u64) -> Geometry {
        let s = 1u64 << seg_log;
        Geometry { seg_log, plain_len, segments: plain_len.div_ceil(s).max(1) }
    }
    /// The geometry of a sealed file of `sealed_len` bytes, or None if no
    /// file of this segment size has that length.
    pub fn of_sealed(seg_log: u8, sealed_len: u64) -> Option<Geometry> {
        let s = 1u64 << seg_log;
        let t = s + TAG_LEN as u64;
        let body = sealed_len.checked_sub(HEADER_LEN as u64)?;
        if body < TAG_LEN as u64 {
            return None;
        }
        let n = body.div_ceil(t);
        let r = body - (n - 1) * t;
        if r < TAG_LEN as u64 || (n > 1 && r == TAG_LEN as u64) || n > MAX_SEGMENTS {
            return None;
        }
        Some(Geometry { seg_log, plain_len: body - n * TAG_LEN as u64, segments: n })
    }
    pub fn seg_size(&self) -> u64 {
        1 << self.seg_log
    }
    pub fn sealed_len(&self) -> u64 {
        HEADER_LEN as u64 + self.plain_len + self.segments * TAG_LEN as u64
    }
    /// Plaintext bytes in segment `i`.
    pub fn segment_plain_len(&self, i: u64) -> u64 {
        if i + 1 < self.segments {
            self.seg_size()
        } else {
            self.plain_len - (self.segments - 1) * self.seg_size()
        }
    }
    /// Where segment `i` starts in the sealed file.
    pub fn segment_offset(&self, i: u64) -> u64 {
        HEADER_LEN as u64 + i * (self.seg_size() + TAG_LEN as u64)
    }
}

/// Sealed length of `plain_len` bytes with the default segment size.
pub fn sealed_len(plain_len: u64) -> u64 {
    Geometry::of_plain(SEG_LOG, plain_len).sealed_len()
}

// ---------------------------------------------------------------- the per-file cipher

/// K and the nonce prefix of one file.
#[derive(Clone)]
pub struct FileCipher {
    aead: Aes256Gcm,
    prefix: [u8; 7],
}

/// The HKDF info of a file: binds the version, the segment size and the
/// file's AAD (item id and kind) into its key.
pub fn key_info(seg_log: u8, aad: &str) -> String {
    format!("gleanash:seg2:{seg_log}:{aad}")
}

impl FileCipher {
    pub fn new(fk: &Key, aad: &str, h: &Header) -> FileCipher {
        let hk = hkdf::Hkdf::<sha2::Sha384>::new(Some(&h.salt), fk);
        let mut k = [0u8; 32];
        hk.expand(key_info(h.seg_log, aad).as_bytes(), &mut k).expect("32 bytes is a valid HKDF length");
        let aead = Aes256Gcm::new((&k).into());
        k.fill(0);
        FileCipher { aead, prefix: h.prefix }
    }
    fn nonce(&self, i: u64, last: bool) -> [u8; 12] {
        assert!(i < MAX_SEGMENTS, "segment counter");
        let mut n = [0u8; 12];
        n[..7].copy_from_slice(&self.prefix);
        n[7..11].copy_from_slice(&(i as u32).to_be_bytes());
        n[11] = last as u8;
        n
    }
    /// Seal segment `i` in place (the tag is appended).
    pub fn seal_segment(&self, i: u64, last: bool, buf: &mut Vec<u8>) {
        let n = self.nonce(i, last);
        self.aead.encrypt_in_place(Nonce::from_slice(&n), b"", buf).expect("segment encryption");
    }
    /// Open segment `i` in place: the plaintext, or `Segment(i)` and an empty buffer.
    pub fn open_segment(&self, i: u64, last: bool, buf: &mut Vec<u8>) -> Result<(), Error> {
        if i >= MAX_SEGMENTS {
            buf.clear();
            return Err(Error::Segment(i));
        }
        let n = self.nonce(i, last);
        match self.aead.decrypt_in_place(Nonce::from_slice(&n), b"", buf) {
            Ok(()) => Ok(()),
            Err(_) => {
                buf.fill(0);
                buf.clear();
                Err(Error::Segment(i))
            }
        }
    }
}

fn legacy_open(fk: &Key, aad: &str, sealed: &[u8]) -> Result<Vec<u8>, Error> {
    if sealed.len() < LEGACY_NONCE + TAG_LEN {
        return Err(Error::Legacy);
    }
    let mut buf = sealed[LEGACY_NONCE..].to_vec();
    let c = Aes256Gcm::new(fk.into());
    c.decrypt_in_place(Nonce::from_slice(&sealed[..LEGACY_NONCE]), aad.as_bytes(), &mut buf).map_err(|_| Error::Legacy)?;
    Ok(buf)
}

/// The legacy one-message format (tests and vectors only: nothing writes it).
pub fn legacy_seal(fk: &Key, aad: &str, data: &[u8], nonce: [u8; 12]) -> Vec<u8> {
    let mut buf = data.to_vec();
    Aes256Gcm::new(fk.into()).encrypt_in_place(Nonce::from_slice(&nonce), aad.as_bytes(), &mut buf).expect("encryption");
    let mut out = nonce.to_vec();
    out.extend_from_slice(&buf);
    out
}

// ---------------------------------------------------------------- sealing

/// Fill `buf` from `r` up to `n` bytes (fewer only at the end).
fn read_up_to(r: &mut dyn Read, buf: &mut Vec<u8>, n: usize) -> std::io::Result<()> {
    buf.clear();
    buf.reserve(n + TAG_LEN);
    let mut chunk = [0u8; 16 << 10];
    while buf.len() < n {
        let want = (n - buf.len()).min(chunk.len());
        match r.read(&mut chunk[..want]) {
            Ok(0) => break,
            Ok(k) => buf.extend_from_slice(&chunk[..k]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The sealed bytes of a plaintext stream, as a [`Read`] (feed it to
/// `Store::put_original`). Holds two segments. Optionally hashes the
/// plaintext on the way (the content hash `ch`, SHA-256).
pub struct SealReader<R: Read> {
    src: R,
    cipher: FileCipher,
    seg: usize,
    header: Option<[u8; HEADER_LEN]>,
    next: Vec<u8>,
    started: bool,
    out: Vec<u8>,
    pos: usize,
    i: u64,
    done: bool,
    plain_len: u64,
    hash: Option<sha2::Sha256>,
}

impl<R: Read> SealReader<R> {
    pub fn new(fk: &Key, aad: &str, src: R) -> SealReader<R> {
        SealReader::with_header(fk, aad, Header::random(SEG_LOG), src)
    }
    /// With a given header (known-answer vectors; never reuse a header).
    pub fn with_header(fk: &Key, aad: &str, h: Header, src: R) -> SealReader<R> {
        SealReader { src, cipher: FileCipher::new(fk, aad, &h), seg: h.seg_size() as usize, header: Some(h.to_bytes()), next: Vec::new(), started: false, out: Vec::new(), pos: 0, i: 0, done: false, plain_len: 0, hash: None }
    }
    /// Also compute SHA-256 of the plaintext ([`SealReader::sha256`]).
    pub fn hashing(mut self) -> Self {
        self.hash = Some(sha2::Sha256::new());
        self
    }
    /// Plaintext bytes sealed so far.
    pub fn plain_len(&self) -> u64 {
        self.plain_len
    }
    /// Everything was read.
    pub fn finished(&self) -> bool {
        self.done && self.pos >= self.out.len()
    }
    /// SHA-256 of the plaintext, once [`SealReader::finished`].
    pub fn sha256(&self) -> Option<[u8; 32]> {
        (self.finished()).then(|| self.hash.clone().map(|h| h.finalize().into())).flatten()
    }
    fn produce(&mut self) -> std::io::Result<()> {
        if let Some(h) = self.header.take() {
            self.out.clear();
            self.out.extend_from_slice(&h);
            self.pos = 0;
            return Ok(());
        }
        if !self.started {
            read_up_to(&mut self.src, &mut self.next, self.seg)?;
            self.started = true;
        }
        let mut cur = std::mem::take(&mut self.next);
        let last = if cur.len() < self.seg {
            true
        } else {
            let mut nxt = std::mem::take(&mut self.out);
            read_up_to(&mut self.src, &mut nxt, self.seg)?;
            let empty = nxt.is_empty();
            self.next = nxt;
            empty
        };
        if self.i >= MAX_SEGMENTS {
            return Err(std::io::Error::other("file too large for one sealed file"));
        }
        if let Some(h) = &mut self.hash {
            h.update(&cur);
        }
        self.plain_len += cur.len() as u64;
        self.cipher.seal_segment(self.i, last, &mut cur);
        self.i += 1;
        self.out = cur;
        self.pos = 0;
        self.done = last;
        Ok(())
    }
}

impl<R: Read> Read for SealReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.pos < self.out.len() {
                let n = buf.len().min(self.out.len() - self.pos);
                buf[..n].copy_from_slice(&self.out[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if self.done || buf.is_empty() {
                return Ok(0);
            }
            self.produce()?;
        }
    }
}

/// Seal `src` into `dst`; returns (plaintext length, SHA-256 of the plaintext).
pub fn seal_to(fk: &Key, aad: &str, src: &mut dyn Read, dst: &mut dyn Write) -> std::io::Result<(u64, [u8; 32])> {
    let mut r = SealReader::new(fk, aad, src).hashing();
    std::io::copy(&mut r, dst)?;
    Ok((r.plain_len(), r.sha256().expect("finished")))
}

/// Seal bytes in memory (previews, tests).
pub fn seal_bytes(fk: &Key, aad: &str, data: &[u8]) -> Vec<u8> {
    seal_bytes_with(fk, aad, Header::random(SEG_LOG), data)
}

pub fn seal_bytes_with(fk: &Key, aad: &str, h: Header, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(Geometry::of_plain(h.seg_log, data.len() as u64).sealed_len() as usize);
    let mut r = SealReader::with_header(fk, aad, h, data);
    r.read_to_end(&mut out).expect("reading memory");
    out
}

// ---------------------------------------------------------------- opening

enum Kind {
    Seg { cipher: FileCipher, geo: Geometry },
    Legacy(Arc<Vec<u8>>),
}

/// An opened sealed file: ranges, streaming copy and verification. Holds
/// the source, the key and at most one decrypted segment (the last one
/// read, for consecutive small reads). Legacy files are decrypted whole
/// at open.
pub struct Opener<R: ReadAt> {
    src: R,
    kind: Kind,
    cache: Mutex<Option<(u64, Arc<Vec<u8>>)>>,
}

impl<R: ReadAt> Opener<R> {
    /// Open `src` sealed under `fk` with `aad`. A segmented file is only
    /// checked for its geometry here (segments authenticate as they are
    /// read); a legacy file is decrypted and authenticated whole.
    pub fn new(src: R, fk: &Key, aad: &str) -> Result<Opener<R>, Error> {
        let size = src.size()?;
        let mut head = [0u8; HEADER_LEN];
        let hn = (size as usize).min(HEADER_LEN);
        src.read_exact_at(&mut head[..hn], 0)?;
        let kind = if is_segmented(&head[..hn]) {
            let h = Header::parse(&head[..hn]).ok_or_else(|| Error::Malformed("header".into()))?;
            let geo = Geometry::of_sealed(h.seg_log, size).ok_or_else(|| Error::Malformed(format!("length {size}")))?;
            Kind::Seg { cipher: FileCipher::new(fk, aad, &h), geo }
        } else {
            if size > LEGACY_MAX {
                return Err(Error::Malformed(format!("legacy file of {size} bytes")));
            }
            let mut all = vec![0u8; size as usize];
            src.read_exact_at(&mut all, 0)?;
            Kind::Legacy(Arc::new(legacy_open(fk, aad, &all)?))
        };
        Ok(Opener { src, kind, cache: Mutex::new(None) })
    }
    /// Plaintext length.
    pub fn len(&self) -> u64 {
        match &self.kind {
            Kind::Seg { geo, .. } => geo.plain_len,
            Kind::Legacy(b) => b.len() as u64,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn is_legacy(&self) -> bool {
        matches!(self.kind, Kind::Legacy(_))
    }
    pub fn geometry(&self) -> Option<Geometry> {
        match &self.kind {
            Kind::Seg { geo, .. } => Some(*geo),
            Kind::Legacy(_) => None,
        }
    }
    pub fn source(&self) -> &R {
        &self.src
    }
    fn decrypt(&self, cipher: &FileCipher, geo: &Geometry, i: u64, buf: &mut Vec<u8>) -> Result<(), Error> {
        let n = (geo.segment_plain_len(i) + TAG_LEN as u64) as usize;
        buf.clear();
        buf.resize(n, 0);
        self.src.read_exact_at(buf, geo.segment_offset(i))?;
        cipher.open_segment(i, i + 1 == geo.segments, buf)
    }
    /// The plaintext of segment `i` (segmented files).
    pub fn segment(&self, i: u64) -> Result<Arc<Vec<u8>>, Error> {
        let Kind::Seg { cipher, geo } = &self.kind else { return Err(Error::Range) };
        if i >= geo.segments {
            return Err(Error::Range);
        }
        if let Some((j, b)) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            if *j == i {
                return Ok(b.clone());
            }
        }
        let mut buf = Vec::new();
        self.decrypt(cipher, geo, i, &mut buf)?;
        let b = Arc::new(buf);
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((i, b.clone()));
        Ok(b)
    }
    /// Plaintext bytes `off .. off+len` (fewer at the end); only the
    /// segments covering them are read and decrypted.
    pub fn read_range(&self, off: u64, len: u64) -> Result<Vec<u8>, Error> {
        let total = self.len();
        if off > total || (off == total && len > 0 && total > 0) {
            return Err(Error::Range);
        }
        let end = off.saturating_add(len).min(total);
        match &self.kind {
            Kind::Legacy(b) => Ok(b[off as usize..end as usize].to_vec()),
            Kind::Seg { geo, .. } => {
                let mut out = Vec::with_capacity((end - off) as usize);
                let s = geo.seg_size();
                let mut x = off;
                while x < end {
                    let i = x / s;
                    let seg = self.segment(i)?;
                    let a = (x - i * s) as usize;
                    let b = ((end - i * s) as usize).min(seg.len());
                    out.extend_from_slice(&seg[a..b]);
                    x = i * s + b as u64;
                }
                Ok(out)
            }
        }
    }
    /// Stream the whole plaintext into `w`, segment by segment; stops at the
    /// first segment that does not open (nothing of it is written).
    pub fn copy_to(&self, w: &mut dyn Write) -> Result<u64, Error> {
        match &self.kind {
            Kind::Legacy(b) => {
                w.write_all(b)?;
                Ok(b.len() as u64)
            }
            Kind::Seg { cipher, geo } => {
                let mut buf = Vec::new();
                for i in 0..geo.segments {
                    self.decrypt(cipher, geo, i, &mut buf)?;
                    w.write_all(&buf)?;
                }
                Ok(geo.plain_len)
            }
        }
    }
    /// Every segment authenticates in order with the final flag on the last
    /// (the file "opens under the key"); one segment in memory. Returns the
    /// plaintext length.
    pub fn verify(&self) -> Result<u64, Error> {
        self.copy_to(&mut std::io::sink())
    }
    /// The whole plaintext (small files: previews, images to decode).
    pub fn read_all(&self) -> Result<Vec<u8>, Error> {
        if let Kind::Legacy(b) = &self.kind {
            return Ok(b.as_ref().clone());
        }
        let mut out = Vec::with_capacity(self.len() as usize);
        self.copy_to(&mut out)?;
        Ok(out)
    }
}

/// Does `src` open under `fk` with `aad` (streaming, one segment in memory)?
/// Returns the plaintext length.
pub fn verify<R: ReadAt>(src: R, fk: &Key, aad: &str) -> Result<u64, Error> {
    Opener::new(src, fk, aad)?.verify()
}

/// The plaintext of a sealed file held in memory (previews).
pub fn open_bytes(fk: &Key, aad: &str, sealed: &[u8]) -> Result<Vec<u8>, Error> {
    Opener::new(sealed, fk, aad)?.read_all()
}

// ---------------------------------------------------------------- prefixes

enum PState {
    /// Fewer than the header's bytes so far.
    Start,
    Seg { cipher: FileCipher, seg: usize, i: u64 },
    /// Not segmented: buffered whole (up to LEGACY_PEER_MAX), checked at `finish`.
    Legacy,
    Bad(u64),
}

/// Verifies a sealed file as its bytes arrive in order (a download):
/// every segment that is complete and followed by at least one more byte
/// must open as a non-final segment. [`PrefixVerifier::durable`] is the
/// verified prefix, [`PrefixVerifier::finish`] checks the final segment.
/// Memory: one segment (legacy files: the whole file, which is why a legacy
/// file over [`LEGACY_PEER_MAX`] is an error here).
pub struct PrefixVerifier {
    fk: Key,
    aad: String,
    state: PState,
    buf: Vec<u8>,
    verified: u64,
    fed: u64,
}

impl PrefixVerifier {
    pub fn new(fk: &Key, aad: &str) -> PrefixVerifier {
        PrefixVerifier { fk: *fk, aad: aad.into(), state: PState::Start, buf: Vec::new(), verified: 0, fed: 0 }
    }
    /// Bytes fed so far.
    pub fn fed(&self) -> u64 {
        self.fed
    }
    /// The prefix known to be authentic: `33 + j·(S+16)` after `j` verified
    /// segments, 0 before. None for a legacy file (no segments to check:
    /// the old rule applies, every byte on disk counts).
    pub fn durable(&self) -> Option<u64> {
        match self.state {
            PState::Legacy => None,
            _ => Some(self.verified),
        }
    }
    pub fn is_legacy(&self) -> bool {
        matches!(self.state, PState::Legacy)
    }
    /// Feed the next bytes. Err at the first segment that does not open (and
    /// on every call after it).
    pub fn feed(&mut self, mut data: &[u8]) -> Result<Option<u64>, Error> {
        if let PState::Bad(i) = self.state {
            return Err(Error::Segment(i));
        }
        self.fed += data.len() as u64;
        while !data.is_empty() {
            match &mut self.state {
                PState::Start => {
                    let need = HEADER_LEN - self.buf.len();
                    let k = need.min(data.len());
                    self.buf.extend_from_slice(&data[..k]);
                    data = &data[k..];
                    if self.buf.len() >= 9 && !is_segmented(&self.buf) {
                        self.state = PState::Legacy;
                        continue;
                    }
                    if self.buf.len() == HEADER_LEN {
                        let Some(h) = Header::parse(&self.buf) else {
                            self.state = PState::Bad(0);
                            return Err(Error::Malformed("header".into()));
                        };
                        self.state = PState::Seg { cipher: FileCipher::new(&self.fk, &self.aad, &h), seg: h.seg_size() as usize, i: 0 };
                        self.buf.clear();
                        self.verified = 0;
                    }
                }
                PState::Legacy => {
                    if self.buf.len() as u64 + data.len() as u64 > LEGACY_PEER_MAX {
                        self.state = PState::Bad(0);
                        self.buf = Vec::new();
                        return Err(Error::Malformed("legacy file too large".into()));
                    }
                    self.buf.extend_from_slice(data);
                    data = &[];
                }
                PState::Seg { cipher, seg, i } => {
                    let full = *seg + TAG_LEN;
                    // Keep one segment and the byte after it.
                    let k = (full + 1 - self.buf.len()).min(data.len());
                    self.buf.extend_from_slice(&data[..k]);
                    data = &data[k..];
                    if self.buf.len() == full + 1 {
                        let extra = self.buf[full];
                        self.buf.truncate(full);
                        if let Err(e) = cipher.open_segment(*i, false, &mut self.buf) {
                            let bad = *i;
                            self.state = PState::Bad(bad);
                            self.buf.clear();
                            return Err(e);
                        }
                        *i += 1;
                        self.verified = HEADER_LEN as u64 + *i * full as u64;
                        self.buf.clear();
                        self.buf.push(extra);
                    }
                }
                PState::Bad(i) => return Err(Error::Segment(*i)),
            }
        }
        Ok(self.durable())
    }
    /// More bytes follow what was fed (a part being resumed, whose total is
    /// larger): a complete segment held at the end is checked now, as a
    /// non-final one.
    pub fn more_follows(&mut self) -> Result<Option<u64>, Error> {
        if let PState::Seg { cipher, seg, i } = &mut self.state {
            if self.buf.len() == *seg + TAG_LEN {
                if let Err(e) = cipher.open_segment(*i, false, &mut self.buf) {
                    self.state = PState::Bad(*i);
                    self.buf.clear();
                    return Err(e);
                }
                *i += 1;
                self.verified = HEADER_LEN as u64 + *i * (*seg + TAG_LEN) as u64;
                self.buf.clear();
            }
        }
        if let PState::Bad(i) = self.state {
            return Err(Error::Segment(i));
        }
        Ok(self.durable())
    }
    /// All bytes are in: check the final segment (or the legacy file).
    /// Returns the plaintext length.
    pub fn finish(mut self) -> Result<u64, Error> {
        match std::mem::replace(&mut self.state, PState::Bad(0)) {
            PState::Bad(i) => Err(Error::Segment(i)),
            PState::Start => {
                if self.buf.len() >= 9 && is_segmented(&self.buf) {
                    Err(Error::Malformed("header".into()))
                } else {
                    legacy_open(&self.fk, &self.aad, &self.buf).map(|b| b.len() as u64)
                }
            }
            PState::Legacy => legacy_open(&self.fk, &self.aad, &self.buf).map(|b| b.len() as u64),
            PState::Seg { cipher, seg, i } => {
                let r = self.buf.len();
                if r < TAG_LEN || (i > 0 && r == TAG_LEN) || r > seg + TAG_LEN {
                    return Err(Error::Malformed(format!("final segment of {r} bytes")));
                }
                cipher.open_segment(i, true, &mut self.buf)?;
                Ok(i * seg as u64 + self.buf.len() as u64)
            }
        }
    }
}

/// The verified prefix of the first bytes of a sealed file (the bytes of a
/// partial download): `Ok(Some(len))`, `Ok(None)` for a legacy file, Err
/// at the first segment that does not open.
pub fn verify_prefix<R: Read>(fk: &Key, aad: &str, mut r: R) -> Result<Option<u64>, Error> {
    let mut v = PrefixVerifier::new(fk, aad);
    let mut b = vec![0u8; 64 << 10];
    loop {
        let n = match r.read(&mut b) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        v.feed(&b[..n])?;
    }
    Ok(v.durable())
}

#[cfg(test)]
mod tests;
