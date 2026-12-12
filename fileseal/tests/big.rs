//! Large files in bounded memory: seal a generated file (never held in
//! memory) to disk, verify it, read random ranges and stream it out, with a
//! counting allocator asserting the peak heap use stays at a few segments.
//!
//! Default 96 MiB (runs with the other tests). The 2 GB run:
//! `GL_BIG_BYTES=2147483648 cargo test -p gleanash-fileseal --release --test big -- --nocapture`
//! (`GL_BIG_DIR` picks the disk; the file is deleted afterwards).

use gleanash_fileseal::*;
use sha2::Digest;
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let n = NOW.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(n, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        NOW.fetch_sub(l.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Plaintext that is cheap to make anywhere: byte `i` depends on `i` only
/// ("sparse content": mostly zeros with a counter every 4 KiB).
fn byte_at(i: u64) -> u8 {
    if i % 4096 < 8 {
        (i / 4096).to_le_bytes()[(i % 8) as usize]
    } else {
        0
    }
}

struct Gen {
    at: u64,
    len: u64,
}

impl Read for Gen {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.len - self.at).min(buf.len() as u64) as usize;
        for (k, b) in buf[..n].iter_mut().enumerate() {
            *b = byte_at(self.at + k as u64);
        }
        self.at += n as u64;
        Ok(n)
    }
}

fn reset_peak() -> usize {
    let n = NOW.load(Ordering::Relaxed);
    PEAK.store(n, Ordering::Relaxed);
    n
}

fn peak_over(base: usize) -> usize {
    PEAK.load(Ordering::Relaxed).saturating_sub(base)
}

#[test]
fn a_large_file_in_bounded_memory() {
    let len: u64 = std::env::var("GL_BIG_BYTES").ok().and_then(|s| s.parse().ok()).unwrap_or(96 << 20);
    let dir = std::env::var("GL_BIG_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    let path = dir.join(format!("gl-fileseal-big-{}.bin", std::process::id()));
    let fk: Key = [3u8; 32];
    let aad = "gleanash:original:bigfile01";
    let limit = 8 * ((1usize << SEG_LOG) + TAG_LEN) + (256 << 10); // a few segments and I/O buffers
    let mb = len as f64 / 1e6;

    // Seal (with the content hash in the same pass).
    let base = reset_peak();
    let t = Instant::now();
    let (n, h) = {
        let mut f = std::io::BufWriter::with_capacity(1 << 16, std::fs::File::create(&path).unwrap());
        seal_to(&fk, aad, &mut Gen { at: 0, len }, &mut f).unwrap()
    };
    let seal_s = t.elapsed().as_secs_f64();
    let seal_peak = peak_over(base);
    assert_eq!(n, len);
    let mut reference = sha2::Sha256::new();
    std::io::copy(&mut Gen { at: 0, len }, &mut DigestWriter(&mut reference)).unwrap();
    assert_eq!(h.as_slice(), reference.finalize().as_slice());

    let file = std::fs::File::open(&path).unwrap();
    assert_eq!(file.metadata().unwrap().len(), sealed_len(len));

    // Verify.
    let base = reset_peak();
    let t = Instant::now();
    assert_eq!(verify(&file, &fk, aad).unwrap(), len);
    let verify_s = t.elapsed().as_secs_f64();
    let verify_peak = peak_over(base);

    // Random ranges (seek latency).
    let o = Opener::new(&file, &fk, aad).unwrap();
    let base = reset_peak();
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let t = Instant::now();
    let reads = 200;
    for _ in 0..reads {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let off = x % len;
        let want = (64 << 10).min(len - off);
        let b = o.read_range(off, want).unwrap();
        assert_eq!(b.len() as u64, want);
        for (k, v) in b.iter().enumerate().step_by(997) {
            assert_eq!(*v, byte_at(off + k as u64));
        }
    }
    let seek_ms = t.elapsed().as_secs_f64() * 1000.0 / reads as f64;
    let range_peak = peak_over(base);

    // Stream it all out (export).
    let base = reset_peak();
    let mut d = sha2::Sha256::new();
    o.copy_to(&mut DigestWriter(&mut d)).unwrap();
    let copy_peak = peak_over(base);
    drop(o);
    drop(file);
    std::fs::remove_file(&path).unwrap();

    println!("big file {mb:.0} MB: seal {:.0} MB/s (peak heap +{} KiB), verify {:.0} MB/s (+{} KiB), 64 KiB random read {seek_ms:.3} ms (+{} KiB), copy out (+{} KiB)", mb / seal_s, seal_peak >> 10, mb / verify_s, verify_peak >> 10, range_peak >> 10, copy_peak >> 10);
    for (what, p) in [("seal", seal_peak), ("verify", verify_peak), ("ranges", range_peak), ("copy", copy_peak)] {
        assert!(p <= limit, "{what}: peak heap grew by {p} bytes (limit {limit})");
    }
}

struct DigestWriter<'a>(&'a mut sha2::Sha256);
impl std::io::Write for DigestWriter<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
