//! Tests of the WIC fallback (`src/wic.rs` and `backend::make_preview`): a TIFF
//! and an AVIF the `image` crate cannot read come out as previews of the
//! picture's own size, with its alpha and turned as its orientation says.

/// An uncompressed RGBA TIFF (8 bits a channel, unassociated alpha), made here
/// so the TIFF tests need neither ffmpeg nor files on disk.
fn tiff_rgba(w: u32, h: u32, rgba: &[u8], orientation: u16) -> Vec<u8> {
    assert_eq!(rgba.len(), (w * h * 4) as usize);
    let entries = 15u16;
    let ifd_start = 8usize;
    let extra_start = ifd_start + 2 + 12 * entries as usize + 4;
    let mut extra = Vec::new();
    let bps_off = (extra_start + extra.len()) as u32;
    for _ in 0..4 {
        extra.extend_from_slice(&8u16.to_le_bytes());
    }
    let res_off = (extra_start + extra.len()) as u32;
    extra.extend_from_slice(&72u32.to_le_bytes());
    extra.extend_from_slice(&1u32.to_le_bytes());
    let mut pix_off = extra_start + extra.len();
    if pix_off % 2 == 1 {
        extra.push(0);
        pix_off += 1;
    }
    extra.extend_from_slice(rgba);

    let mut out = Vec::new();
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&(ifd_start as u32).to_le_bytes());
    out.extend_from_slice(&entries.to_le_bytes());
    let mut entry = |tag: u16, typ: u16, count: u32, value: u32| {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    };
    entry(256, 4, 1, w); // ImageWidth
    entry(257, 4, 1, h); // ImageLength
    entry(258, 3, 4, bps_off); // BitsPerSample (4 x SHORT, off-IFD)
    entry(259, 3, 1, 1); // Compression: none
    entry(262, 3, 1, 2); // PhotometricInterpretation: RGB
    entry(273, 4, 1, pix_off as u32); // StripOffsets
    entry(274, 3, 1, u32::from(orientation)); // Orientation (inline SHORT)
    entry(277, 3, 1, 4); // SamplesPerPixel
    entry(278, 4, 1, h); // RowsPerStrip
    entry(279, 4, 1, w * h * 4); // StripByteCounts
    entry(282, 5, 1, res_off); // XResolution (RATIONAL, off-IFD)
    entry(283, 5, 1, res_off); // YResolution (RATIONAL, off-IFD)
    entry(284, 3, 1, 1); // PlanarConfiguration: chunky
    entry(296, 3, 1, 2); // ResolutionUnit: inch
    entry(338, 3, 1, 2); // ExtraSamples: unassociated alpha
    out.extend_from_slice(&0u32.to_le_bytes()); // no next IFD
    debug_assert_eq!(out.len(), extra_start);
    out.extend_from_slice(&extra);
    out
}

/// Left half opaque red, right half transparent blue, at `w` x `h`.
fn halves(w: u32, h: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let p = if x < w / 2 { [200, 30, 40, 255] } else { [10, 120, 220, 0] };
            rgba[i..i + 4].copy_from_slice(&p);
        }
    }
    rgba
}

const W: u32 = 1280;
const H: u32 = 960;

#[test]
fn the_image_crate_does_not_read_a_tiff() {
    // The reason the WIC fallback exists: the `image` crate alone gives up on a TIFF.
    let tiff = tiff_rgba(W, H, &halves(W, H), 1);
    let reader = image::ImageReader::new(std::io::Cursor::new(&tiff)).with_guessed_format().unwrap();
    assert!(reader.into_decoder().is_err(), "the image crate does not read TIFF");
}

#[test]
fn a_tiff_keeps_its_size_and_alpha() {
    let made = crate::backend::make_preview(&tiff_rgba(W, H, &halves(W, H), 1)).expect("WIC decodes a TIFF");
    let (bytes, mw, mh, ..) = made;
    assert_eq!((mw, mh), (W, H), "the original's size is recorded");
    let img = image::load_from_memory(&bytes).expect("the preview is a picture");
    assert!(img.color().has_alpha(), "a picture with alpha gets a PNG preview");
    let out = img.to_rgba8();
    assert_eq!(out.dimensions(), (640, 480), "the preview is 640 px on its longest side");
    let left = out.get_pixel(80, 240);
    let right = out.get_pixel(560, 240);
    assert_eq!(left[3], 255, "an opaque pixel stays opaque");
    assert_eq!(right[3], 0, "a transparent pixel stays transparent");
    assert!(left[0] > 150 && left[1] < 80 && left[2] < 80, "the opaque half is red: {left:?}");
}

#[test]
fn a_rotated_tiff_comes_out_upright() {
    // Orientation 6: turn 90 degrees clockwise (EXIF).
    let (bytes, mw, mh, ..) = crate::backend::make_preview(&tiff_rgba(W, H, &halves(W, H), 6)).expect("WIC decodes a TIFF");
    assert_eq!((mw, mh), (H, W), "turned, the size swaps");
    let out = image::load_from_memory(&bytes).expect("the preview is a picture").to_rgba8();
    assert_eq!(out.dimensions(), (480, 640), "the upright preview fits 640 px");
    assert_eq!(out.get_pixel(240, 80)[3], 255, "the opaque half turned to the top");
    assert_eq!(out.get_pixel(240, 560)[3], 0, "the transparent half turned to the bottom");
}

/// A file made with ffmpeg from a lavfi `filter`, or `None` when ffmpeg is not
/// on PATH or cannot write it.
fn made_ffmpeg(name: &str, ext: &str, filter: &str, args: &[&str]) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("gl431-{}-{}", std::process::id(), name));
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{name}.{ext}"));
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", filter, "-frames:v", "1"])
        .args(args)
        .arg(&path)
        .status();
    let bytes = match made {
        Ok(s) if s.success() => std::fs::read(&path).ok(),
        _ => None,
    };
    let _ = std::fs::remove_dir_all(&dir);
    bytes
}

#[test]
fn an_ico_keeps_its_size_and_alpha() {
    let filter = "testsrc2=s=64x48,format=rgba,geq=r='200':g='30':b='40':a='if(lt(X,32),255,0)'";
    let Some(bytes) = made_ffmpeg("ico", "ico", filter, &["-c:v", "png", "-pix_fmt", "rgba"]) else {
        eprintln!("skipped: ffmpeg cannot make an ICO");
        return;
    };
    let Some((thumb, w, h, ..)) = crate::backend::make_preview(&bytes) else {
        eprintln!("skipped: this PC has no WIC decoder for ICO");
        return;
    };
    assert_eq!((w, h), (64, 48), "the original's size is recorded");
    let img = image::load_from_memory(&thumb).expect("the preview is a picture");
    assert!(img.color().has_alpha(), "the ICO's alpha is kept");
    let out = img.to_rgba8();
    let mid = out.height() / 2;
    assert_eq!(out.get_pixel(80, mid)[3], 255, "opaque half stays opaque");
    assert_eq!(out.get_pixel(out.width() - 80, mid)[3], 0, "transparent half stays transparent");
    let opaque = out.get_pixel(80, mid);
    assert!(opaque[0] > 150 && opaque[1] < 80 && opaque[2] < 80, "the opaque half is red: {opaque:?}");
}

#[test]
fn an_avif_gets_a_preview_of_its_size() {
    let Some(bytes) = made_ffmpeg("avif", "avif", "testsrc2=s=1200x800", &["-c:v", "libaom-av1", "-still-picture", "1"]) else {
        eprintln!("skipped: ffmpeg cannot make an AVIF");
        return;
    };
    let Some((thumb, w, h, ..)) = crate::backend::make_preview(&bytes) else {
        eprintln!("skipped: this PC has no WIC decoder for AVIF (AV1 Video Extension)");
        return;
    };
    assert_eq!((w, h), (1200, 800), "the original's size is recorded");
    let img = image::load_from_memory(&thumb).expect("the preview is a picture");
    assert_eq!(img.width(), 640, "the preview fits 640 px");
    assert!((426..=427).contains(&img.height()), "with its aspect ratio: {}x{}", img.width(), img.height());
    let luma = img.to_luma8();
    let (mn, mx) = luma.pixels().fold((255u8, 0u8), |(mn, mx), p| (mn.min(p[0]), mx.max(p[0])));
    assert!(mx - mn > 80, "the test pattern has dark and bright parts: {mn}..{mx}");
}

#[test]
fn what_is_not_a_picture_gives_none() {
    assert!(crate::backend::make_preview(&[7u8; 5000]).is_none());
    assert!(crate::backend::make_preview(b"").is_none());
}
