//! Reading an original that is still arriving.
//!
//! The downloader (`gleanash-sync`'s `StoreHost`) **publishes** each original
//! it is receiving as a [`PartPub`]: the sealed length it will have
//! (`total`), how many of its first bytes may be read (`readable`), and a
//! generation number that changes whenever the partial file is discarded,
//! restarted or finished. A [`PartReader`] reads the part file through a
//! second, read-only handle and only inside `readable`.
//!
//! What may be read is decided by the downloader, never here: it is the
//! prefix whose segments passed their tags as they arrived (docs/FILE_FORMAT.md
//! §5; `PrefixVerifier::durable`), so no byte of a segment that did not
//! authenticate is ever handed out. Without a segment check (the item's key
//! is unknown, or a legacy file) `readable` stays 0.
//!
//! Nothing here touches the durability gate: the reader only reads, and an
//! original is advertised (`blob_have`) only after it was verified whole and
//! placed (`Incoming::finish_if`).

use super::*;

/// What a download in progress publishes. Plain data: copy it out of
/// [`PartPub::state`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartState {
    /// Changes (to a number never seen before in this store) whenever the
    /// partial file's content may differ from what readers saw: the download
    /// was aborted, restarted, finished, or its total changed. A reader that
    /// opened at another generation fails with [`PartError::Changed`].
    pub generation: u64,
    /// The sealed length of the finished file; 0 until the sender said.
    pub total: u64,
    /// The first `readable` bytes of the part are authentic segments and may
    /// be read. Only grows within one generation.
    pub readable: u64,
    /// Counts every change of this state (including a grow of `readable`):
    /// compare with the last one seen, see [`PartPub::wait_change`].
    pub version: u64,
    /// False once the download ended (finished or aborted): the same bytes
    /// are then in place (`has_blob`) or gone.
    pub live: bool,
}

/// The shared state of one download in progress ([`Store::publish_part`]).
pub struct PartPub {
    st: Mutex<PartState>,
    cv: Condvar,
    /// The store's source of generation numbers.
    gens: Arc<AtomicU64>,
    /// Ranges fetched ahead into memory.
    pub(crate) ranges: Mutex<range::RangeBuf>,
    /// How far past the verified front a missing segment must be before it is asked for ahead.
    pub(crate) near: AtomicU64,
}

impl PartPub {
    fn new(gens: Arc<AtomicU64>) -> PartPub {
        let generation = gens.fetch_add(1, Ordering::Relaxed) + 1;
        PartPub { st: Mutex::new(PartState { generation, total: 0, readable: 0, version: 1, live: true }), cv: Condvar::new(), gens, ranges: Mutex::new(range::RangeBuf::default()), near: AtomicU64::new(range::RANGE_NEAR) }
    }
    fn fresh(&self) -> u64 {
        self.gens.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// The state now.
    pub fn state(&self) -> PartState {
        *lock(&self.st)
    }

    /// Wait until [`PartState::version`] is not `seen` any more (something
    /// changed: more is readable, the generation moved, the download ended)
    /// or `timeout` passes; returns the state then. For a poll-free waiter
    /// (a held HTTP request): `let mut v = 0; loop { let s = p.wait_change(v, t); v = s.version; … }`.
    pub fn wait_change(&self, seen: u64, timeout: Duration) -> PartState {
        let g = lock(&self.st);
        let (g, _) = self.cv.wait_timeout_while(g, timeout, |s| s.version == seen).unwrap_or_else(|e| e.into_inner());
        *g
    }

    pub(crate) fn change(&self, f: impl FnOnce(&mut PartState) -> bool) {
        let mut g = lock(&self.st);
        if f(&mut g) {
            g.version += 1;
            drop(g);
            self.cv.notify_all();
        }
    }

    /// The sender said how long the sealed file is. A total that differs
    /// from a known one means another file: the generation moves to `fresh`
    /// and nothing is readable.
    pub fn set_total(&self, total: u64) {
        let fresh = || self.fresh();
        let mut moved = false;
        self.change(|s| {
            if s.total == total {
                return false;
            }
            if s.total != 0 {
                s.generation = fresh();
                s.readable = 0;
                moved = true;
            }
            s.total = total;
            true
        });
        if moved {
            // Another file: what was fetched ahead belongs to the old one.
            self.range_clear();
        }
    }

    /// The prefix the downloader found authentic and has on disk. Never goes
    /// back within a generation (a shorter value is ignored).
    pub fn set_readable(&self, readable: u64) {
        self.change(|s| {
            if !s.live || readable <= s.readable {
                return false;
            }
            s.readable = readable;
            true
        });
    }

    /// The download ended (or restarted under a new publication): readers of
    /// this one fail from now on.
    fn retire(&self) {
        self.range_clear();
        let fresh = self.fresh();
        self.change(|s| {
            s.generation = fresh;
            s.readable = 0;
            s.live = false;
            true
        });
    }
}

/// Why a [`PartReader`] read gave nothing. Wrapped in an `io::Error`
/// (`ErrorKind::WouldBlock` / `NotFound`): find it with [`part_error`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartError {
    /// The bytes asked for are not (verified) here yet; `readable` is how
    /// much is, `generation` the one this reader belongs to.
    NotYet { generation: u64, readable: u64 },
    /// The partial file was discarded, restarted or finished since this
    /// reader opened: read again from a new one (or the placed original).
    Changed { generation: u64 },
}

impl std::fmt::Display for PartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PartError::NotYet { readable, .. } => write!(f, "not received yet ({readable} bytes are readable)"),
            PartError::Changed { .. } => write!(f, "the download changed"),
        }
    }
}

impl std::error::Error for PartError {}

impl From<PartError> for std::io::Error {
    fn from(e: PartError) -> std::io::Error {
        let kind = match e {
            PartError::NotYet { .. } => std::io::ErrorKind::WouldBlock,
            PartError::Changed { .. } => std::io::ErrorKind::NotFound,
        };
        std::io::Error::new(kind, e)
    }
}

/// The [`PartError`] inside an `io::Error`, if that is what it carries.
pub fn part_error(e: &std::io::Error) -> Option<PartError> {
    e.get_ref()?.downcast_ref::<PartError>().copied()
}

/// The partial file of an original being received, readable at positions
/// (its own read-only handle) inside the published `readable` prefix, as if
/// it were a file of `total` bytes. Implements the same two operations the
/// sealed-file opener needs (`size`, `read_exact_at`).
pub struct PartReader {
    file: File,
    share: Arc<PartPub>,
    generation: u64,
    total: u64,
    /// The playback this reader serves: which memory ranges it may read.
    tag: Option<String>,
}

impl PartReader {
    /// Read the memory ranges of playback `tag` beyond the verified front.
    pub fn with_tag(mut self, tag: Option<String>) -> PartReader {
        self.tag = tag;
        self
    }
    pub fn tag(&self) -> Option<&str> {
        self.tag.as_deref()
    }
    /// Can `len` sealed bytes at `off` be read now: inside the verified front
    /// or all of them in this playback's memory ranges?
    pub fn can_read(&self, off: u64, len: u64) -> bool {
        match self.readable() {
            Ok(r) if off + len <= r => true,
            Ok(_) => self.share.range_has(self.tag(), off, len),
            Err(_) => false,
        }
    }
    /// The sealed length of the finished file.
    pub fn size(&self) -> u64 {
        self.total
    }
    /// The generation this reader belongs to.
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// The shared state (to wait for more, see [`PartPub::wait_change`]).
    pub fn share(&self) -> &Arc<PartPub> {
        &self.share
    }
    /// How many of the first bytes can be read now, or `Changed`.
    pub fn readable(&self) -> std::io::Result<u64> {
        let s = self.share.state();
        if !s.live || s.generation != self.generation {
            return Err(PartError::Changed { generation: s.generation }.into());
        }
        Ok(s.readable)
    }
    /// Fill `buf` from `off`: `NotYet` when any of it lies beyond the
    /// readable prefix and is not all in this playback's memory ranges
    /// (nothing is returned of a partly readable range). The caller
    /// authenticates what it gets (the segment opener does).
    pub fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        let readable = self.readable()?;
        let end = off.checked_add(buf.len() as u64);
        if end.is_none_or(|e| e > readable) {
            if self.share.range_read(self.tag(), buf, off) {
                // Still this download: a restart in between cleared the ranges.
                self.readable()?;
                return Ok(());
            }
            return Err(PartError::NotYet { generation: self.generation, readable }.into());
        }
        pack::read_at(&self.file, buf, off)?;
        // Bytes below `readable` are never rewritten within a generation, but
        // look again: a restart in between means these may be another file's.
        self.readable()?;
        Ok(())
    }
}

impl Store {
    /// Start publishing the download of original `id` (the downloader calls
    /// this when it opens the part). Replaces and retires an earlier
    /// publication of the same id.
    pub fn publish_part(&self, id: &str) -> Arc<PartPub> {
        let p = Arc::new(PartPub::new(self.inner.part_gen.clone()));
        let old = lock(&self.inner.parts).insert(id.to_string(), p.clone());
        if let Some(old) = old {
            old.retire();
        }
        p
    }

    /// The download of original `id` in progress, if one publishes.
    pub fn part_pub(&self, id: &str) -> Option<Arc<PartPub>> {
        lock(&self.inner.parts).get(id).cloned()
    }

    /// The download of `id` ended (finished, aborted, restarted from 0):
    /// readers fail with `Changed` and the publication goes.
    pub fn retire_part(&self, id: &str) {
        if let Some(old) = lock(&self.inner.parts).remove(id) {
            old.retire();
        }
    }

    /// A reader of the partial original `id`. `NotFound` when no download
    /// publishes (or it does not know its total yet).
    pub fn part_reader(&self, id: &str) -> std::io::Result<PartReader> {
        self.check(id)?;
        let none = || std::io::Error::new(std::io::ErrorKind::NotFound, "no download in progress");
        let share = self.part_pub(id).ok_or_else(none)?;
        let s = share.state();
        if !s.live || s.total == 0 {
            return Err(none());
        }
        let path = self.inner.dir.join("tmp").join(format!("in-original-{id}.part"));
        // Read-only: Rust opens with every share mode on Windows, so the
        // downloader's appends, its fsyncs and the final rename all go on.
        let file = File::open(path).map_err(|_| none())?;
        // Opened after the state was read: if the download restarted between
        // the two, the generation tells (the handle may be of a newer file).
        let now = share.state();
        if !now.live || now.generation != s.generation || now.total != s.total {
            return Err(PartError::Changed { generation: now.generation }.into());
        }
        Ok(PartReader { file, share, generation: s.generation, total: s.total, tag: None })
    }
}
