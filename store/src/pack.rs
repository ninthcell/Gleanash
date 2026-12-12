//! Previews packed into one file (carried over from the server's `thumbs.rs`).
//!
//! Tens of thousands of small files are slow to create, open and back up, so
//! all (sealed) previews live in one append-only file, `thumbs.pack`, read
//! with positional reads through a single open handle. `thumbs.idx` is an
//! append-only text index (`id offset length kind fnv32`, or `id -` for a
//! removal) loaded into memory at start-up. A preview is a hash-map lookup
//! plus one positional read; its checksum is checked on every read.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Previews are sealed by the app; the kind only says so.
pub const SEALED: u8 = 3;

#[derive(Clone, Copy)]
struct Entry {
    off: u64,
    len: u32,
    kind: u8,
    /// FNV-1a of the bytes: a preview is returned only if it still matches.
    sum: u32,
}

struct Inner {
    pack_path: PathBuf,
    idx_path: PathBuf,
    /// Length of the index file holding every complete line written.
    idx_len: u64,
    pack: File,
    idx: File,
    map: HashMap<String, Entry>,
    end: u64,
    garbage: u64,
    unsynced: bool,
}

pub struct Pack {
    reader: Arc<File>,
    inner: Mutex<Inner>,
}

pub(crate) fn read_at(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        f.read_exact_at(buf, off)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            let n = f.seek_read(&mut buf[done..], off + done as u64)?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
}

fn load_index(idx: &Path, pack_len: u64) -> HashMap<String, Entry> {
    let mut map: HashMap<String, Entry> = HashMap::new();
    let bytes = std::fs::read(idx).unwrap_or_default();
    // Only lines that end with a newline count: a line cut by a power failure
    // could otherwise parse as a wrong length.
    let complete = match bytes.iter().rposition(|b| *b == b'\n') {
        Some(i) => &bytes[..=i],
        None => &bytes[..0],
    };
    for line in String::from_utf8_lossy(complete).lines() {
        let f: Vec<&str> = line.split(' ').collect();
        match f.as_slice() {
            [id, "-"] => {
                map.remove(*id);
            }
            [id, off, len, kind, sum] => {
                let (Ok(off), Ok(len), Ok(kind), Ok(sum)) = (off.parse::<u64>(), len.parse::<u32>(), kind.parse::<u8>(), u32::from_str_radix(sum, 16)) else { continue };
                if off.checked_add(len as u64).is_none_or(|end| end > pack_len) {
                    continue; // the data never reached the disk
                }
                map.insert(id.to_string(), Entry { off, len, kind, sum });
            }
            _ => {}
        }
    }
    map
}

fn fnv(b: &[u8]) -> u32 {
    b.iter().fold(0x811c_9dc5u32, |h, x| (h ^ *x as u32).wrapping_mul(0x0100_0193))
}

impl Pack {
    /// Open (creating if needed). Previews for which `keep` is false are
    /// dropped, and the pack is rewritten when more than half of it is garbage.
    pub fn open(dir: &Path, keep: impl Fn(&str) -> bool) -> std::io::Result<Pack> {
        let pack_path = dir.join("thumbs.pack");
        let idx_path = dir.join("thumbs.idx");
        // Finish or roll back a compaction that was interrupted.
        let marker = dir.join("thumbs.compacting");
        if marker.exists() {
            if dir.join("thumbs.pack.tmp").exists() {
                let _ = std::fs::remove_file(dir.join("thumbs.pack.tmp"));
                let _ = std::fs::remove_file(dir.join("thumbs.idx.tmp"));
            } else if dir.join("thumbs.idx.tmp").exists() {
                crate::disk::rename(&dir.join("thumbs.idx.tmp"), &idx_path)?;
            }
            std::fs::remove_file(&marker)?;
        }
        let pack_len = std::fs::metadata(&pack_path).map(|m| m.len()).unwrap_or(0);
        let mut map = load_index(&idx_path, pack_len);
        map.retain(|id, _| keep(id));
        let live_bytes: u64 = map.values().map(|e| e.len as u64).sum();
        let garbage = pack_len.saturating_sub(live_bytes);
        if garbage > 8 * 1024 * 1024 && garbage > live_bytes {
            compact(dir, &pack_path, &idx_path, &mut map)?;
        } else {
            // Rewrite the index (drops removals, dead entries and a cut last line).
            write_index(&dir.join("thumbs.idx.tmp"), &map)?;
            crate::disk::rename(&dir.join("thumbs.idx.tmp"), &idx_path)?;
            crate::sync_dir(dir);
        }
        let pack = OpenOptions::new().create(true).append(true).open(&pack_path)?;
        let end = pack.metadata()?.len();
        let idx = OpenOptions::new().create(true).append(true).open(&idx_path)?;
        let reader = Arc::new(File::open(&pack_path)?);
        let garbage = end.saturating_sub(map.values().map(|e| e.len as u64).sum());
        let idx_len = idx.metadata()?.len();
        Ok(Pack { reader, inner: Mutex::new(Inner { pack_path, idx_path, idx_len, pack, idx, map, end, garbage, unsynced: false }) })
    }

    /// Open for reading only (a backup being checked, a library on a full
    /// disk): nothing is created, rewritten or compacted. Writes fail (the
    /// handles are read-only; the store refuses them before that).
    pub fn open_read_only(dir: &Path) -> std::io::Result<Pack> {
        let pack_path = dir.join("thumbs.pack");
        let idx_path = dir.join("thumbs.idx");
        let pack_len = std::fs::metadata(&pack_path).map(|m| m.len()).unwrap_or(0);
        let mut map = load_index(&idx_path, pack_len);
        if !pack_path.exists() {
            map.clear();
        }
        // Stand-ins when there is no pack yet: never read (the map is empty).
        let any = if pack_path.exists() { pack_path.clone() } else { dir.join("library.json") };
        let pack = File::open(&any)?;
        let idx = File::open(if idx_path.exists() { &idx_path } else { &any })?;
        let reader = Arc::new(File::open(&any)?);
        let garbage = pack_len.saturating_sub(map.values().map(|e| e.len as u64).sum());
        Ok(Pack { reader, inner: Mutex::new(Inner { pack_path, idx_path, idx_len: 0, pack, idx, map, end: pack_len, garbage, unsynced: false }) })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Add a preview. Data first, flushed; then its index line, flushed. The
    /// record that refers to it is committed only after this returns, so a
    /// committed record never points at preview bytes that are not on disk.
    pub fn put(&self, id: &str, bytes: &[u8], kind: u8) -> std::io::Result<()> {
        let mut g = self.lock();
        let off = g.end;
        let pp = g.pack_path.clone();
        let res = crate::space::write_all(&mut g.pack, &pp, bytes).and_then(|_| crate::space::check_fsync(&pp)).and_then(|_| g.pack.sync_data());
        if let Err(e) = res {
            // Find the real end again; a partial write becomes garbage.
            g.end = g.pack.metadata().map(|m| m.len()).unwrap_or(g.end);
            return Err(e);
        }
        g.end += bytes.len() as u64;
        let sum = fnv(bytes);
        let line = format!("{id} {off} {} {kind} {sum:08x}\n", bytes.len());
        let ip = g.idx_path.clone();
        if let Err(e) = crate::space::write_all(&mut g.idx, &ip, line.as_bytes()) {
            // Cut the torn line off again: the next line must not continue it
            // (it would read as another id's entry, or drop that one).
            let _ = OpenOptions::new().write(true).open(&ip).and_then(|f| f.set_len(g.idx_len));
            return Err(e);
        }
        g.idx_len += line.len() as u64;
        g.idx.sync_data()?;
        if let Some(old) = g.map.insert(id.to_string(), Entry { off, len: bytes.len() as u32, kind, sum }) {
            g.garbage += old.len as u64;
        }
        Ok(())
    }

    /// The preview bytes. Takes the lock only for the lookup; a preview whose
    /// checksum no longer matches is treated as missing.
    pub fn get(&self, id: &str) -> Option<Vec<u8>> {
        let e = *self.lock().map.get(id)?;
        let mut buf = vec![0u8; e.len as usize];
        read_at(&self.reader, &mut buf, e.off).ok()?;
        if fnv(&buf) != e.sum {
            return None;
        }
        Some(buf)
    }

    pub fn len_of(&self, id: &str) -> Option<u64> {
        self.lock().map.get(id).map(|e| e.len as u64)
    }

    pub fn has(&self, id: &str) -> bool {
        self.lock().map.contains_key(id)
    }

    /// The pack's and the index's lengths now (a backup copies these prefixes:
    /// both files are only appended to while open).
    pub fn frozen(&self) -> (u64, u64) {
        let g = self.lock();
        (g.end, g.idx_len)
    }

    pub fn ids(&self) -> Vec<String> {
        self.lock().map.keys().cloned().collect()
    }

    pub fn remove(&self, id: &str) {
        let mut g = self.lock();
        if let Some(e) = g.map.remove(id) {
            g.garbage += e.len as u64;
            let ip = g.idx_path.clone();
            let line = format!("{id} -\n");
            if crate::space::write_all(&mut g.idx, &ip, line.as_bytes()).is_ok() {
                g.idx_len += line.len() as u64;
            } else {
                let _ = OpenOptions::new().write(true).open(&ip).and_then(|f| f.set_len(g.idx_len));
            }
            g.unsynced = true;
        }
    }

    /// Make removals durable (called by the background writer).
    pub fn sync(&self) {
        let mut g = self.lock();
        if g.unsynced {
            let _ = g.pack.sync_data();
            let _ = g.idx.sync_data();
            g.unsynced = false;
        }
    }

    /// (previews, pack bytes, unused bytes)
    pub fn stats(&self) -> (usize, u64, u64) {
        let g = self.lock();
        (g.map.len(), g.end, g.garbage)
    }
}

fn write_index(path: &PathBuf, map: &HashMap<String, Entry>) -> std::io::Result<()> {
    let mut f = std::io::BufWriter::new(crate::space::Charged { w: File::create(path)?, path });
    for (id, e) in map {
        writeln!(f, "{id} {} {} {} {:08x}", e.off, e.len, e.kind, e.sum)?;
    }
    f.into_inner().map_err(|e| e.into_error())?.w.sync_all()
}

/// Copy only live previews into a new pack (start-up only).
fn compact(dir: &Path, pack_path: &Path, idx_path: &Path, map: &mut HashMap<String, Entry>) -> std::io::Result<()> {
    let old = File::open(pack_path)?;
    let tmp = dir.join("thumbs.pack.tmp");
    let mut out = std::io::BufWriter::new(crate::space::Charged { w: File::create(&tmp)?, path: &tmp });
    let mut off = 0u64;
    let mut new_map = HashMap::with_capacity(map.len());
    for (id, e) in map.iter() {
        let mut buf = vec![0u8; e.len as usize];
        if read_at(&old, &mut buf, e.off).is_err() {
            continue;
        }
        out.write_all(&buf)?;
        new_map.insert(id.clone(), Entry { off, len: e.len, kind: e.kind, sum: e.sum });
        off += e.len as u64;
    }
    out.into_inner().map_err(|e| e.into_error())?.w.sync_all()?;
    drop(old);
    write_index(&dir.join("thumbs.idx.tmp"), &new_map)?;
    File::create(dir.join("thumbs.compacting"))?.sync_all()?;
    crate::disk::rename(&tmp, pack_path)?;
    crate::disk::rename(&dir.join("thumbs.idx.tmp"), idx_path)?;
    std::fs::remove_file(dir.join("thumbs.compacting"))?;
    *map = new_map;
    Ok(())
}

#[cfg(test)]
#[path = "pack_tests.rs"]
mod tests;
