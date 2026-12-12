//! Throughput and seek latency per segment size (docs/FILE_FORMAT.md §8):
//!   cargo run --release -p gleanash-fileseal --example bench [MB] [dir]
//! Seal and open in memory (MB/s, one thread), verify and 64 KiB random
//! reads from a file on disk (cold-ish: the file is larger than one read,
//! but the OS cache is warm after sealing; reported as is).

use gleanash_fileseal::*;
use std::io::Read;
use std::time::Instant;

fn main() {
    let mb: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(256);
    let dir = std::env::args().nth(2).map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let fk = [5u8; 32];
    let aad = "gleanash:original:benchfile";
    let n = mb << 20;
    let plain: Vec<u8> = (0..n).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    println!("| segment | seal MB/s | open (whole, in memory) MB/s | verify from disk MB/s | 64 KiB random read from disk | overhead |");
    println!("|---|---|---|---|---|---|");
    for log in [12u8, 14, 16, 18, 20] {
        let h = Header::random(log);
        let t = Instant::now();
        let mut sealed = Vec::with_capacity(n + n / 64);
        SealReader::with_header(&fk, aad, h, &plain[..]).read_to_end(&mut sealed).unwrap();
        let seal = t.elapsed().as_secs_f64();
        let t = Instant::now();
        let back = open_bytes(&fk, aad, &sealed).unwrap();
        let open = t.elapsed().as_secs_f64();
        assert!(back == plain);
        drop(back);
        let path = dir.join(format!("gl-fileseal-bench-{log}.bin"));
        std::fs::write(&path, &sealed).unwrap();
        let f = std::fs::File::open(&path).unwrap();
        let t = Instant::now();
        verify(&f, &fk, aad).unwrap();
        let ver = t.elapsed().as_secs_f64();
        let o = Opener::new(&f, &fk, aad).unwrap();
        let mut x = 88_172_645_463_325_252u64;
        let reads = 500;
        let t = Instant::now();
        for _ in 0..reads {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let off = x % (n as u64 - 65_536);
            o.read_range(off, 65_536).unwrap();
        }
        let seek = t.elapsed().as_secs_f64() * 1000.0 / reads as f64;
        drop(o);
        drop(f);
        let _ = std::fs::remove_file(&path);
        let m = n as f64 / 1e6;
        println!(
            "| {} KiB | {:.0} | {:.0} | {:.0} | {:.3} ms | {:.3} % |",
            1 << (log - 10),
            m / seal,
            m / open,
            m / ver,
            seek,
            (sealed.len() - n) as f64 * 100.0 / n as f64
        );
    }
}
