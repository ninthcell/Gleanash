use super::*;

const FK: Key = [7u8; 32];
const AAD: &str = "gleanash:original:item0001";
/// Small segments (1 KiB) so every case has several of them.
const L: u8 = 10;
const S: usize = 1 << L;
const T: usize = S + TAG_LEN;

fn plain(n: usize, seed: u32) -> Vec<u8> {
    (0..n).map(|i| ((i as u32).wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8).collect()
}

fn seal(data: &[u8]) -> Vec<u8> {
    seal_bytes_with(&FK, AAD, Header::random(L), data)
}

/// A small deterministic generator (no dependencies).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
}

fn fails_at(sealed: &[u8], fk: &Key, aad: &str) -> Result<u64, String> {
    match verify(sealed, fk, aad) {
        Ok(n) => Err(format!("opened ({n} bytes)")),
        Err(Error::Segment(i)) => Ok(i),
        Err(Error::Malformed(_)) => Ok(u64::MAX),
        Err(e) => Err(format!("{e}")),
    }
}

#[test]
fn round_trip_at_every_boundary() {
    for n in [0, 1, S - 1, S, S + 1, 2 * S, 3 * S + 5, 7 * S] {
        let p = plain(n, 1);
        let s = seal(&p);
        let g = Geometry::of_plain(L, n as u64);
        assert_eq!(s.len() as u64, g.sealed_len(), "{n}");
        assert_eq!(Geometry::of_sealed(L, s.len() as u64), Some(g), "{n}");
        assert!(is_segmented(&s));
        assert_eq!(open_bytes(&FK, AAD, &s).unwrap(), p, "{n}");
        assert_eq!(verify(&s[..], &FK, AAD).unwrap(), n as u64);
        let o = Opener::new(&s[..], &FK, AAD).unwrap();
        assert_eq!(o.len(), n as u64);
        assert!(!o.is_legacy());
    }
    // The default size, and the streaming sealer with its hash.
    let p = plain(300_000, 9);
    let mut out = Vec::new();
    let (n, h) = seal_to(&FK, AAD, &mut &p[..], &mut out).unwrap();
    assert_eq!(n, p.len() as u64);
    assert_eq!(h.as_slice(), sha2::Sha256::digest(&p).as_slice());
    assert_eq!(out.len() as u64, sealed_len(p.len() as u64));
    assert_eq!(out[9], SEG_LOG);
    assert_eq!(open_bytes(&FK, AAD, &out).unwrap(), p);
}

#[test]
fn every_length_has_at_most_one_reading() {
    let mut valid = std::collections::BTreeMap::new();
    for n in 0..7 * S as u64 {
        let g = Geometry::of_plain(L, n);
        assert!(valid.insert(g.sealed_len(), g).is_none(), "two plaintext lengths seal to {}", g.sealed_len());
    }
    for c in 0..(HEADER_LEN + 6 * T + 40) as u64 {
        assert_eq!(Geometry::of_sealed(L, c), valid.get(&c).copied(), "sealed length {c}");
    }
}

#[test]
fn a_bit_flipped_anywhere_is_found_where_it_is() {
    let p = plain(3 * S + 100, 2);
    let s = seal(&p);
    let mut rng = Rng(0x1234_5678);
    // Every header byte, and in each segment its first, a middle and its last (tag) byte.
    let mut spots: Vec<usize> = (0..HEADER_LEN).collect();
    for i in 0..4 {
        let a = HEADER_LEN + i * T;
        let end = (a + T).min(s.len());
        spots.extend([a, a + (end - a) / 2, end - 1]);
    }
    for at in spots {
        let mut d = s.clone();
        d[at] ^= 1 << rng.below(8);
        if at < 9 {
            // The magic or version changed: read as legacy, which does not open either.
            assert!(matches!(verify(&d[..], &FK, AAD), Err(Error::Legacy) | Err(Error::Malformed(_))), "byte {at}");
            continue;
        }
        let got = fails_at(&d, &FK, AAD).unwrap_or_else(|e| panic!("byte {at}: {e}"));
        if at < HEADER_LEN {
            assert!(got == 0 || got == u64::MAX, "header byte {at}: failed at {got}");
            continue;
        }
        let seg = ((at - HEADER_LEN) / T) as u64;
        assert_eq!(got, seg, "byte {at}");
        // The other segments still read; the damaged one never returns bytes.
        let o = Opener::new(&d[..], &FK, AAD).unwrap();
        for i in 0..4u64 {
            let r = o.read_range(i * S as u64, 10);
            if i == seg {
                assert!(matches!(r, Err(Error::Segment(j)) if j == seg));
            } else {
                assert_eq!(r.unwrap(), &p[i as usize * S..i as usize * S + 10]);
            }
        }
        // A streaming copy writes exactly the authentic segments before it.
        let mut w = Vec::new();
        assert!(o.copy_to(&mut w).is_err());
        assert_eq!(w, &p[..seg as usize * S]);
    }
}

fn seg_at(s: &[u8], i: usize) -> &[u8] {
    &s[HEADER_LEN + i * T..(HEADER_LEN + (i + 1) * T).min(s.len())]
}

#[test]
fn swapped_dropped_appended_spliced_and_cut_files_fail_at_the_right_place() {
    let p = plain(4 * S, 3); // four full segments, the last full too
    let s = seal(&p);
    // Swap segments 1 and 2.
    let mut d = s.clone();
    let (a, b) = (seg_at(&s, 1).to_vec(), seg_at(&s, 2).to_vec());
    d[HEADER_LEN + T..HEADER_LEN + 2 * T].copy_from_slice(&b);
    d[HEADER_LEN + 2 * T..HEADER_LEN + 3 * T].copy_from_slice(&a);
    assert_eq!(fails_at(&d, &FK, AAD), Ok(1), "swapped");
    // Duplicate segment 0 over segment 1.
    let mut d = s.clone();
    d.copy_within(HEADER_LEN..HEADER_LEN + T, HEADER_LEN + T);
    assert_eq!(fails_at(&d, &FK, AAD), Ok(1), "duplicated");
    // Drop the last segment: a valid length whose last segment is not final.
    let d = &s[..HEADER_LEN + 3 * T];
    assert_eq!(fails_at(d, &FK, AAD), Ok(2), "dropped last");
    let o = Opener::new(d, &FK, AAD).unwrap();
    assert_eq!(o.read_range(0, 2 * S as u64).unwrap(), &p[..2 * S], "the authentic segments before it still read");
    // Append a segment (a copy of segment 1): the old final one is no longer last.
    let mut d = s.clone();
    d.extend_from_slice(seg_at(&s, 1));
    assert_eq!(fails_at(&d, &FK, AAD), Ok(3), "appended");
    // Splice segment 2 of another file with the same key and id.
    let other = seal(&plain(4 * S, 4));
    let mut d = s.clone();
    d[HEADER_LEN + 2 * T..HEADER_LEN + 3 * T].copy_from_slice(seg_at(&other, 2));
    assert_eq!(fails_at(&d, &FK, AAD), Ok(2), "spliced from another file");
    // The other file's header with this file's segments: segment 0 fails.
    let mut d = s.clone();
    d[..HEADER_LEN].copy_from_slice(&other[..HEADER_LEN]);
    assert_eq!(fails_at(&d, &FK, AAD), Ok(0), "other header");
    // The preview of the same item (same key, same header even) does not open as the original.
    let h = Header::parse(&s).unwrap();
    let thumb = seal_bytes_with(&FK, "gleanash:thumb:item0001", h, &p);
    assert_eq!(fails_at(&thumb, &FK, AAD), Ok(0), "preview as original");
    let mut d = s.clone();
    d[HEADER_LEN + T..HEADER_LEN + 2 * T].copy_from_slice(seg_at(&thumb, 1));
    assert_eq!(fails_at(&d, &FK, AAD), Ok(1), "segment from the preview");
    // Another item id, another key.
    assert_eq!(fails_at(&s, &FK, "gleanash:original:item0002"), Ok(0));
    assert_eq!(fails_at(&s, &[8u8; 32], AAD), Ok(0));
    // Cut anywhere: never opens.
    for cut in 0..s.len() {
        let r = verify(&s[..cut], &FK, AAD);
        assert!(r.is_err(), "cut at {cut} opened");
    }
}

#[test]
fn random_ranges_match_the_reference() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for n in [0usize, 1, S - 3, S, 5 * S + 17] {
        let p = plain(n, 5);
        let s = seal(&p);
        let o = Opener::new(&s[..], &FK, AAD).unwrap();
        for _ in 0..400 {
            let off = rng.below(n as u64 + 1);
            let len = rng.below(3 * S as u64);
            match o.read_range(off, len) {
                Ok(b) => assert_eq!(b, &p[off as usize..(off + len).min(n as u64) as usize], "{n} {off} {len}"),
                Err(Error::Range) => assert!(off == n as u64 && len > 0 && n > 0),
                Err(e) => panic!("{e}"),
            }
        }
        assert!(matches!(o.read_range(n as u64 + 1, 1), Err(Error::Range)));
    }
}

#[test]
fn prefixes_verify_whole_segments_followed_by_a_byte() {
    let p = plain(5 * S + 300, 6);
    let s = seal(&p);
    let mut rng = Rng(77);
    for _ in 0..30 {
        let mut v = PrefixVerifier::new(&FK, AAD);
        let mut at = 0;
        while at < s.len() {
            let k = (1 + rng.below(3 * T as u64) as usize).min(s.len() - at);
            let d = v.feed(&s[at..at + k]).unwrap().unwrap();
            at += k;
            let j = if at > HEADER_LEN { (at - HEADER_LEN - 1) / T } else { 0 };
            assert_eq!(d, if j == 0 { 0 } else { (HEADER_LEN + j * T) as u64 }, "at {at}");
        }
        assert_eq!(v.finish().unwrap(), p.len() as u64);
    }
    // A damaged segment k is reported once the byte after it arrives, and
    // the durable prefix never covers it.
    for k in 0..6usize {
        let mut d = s.clone();
        let at = HEADER_LEN + k * T + 5;
        d[at] ^= 0x40;
        let mut v = PrefixVerifier::new(&FK, AAD);
        let mut best = 0;
        let mut err = None;
        for (n, b) in d.chunks(100).enumerate() {
            match v.feed(b) {
                Ok(x) => best = x.unwrap(),
                Err(e) => {
                    err = Some((n, e));
                    break;
                }
            }
        }
        assert!(best <= (HEADER_LEN + k * T) as u64);
        match err {
            Some((_, Error::Segment(i))) => assert_eq!(i, k as u64),
            None => assert!(matches!(v.finish(), Err(Error::Segment(i)) if i == k as u64), "final segment"),
            Some((_, e)) => panic!("{e}"),
        }
    }
    // A cut file: the prefix verifies, finishing it does not.
    let mut v = PrefixVerifier::new(&FK, AAD);
    v.feed(&s[..HEADER_LEN + 2 * T + 10]).unwrap();
    assert_eq!(v.durable(), Some((HEADER_LEN + 2 * T) as u64));
    assert!(v.finish().is_err());
    let mut v = PrefixVerifier::new(&FK, AAD);
    v.feed(&s[..HEADER_LEN + 3 * T]).unwrap();
    assert!(v.finish().is_err(), "cut at a boundary: the last segment is not final");
    assert_eq!(verify_prefix(&FK, AAD, &s[..HEADER_LEN + 3 * T + 1]).unwrap(), Some((HEADER_LEN + 3 * T) as u64));
    // A resumed part ending at a boundary: more follows, so its last segment is not final.
    let mut v = PrefixVerifier::new(&FK, AAD);
    assert_eq!(v.feed(&s[..HEADER_LEN + 2 * T]).unwrap(), Some((HEADER_LEN + T) as u64));
    assert_eq!(v.more_follows().unwrap(), Some((HEADER_LEN + 2 * T) as u64));
    v.feed(&s[HEADER_LEN + 2 * T..]).unwrap();
    assert_eq!(v.finish().unwrap(), p.len() as u64);
    let mut d = s.clone();
    d[HEADER_LEN + T + 3] ^= 1;
    let mut v = PrefixVerifier::new(&FK, AAD);
    v.feed(&d[..HEADER_LEN + 2 * T]).unwrap();
    assert!(matches!(v.more_follows(), Err(Error::Segment(1))));
}

#[test]
fn legacy_files_still_open_and_are_told_apart() {
    let p = plain(5000, 7);
    let old = legacy_seal(&FK, AAD, &p, *b"nonce-12byte");
    assert!(!is_segmented(&old));
    let o = Opener::new(&old[..], &FK, AAD).unwrap();
    assert!(o.is_legacy());
    assert_eq!(o.read_all().unwrap(), p);
    assert_eq!(o.read_range(100, 50).unwrap(), &p[100..150]);
    assert_eq!(verify(&old[..], &FK, AAD).unwrap(), 5000);
    assert!(matches!(verify(&old[..], &FK, "gleanash:thumb:item0001"), Err(Error::Legacy)));
    let mut v = PrefixVerifier::new(&FK, AAD);
    v.feed(&old).unwrap();
    assert_eq!(v.durable(), None, "no segment rule for legacy downloads");
    assert_eq!(v.finish().unwrap(), 5000);
    let mut d = old.clone();
    d[3000] ^= 1;
    assert!(verify(&d[..], &FK, AAD).is_err());
    // A legacy file whose random nonce starts with the magic and version
    // (2^-72) is read as segmented and fails: it is never misread.
    let mut nonce = [0u8; 12];
    nonce[..8].copy_from_slice(&MAGIC);
    nonce[8] = VERSION;
    nonce[9] = L;
    let clash = legacy_seal(&FK, AAD, &p, nonce);
    assert!(verify(&clash[..], &FK, AAD).is_err());
}

/// Another device's legacy file is taken only up to LEGACY_PEER_MAX;
/// one already held still opens above it.
#[test]
fn a_large_legacy_file_from_a_peer_is_refused() {
    let max = LEGACY_PEER_MAX as usize;
    let overhead = LEGACY_NONCE + TAG_LEN;
    let fits = legacy_seal(&FK, AAD, &plain(max - overhead, 11), *b"nonce-12byte");
    let over = legacy_seal(&FK, AAD, &plain(max - overhead + 1, 11), *b"nonce-12byte");
    assert!(!refused_from_peer(&fits).unwrap());
    assert!(refused_from_peer(&over).unwrap());
    let mut v = PrefixVerifier::new(&FK, AAD);
    for c in fits.chunks(64 << 10) {
        v.feed(c).unwrap();
    }
    assert_eq!(v.finish().unwrap(), (max - overhead) as u64);
    let mut v = PrefixVerifier::new(&FK, AAD);
    let refused = over.chunks(64 << 10).position(|c| v.feed(c).is_err());
    assert_eq!(refused, Some(over.chunks(64 << 10).count() - 1), "at the first byte past the limit");
    assert!(v.buf.capacity() == 0, "the buffer is let go");
    assert!(v.feed(b"more").is_err() && v.finish().is_err());
    assert_eq!(verify(&over, &FK, AAD).unwrap(), (max - overhead + 1) as u64, "a held file is still read");
    // A segmented file of any size is not this rule's business.
    let big = seal_bytes(&FK, AAD, &plain(max + 100, 12));
    assert!(!refused_from_peer(&big).unwrap());
}

#[test]
fn seal_reader_holds_two_segments_whatever_the_reads() {
    let p = plain(10 * S + 3, 8);
    let mut r = SealReader::with_header(&FK, AAD, Header::random(L), &p[..]).hashing();
    let mut out = Vec::new();
    let mut b = [0u8; 7];
    loop {
        let n = r.read(&mut b).unwrap();
        if n == 0 {
            break;
        }
        out.extend_from_slice(&b[..n]);
        assert!(r.out.capacity() <= 2 * T + 64 && r.next.capacity() <= 2 * T + 64);
    }
    assert!(r.finished());
    assert_eq!(r.sha256().unwrap().as_slice(), sha2::Sha256::digest(&p).as_slice());
    assert_eq!(open_bytes(&FK, AAD, &out).unwrap(), p);
}
