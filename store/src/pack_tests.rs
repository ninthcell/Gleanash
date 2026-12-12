//! Preview pack after a power failure: whatever is left on disk, a preview is
//! either returned exactly as written or not at all, and new previews still
//! work (carried over from the server's `thumbs_tests.rs`).

use super::*;

fn preview(n: u8) -> Vec<u8> {
    let mut v = vec![0xA5, n];
    v.extend((0..30 + n).map(|i| i.wrapping_mul(7) ^ n));
    v
}

fn check_dir(d: &Path, written: &[(String, Vec<u8>)], what: &str) {
    let t = Pack::open(d, |_| true).unwrap();
    for (id, bytes) in written {
        if let Some(got) = t.get(id) {
            assert_eq!(&got, bytes, "{what}: preview {id} came back different");
        }
    }
    // A new preview after the restart works and survives another restart.
    let b = preview(200);
    t.put("new", &b, SEALED).unwrap();
    drop(t);
    let t2 = Pack::open(d, |_| true).unwrap();
    assert_eq!(t2.get("new"), Some(b), "{what}: a preview added after the restart was lost");
}

#[test]
fn power_cut_anywhere_in_the_pack_or_index() {
    let src = crate::tests::tmp("pack-src");
    let t = Pack::open(&src, |_| true).unwrap();
    let mut written = Vec::new();
    for n in 0..12u8 {
        let b = preview(n);
        let id = format!("p{n:02}");
        t.put(&id, &b, SEALED).unwrap();
        written.push((id, b));
    }
    t.remove("p03");
    drop(t);
    let pack = std::fs::read(src.join("thumbs.pack")).unwrap();
    let idx = std::fs::read(src.join("thumbs.idx")).unwrap();
    let d = crate::tests::tmp("pack-cut");
    let write = |p: &[u8], i: &[u8]| {
        let _ = std::fs::remove_file(d.join("thumbs.idx.tmp"));
        std::fs::write(d.join("thumbs.pack"), p).unwrap();
        std::fs::write(d.join("thumbs.idx"), i).unwrap();
    };
    for cut in 0..=idx.len() {
        write(&pack, &idx[..cut]);
        check_dir(&d, &written, &format!("index cut at byte {cut}"));
    }
    for cut in 0..=pack.len() {
        write(&pack[..cut], &idx);
        check_dir(&d, &written, &format!("pack cut at byte {cut}"));
    }
    // The file grew but the data never arrived (zeros): treated as missing.
    let mut zeroed = pack.clone();
    let n = zeroed.len();
    for b in &mut zeroed[n - 30..] {
        *b = 0;
    }
    write(&zeroed, &idx);
    check_dir(&d, &written, "zeros at the end of the pack");
    // A removal survives a restart.
    write(&pack, &idx);
    assert!(Pack::open(&d, |_| true).unwrap().get("p03").is_none());
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&d);
}

/// An index line whose offset and length overflow is skipped.
#[test]
fn an_index_line_that_overflows_is_skipped() {
    let d = crate::tests::tmp("pack-overflow");
    let t = Pack::open(&d, |_| true).unwrap();
    let b = preview(1);
    t.put("good", &b, SEALED).unwrap();
    drop(t);
    let mut idx = std::fs::OpenOptions::new().append(true).open(d.join("thumbs.idx")).unwrap();
    std::io::Write::write_all(&mut idx, format!("evil {} 100 3 0\n", u64::MAX - 10).as_bytes()).unwrap();
    drop(idx);
    let t = Pack::open(&d, |_| true).unwrap();
    assert_eq!(t.get("evil"), None);
    assert_eq!(t.get("good"), Some(b));
}
