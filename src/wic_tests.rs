//! Tests of the system decoder (`src/wic.rs` and `backend::make_preview`): WIC on
//! Windows, ImageIO on macOS. A TIFF and an AVIF the `image` crate cannot read come
//! out as previews of the picture's own size, with its alpha and turned as its
//! orientation says.

/// An uncompressed TIFF, RGB or RGBA by the length of `px` (8 bits a channel, unassociated
/// alpha), made here so the TIFF tests need neither ffmpeg nor files on disk.
fn tiff(w: u32, h: u32, px: &[u8], orientation: u16) -> Vec<u8> {
    let samples = px.len() as u32 / (w * h);
    assert!((samples == 3 || samples == 4) && px.len() as u32 == w * h * samples);
    let entries = if samples == 4 { 15u16 } else { 14 };
    let ifd_start = 8usize;
    let extra_start = ifd_start + 2 + 12 * entries as usize + 4;
    let mut extra = Vec::new();
    let bps_off = (extra_start + extra.len()) as u32;
    for _ in 0..samples {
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
    extra.extend_from_slice(px);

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
    entry(258, 3, samples, bps_off); // BitsPerSample (SHORT each, off-IFD)
    entry(259, 3, 1, 1); // Compression: none
    entry(262, 3, 1, 2); // PhotometricInterpretation: RGB
    entry(273, 4, 1, pix_off as u32); // StripOffsets
    entry(274, 3, 1, u32::from(orientation)); // Orientation (inline SHORT)
    entry(277, 3, 1, samples); // SamplesPerPixel
    entry(278, 4, 1, h); // RowsPerStrip
    entry(279, 4, 1, w * h * samples); // StripByteCounts
    entry(282, 5, 1, res_off); // XResolution (RATIONAL, off-IFD)
    entry(283, 5, 1, res_off); // YResolution (RATIONAL, off-IFD)
    entry(284, 3, 1, 1); // PlanarConfiguration: chunky
    entry(296, 3, 1, 2); // ResolutionUnit: inch
    if samples == 4 {
        entry(338, 3, 1, 2); // ExtraSamples: unassociated alpha
    }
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

/// The same halves without an alpha channel.
fn opaque_halves(w: u32, h: u32) -> Vec<u8> {
    halves(w, h).chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect()
}

const W: u32 = 1280;
const H: u32 = 960;

/// (In the Mac build another crate turns the `image` crate's TIFF reader on, so it is not asked here.)
#[cfg(windows)]
#[test]
fn the_image_crate_does_not_read_a_tiff() {
    // The reason the fallback exists: the `image` crate alone gives up on a TIFF.
    let tiff = tiff(W, H, &halves(W, H), 1);
    let reader = image::ImageReader::new(std::io::Cursor::new(&tiff)).with_guessed_format().unwrap();
    assert!(reader.into_decoder().is_err(), "the image crate does not read TIFF");
}

#[test]
fn a_tiff_keeps_its_size_and_alpha() {
    let made = crate::backend::make_preview(&tiff(W, H, &halves(W, H), 1)).expect("the system decodes a TIFF");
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
    let (bytes, mw, mh, ..) = crate::backend::make_preview(&tiff(W, H, &halves(W, H), 6)).expect("the system decodes a TIFF");
    assert_eq!((mw, mh), (H, W), "turned, the size swaps");
    let out = image::load_from_memory(&bytes).expect("the preview is a picture").to_rgba8();
    assert_eq!(out.dimensions(), (480, 640), "the upright preview fits 640 px");
    assert_eq!(out.get_pixel(240, 80)[3], 255, "the opaque half turned to the top");
    assert_eq!(out.get_pixel(240, 560)[3], 0, "the transparent half turned to the bottom");
}

/// The systems hand over RGBA whatever the file holds: a picture without alpha still gets the small JPEG
/// preview, not a PNG.
#[test]
fn an_opaque_tiff_gets_a_jpeg_preview() {
    let (bytes, mw, mh, ..) = crate::backend::make_preview(&tiff(W, H, &opaque_halves(W, H), 1)).expect("the system decodes a TIFF");
    assert_eq!((mw, mh), (W, H));
    assert_eq!(image::guess_format(&bytes).ok(), Some(image::ImageFormat::Jpeg), "no alpha, no PNG");
    let out = image::load_from_memory(&bytes).expect("the preview is a picture").to_rgb8();
    let right = out.get_pixel(560, 240);
    assert!(right[0] < 40 && right[2] > 190, "the right half is blue: {right:?}");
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
        eprintln!("skipped: this computer has no decoder for ICO");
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
        eprintln!("skipped: this computer has no decoder for AVIF (on Windows the AV1 Video Extension)");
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

/// ImageIO's own formats, and what it must leave to the page.
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use image::GenericImageView;

    const RED: [u8; 3] = [200, 30, 40];
    const BLUE: [u8; 3] = [10, 120, 220];

    /// `tiff` written again by the system's `sips`, or `None` when it cannot (a format this macOS only reads).
    fn made_sips(name: &str, tiff: &[u8], args: &[&str]) -> Option<Vec<u8>> {
        let dir = std::env::temp_dir().join(format!("gl-imageio-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let (from, to) = (dir.join("in.tiff"), dir.join("out"));
        std::fs::write(&from, tiff).ok()?;
        let ran = std::process::Command::new("/usr/bin/sips").args(args).arg(&from).arg("--out").arg(&to).output();
        let bytes = ran.ok().filter(|o| o.status.success()).and_then(|_| std::fs::read(&to).ok());
        let _ = std::fs::remove_dir_all(&dir);
        bytes
    }

    fn near(p: image::Rgba<u8>, want: [u8; 3], by: i16) -> bool {
        (0..3).all(|i| (i16::from(p[i]) - i16::from(want[i])).abs() <= by)
    }

    /// A phone's photo held upright: the pixels lie on their side and the file says how to turn them (HEIF's `irot`).
    #[test]
    fn heic_and_avif_come_out_upright_with_a_jpeg_preview() {
        for format in ["heic", "avif"] {
            let Some(mut bytes) = made_sips(format, &tiff(1200, 800, &opaque_halves(1200, 800), 6), &["-s", "format", format]) else {
                eprintln!("skipped: sips cannot write {format} here");
                continue;
            };
            // The turn, in quarters counterclockwise: sips writes it into a HEIC and leaves it 0 in an AVIF.
            let irot = bytes.windows(4).position(|b| b == b"irot").unwrap_or_else(|| panic!("{format}: the file says how it is turned")) + 4;
            bytes[irot] = 3;
            let (thumb, w, h, ..) = crate::backend::make_preview(&bytes).unwrap_or_else(|| panic!("ImageIO decodes {format}"));
            assert_eq!((w, h), (800, 1200), "{format}: the size the picture is shown at");
            assert_eq!(image::guess_format(&thumb).ok(), Some(image::ImageFormat::Jpeg), "{format}: opaque");
            let img = image::load_from_memory(&thumb).unwrap();
            assert_eq!(img.height(), 640, "{format}");
            let (top, bottom) = (img.get_pixel(img.width() / 2, 80), img.get_pixel(img.width() / 2, 560));
            assert!(near(top, RED, 12) && near(bottom, BLUE, 12), "{format}: the left half turned to the top: {top:?} {bottom:?}");
        }
    }

    /// A phone's photo is in Display P3; its preview names no colour space, so its pixels must be sRGB.
    #[test]
    fn a_wide_gamut_photo_keeps_its_colours() {
        let args = ["-s", "format", "heic", "--matchTo", "/System/Library/ColorSync/Profiles/Display P3.icc"];
        let Some(bytes) = made_sips("p3", &tiff(640, 480, &opaque_halves(640, 480), 1), &args) else {
            eprintln!("skipped: sips cannot write a HEIC here");
            return;
        };
        let img = super::super::decode(&bytes).expect("ImageIO decodes a HEIC");
        let (left, right) = (img.get_pixel(100, 240), img.get_pixel(540, 240));
        // (The same red in Display P3's own numbers is about 184, 44, 45.)
        assert!(near(left, RED, 6) && near(right, BLUE, 6), "in sRGB: {left:?} {right:?}");
    }

    /// 24x16, the left half red, the right half blue (`cjxl -d 0`).
    const JXL: [u8; 54] = [
        0xff, 0x0a, 0x03, 0x41, 0x40, 0x71, 0x21, 0x08, 0x00, 0x01, 0x00, 0xa4, 0x00, 0x4b, 0x18, 0x8b, 0x15, 0x00, 0xd4, 0xc8, 0x8c, 0x31, 0x33, 0x23, 0x83, 0x08, 0x40,
        0x70, 0x41, 0x37, 0x73, 0x81, 0x10, 0x00, 0x02, 0x05, 0x02, 0x00, 0x04, 0x89, 0x89, 0x4f, 0x90, 0x88, 0x08, 0x17, 0x18, 0x70, 0x48, 0x29, 0x0e, 0x20, 0xd9, 0x00,
    ];

    #[test]
    fn a_jxl_is_decoded() {
        let Some(img) = super::super::decode(&JXL) else {
            eprintln!("skipped: this macOS has no decoder for JXL (it came with macOS 14)");
            return;
        };
        assert_eq!(img.dimensions(), (24, 16));
        assert!(near(img.get_pixel(4, 8), RED, 2) && near(img.get_pixel(20, 8), BLUE, 2), "{:?} {:?}", img.get_pixel(4, 8), img.get_pixel(20, 8));
    }

    /// An icon file holding `sides` squares of one colour each, in that order, as PNGs.
    fn ico(sides: &[(u32, [u8; 4])]) -> Vec<u8> {
        let pngs: Vec<Vec<u8>> = sides
            .iter()
            .map(|(s, c)| {
                let mut out = Vec::new();
                let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(*s, *s, image::Rgba(*c)));
                img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
                out
            })
            .collect();
        let mut out = vec![0, 0, 1, 0];
        out.extend_from_slice(&(sides.len() as u16).to_le_bytes());
        let mut at = 6 + 16 * sides.len() as u32;
        for ((s, _), png) in sides.iter().zip(&pngs) {
            out.extend_from_slice(&[*s as u8, *s as u8, 0, 0, 1, 0, 32, 0]); // (a side of 256 is written as 0)
            out.extend_from_slice(&(png.len() as u32).to_le_bytes());
            out.extend_from_slice(&at.to_le_bytes());
            at += png.len() as u32;
        }
        pngs.iter().for_each(|p| out.extend_from_slice(p));
        out
    }

    #[test]
    fn an_icon_gives_its_largest_picture() {
        let bytes = ico(&[(16, [255, 0, 0, 255]), (256, [0, 200, 0, 128]), (32, [0, 0, 255, 255])]);
        let img = super::super::decode(&bytes).expect("ImageIO decodes an ICO");
        assert_eq!(img.dimensions(), (256, 256));
        let p = img.get_pixel(128, 128);
        assert!(p[1] >= 198 && p[0] <= 2 && p[2] <= 2 && (127..=129).contains(&p[3]), "its colour is not darkened by its alpha: {p:?}");
    }

    /// ImageIO reads both, but the page makes their previews (a PDF here would come out at 72 dpi with no paper).
    #[test]
    fn a_pdf_and_an_svg_are_left_to_the_page() {
        let pdf = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 300]/Contents 4 0 R>>endobj\n4 0 obj<</Length 21>>stream\n1 0 0 rg 0 0 99 99 re f\nendstream endobj\ntrailer<</Root 1 0 R>>\n";
        let svg = br##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="#c81e28"/></svg>"##;
        assert!(super::super::decode(pdf).is_none() && crate::backend::make_preview(pdf).is_none());
        assert!(super::super::decode(svg).is_none() && crate::backend::make_preview(svg).is_none());
    }

    /// A file cut off, and one whose pixels are junk, end in `None` or a picture of the size it says: no panic, no hang.
    #[test]
    fn a_damaged_file_does_no_harm() {
        let whole = made_sips("cut", &tiff(640, 480, &opaque_halves(640, 480), 1), &["-s", "format", "heic"]).unwrap_or_else(|| JXL.to_vec());
        for n in [12, 40, whole.len() / 4, whole.len() / 2, whole.len() - 1] {
            if let Some(img) = super::super::decode(&whole[..n]) {
                assert!(img.width() <= 640 && img.height() <= 480, "{n} bytes: {:?}", img.dimensions());
            }
        }
        let mut junk = whole.clone();
        let from = junk.len() / 2;
        junk[from..].iter_mut().for_each(|b| *b = b.wrapping_mul(31).wrapping_add(7));
        let _ = super::super::decode(&junk);
        // The thread that decodes is still there.
        assert!(super::super::decode(&tiff(64, 48, &halves(64, 48), 1)).is_some());
    }
}
