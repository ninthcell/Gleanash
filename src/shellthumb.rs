//! A video's preview from the thumbnail the operating system already makes
//! for it.
//!
//! Why: a video's frame can only be taken where a decoder is. The web UI has
//! one (the page's `<video>`), but it works only while the window exists and
//! costs the GPU process several hundred MB for a while. Windows has its own
//! thumbnail providers (Media Foundation and what the PC has installed) and a
//! cache of what Explorer showed; asking the shell for a file's thumbnail
//! gives its frame without a decoder of our own and without a window.
//!
//! How: `IShellItemImageFactory::GetImage(640, THUMBNAILONLY)` on the file the
//! person added (so it works only with a path: drops, the add dialog, folder
//! and Eagle imports). First `INCACHEONLY` (an answer from Windows' cache, or
//! an immediate no), then a real extraction. One request at a time, on one
//! thread of our own that has its own COM apartment (the shell makes one at a
//! time anyway, and four at once failed 2% of files in measurements), with a
//! time limit so a hung provider never holds an import. The caller falls back
//! to the page's lazy frame (`web/js/5h-video.js`) when this returns `None`.
//! Measured: 0.3 s a video when Windows has to make it, 20 ms when it has it,
//! +29 MB in `dllhost`.
//!
//! macOS and iOS do the same job with `AVAssetImageGenerator`: an `AVURLAsset`
//! of the file, `generateCGImageAsynchronouslyForTime` (the synchronous `copyCGImageAtTime` is deprecated
//! since macOS 15) asking for the frame at one second (the start when that fails; with the default tolerance the
//! generator may give a nearby frame it can decode cheaply), 640 px on the longest side,
//! `appliesPreferredTrackTransform` so a phone video held upright comes out upright. The `CGImage` is drawn
//! into an sRGB bitmap and handed over as the same opaque RGB picture. One request at a time, with the same
//! time limit. It decodes with the system's codecs, so what it makes differs from what the page can play
//! (Mac column).
//!
//! Elsewhere `video_frame` is `None`.

use image::DynamicImage;
use std::path::Path;

/// The longest side asked of the shell (the preview size).
#[cfg(windows)]
const ASK: i32 = 640;
#[cfg(any(target_os = "macos", target_os = "ios"))]
const ASK: f64 = 640.0;

/// Is `path` a file whose frame the shell may be asked for (by extension)?
pub fn is_video(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| gleanash_shared::mime_for_ext(&e.to_ascii_lowercase()).starts_with("video/"))
}

/// The shell's thumbnail of the video at `path`, or `None` (not Windows, macOS or iOS, no provider for
/// this file, a damaged file, too slow).
pub fn video_frame(path: &Path) -> Option<DynamicImage> {
    imp::video_frame(path)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
mod imp {
    use super::*;
    pub fn video_frame(_: &Path) -> Option<DynamicImage> {
        None
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod imp {
    use super::*;
    use block2::RcBlock;
    use objc2::AnyThread;
    use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
    use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_media::{CMTime, CMTimeFlags};
    use objc2_foundation::{NSError, NSString, NSURL};
    use std::ptr::NonNull;
    use std::sync::mpsc::channel;
    use std::sync::Mutex;
    use std::time::Duration;

    /// How long a caller waits for one frame before it gives up on it.
    const LIMIT: Duration = Duration::from_secs(20);

    /// One request at a time, as on Windows.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    pub fn video_frame(path: &Path) -> Option<DynamicImage> {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        // The frame a second in (the first one is often black); the start when the video is shorter.
        extract(path, 1.0).or_else(|| extract(path, 0.0))
    }

    fn extract(path: &Path, seconds: f64) -> Option<DynamicImage> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
        // SAFETY: plain Objective-C calls on objects made here; the handler only sends a value over a channel.
        unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
            let generator = AVAssetImageGenerator::initWithAsset(AVAssetImageGenerator::alloc(), &asset);
            generator.setAppliesPreferredTrackTransform(true);
            generator.setMaximumSize(CGSize { width: ASK, height: ASK });
            let (tx, rx) = channel::<Option<DynamicImage>>();
            let handler = RcBlock::new(move |image: *mut CGImage, _actual: CMTime, _error: *mut NSError| {
                // The image lives only for this call: it is turned into pixels here.
                let img = NonNull::new(image).and_then(|p| to_rgb(p.as_ref()));
                let _ = tx.send(img);
            });
            let time = CMTime { value: (seconds * 600.0) as i64, timescale: 600, flags: CMTimeFlags::Valid, epoch: 0 };
            generator.generateCGImageAsynchronouslyForTime_completionHandler(time, &handler);
            let got = rx.recv_timeout(LIMIT).ok().flatten();
            if got.is_none() {
                generator.cancelAllCGImageGeneration();
            }
            got
        }
    }

    /// The picture as opaque RGB (a video's frame has no transparency), in sRGB.
    fn to_rgb(img: &CGImage) -> Option<DynamicImage> {
        let (w, h) = (CGImage::width(Some(img)), CGImage::height(Some(img)));
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            return None;
        }
        let mut data = vec![0u8; w * h * 4];
        let space = CGColorSpace::new_device_rgb()?;
        // SAFETY: `data` outlives the context (it is dropped before `data` is read) and holds `w * h * 4` bytes.
        let ctx = unsafe { CGBitmapContextCreate(data.as_mut_ptr().cast(), w, h, 8, w * 4, Some(&space), CGImageAlphaInfo::NoneSkipLast.0) }?;
        CGContext::draw_image(Some(&ctx), CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: w as f64, height: h as f64 } }, Some(img));
        drop(ctx);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for p in data.chunks_exact(4) {
            rgb.extend_from_slice(&p[..3]);
        }
        image::RgbImage::from_raw(w as u32, h as u32, rgb).map(DynamicImage::ImageRgb8)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::path::PathBuf;
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIBSECTION, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_INCACHEONLY, SIIGBF_THUMBNAILONLY};

    /// How long a caller waits for one frame before it gives up on it (a provider that hangs).
    const LIMIT: Duration = Duration::from_secs(20);

    type Req = (PathBuf, Sender<Option<DynamicImage>>);

    fn worker() -> &'static Mutex<Sender<Req>> {
        static W: OnceLock<Mutex<Sender<Req>>> = OnceLock::new();
        W.get_or_init(|| {
            let (tx, rx) = channel::<Req>();
            std::thread::Builder::new()
                .name("gl-shellthumb".into())
                .spawn(move || {
                    // SAFETY: plain COM initialisation of this thread, once.
                    unsafe {
                        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                    }
                    for (path, reply) in rx {
                        let _ = reply.send(extract(&path));
                    }
                })
                .expect("the thumbnail thread");
            Mutex::new(tx)
        })
    }

    pub fn video_frame(path: &Path) -> Option<DynamicImage> {
        let (tx, rx) = channel();
        worker().lock().ok()?.send((path.to_path_buf(), tx)).ok()?;
        rx.recv_timeout(LIMIT).ok().flatten()
    }

    fn extract(path: &Path) -> Option<DynamicImage> {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` ends in a zero; every bitmap the shell hands over is freed below.
        unsafe {
            let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
            let size = SIZE { cx: ASK, cy: ASK };
            let base = SIIGBF_THUMBNAILONLY.0 | SIIGBF_BIGGERSIZEOK.0;
            // Windows' own cache first: an answer at once or an immediate no (about 2 ms).
            let hbmp = factory.GetImage(size, SIIGBF(base | SIIGBF_INCACHEONLY.0)).or_else(|_| factory.GetImage(size, SIIGBF(base))).ok()?;
            let img = hbitmap_to_image(hbmp);
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            img
        }
    }

    /// The 32-bit bitmap as an opaque RGB picture (a video's frame has no transparency; the shell's
    /// alpha is not trusted: some providers leave it 0).
    ///
    /// # Safety
    /// `hbmp` must be a valid bitmap handle.
    unsafe fn hbitmap_to_image(hbmp: HBITMAP) -> Option<DynamicImage> {
        let mut ds = DIBSECTION::default();
        let n = GetObjectW(HGDIOBJ(hbmp.0), std::mem::size_of::<DIBSECTION>() as i32, Some(&mut ds as *mut _ as *mut _));
        if (n as usize) < std::mem::size_of::<BITMAP>() || ds.dsBm.bmBitsPixel != 32 {
            return None;
        }
        let (w, h) = (ds.dsBm.bmWidth as u32, ds.dsBm.bmHeight.unsigned_abs());
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            return None;
        }
        // Rows top-down whatever order the bitmap keeps them in.
        let mut data = vec![0u8; (w * h * 4) as usize];
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let dc = GetDC(None);
        let lines = GetDIBits(dc, hbmp, 0, h, Some(data.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines as u32 != h {
            return None;
        }
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for p in data.chunks_exact(4) {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        image::RgbImage::from_raw(w, h, rgb).map(DynamicImage::ImageRgb8)
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;

    fn clip(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata").join(name)
    }

    /// A 2 s H.264 clip of 320×180 (made with ffmpeg testsrc2) gives a frame of its own size
    /// (the generator never scales up), and not a blank one.
    #[test]
    fn a_small_h264_mp4_gives_its_frame() {
        let img = video_frame(&clip("h264_320x180.mp4")).expect("AVAssetImageGenerator made a frame");
        assert_eq!((img.width(), img.height()), (320, 180));
        let rgb = img.to_rgb8();
        let (mn, mx) = rgb.pixels().fold((255u8, 0u8), |(mn, mx), p| (mn.min(p[0]).min(p[1]).min(p[2]), mx.max(p[0]).max(p[1]).max(p[2])));
        assert!(mx - mn > 100, "the test pattern has dark and bright parts: {mn}..{mx}");
    }

    /// The same clip with a 90° display matrix (a phone held upright) comes out upright.
    #[test]
    fn a_rotated_video_comes_out_upright() {
        let img = video_frame(&clip("rotated_320x180.mp4")).expect("a frame");
        assert_eq!((img.width(), img.height()), (180, 320));
    }

    /// What is not a video the system can read gives `None` (no panic, no hang): junk, an empty file, a missing file.
    #[test]
    fn what_cannot_be_read_gives_none() {
        let dir = std::env::temp_dir().join(format!("gl347-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let junk = dir.join("junk.mp4");
        std::fs::write(&junk, vec![7u8; 5000]).unwrap();
        let empty = dir.join("empty.mov");
        std::fs::write(&empty, b"").unwrap();
        assert!(video_frame(&junk).is_none());
        assert!(video_frame(&empty).is_none());
        assert!(video_frame(&dir.join("missing.mp4")).is_none());
        assert!(!is_video(Path::new("a.png")) && is_video(Path::new("a.MOV")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Not a check: `GL347_ZOO=<dir of clips> cargo test -p gleanash --lib zoo_thumbnails -- --ignored --nocapture`
    /// prints, for every file of the folder, whether the system makes a thumbnail of it.
    #[test]
    #[ignore]
    fn zoo_thumbnails() {
        let Ok(dir) = std::env::var("GL347_ZOO") else { return };
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| is_video(p)).collect();
        files.sort();
        for f in files {
            let t = std::time::Instant::now();
            let r = video_frame(&f);
            let (w, h) = r.as_ref().map_or((0, 0), |i| (i.width(), i.height()));
            let mean = r.as_ref().map_or(0.0, |i| {
                let b = i.to_luma8();
                b.pixels().map(|p| p[0] as f64).sum::<f64>() / b.pixels().len() as f64
            });
            println!("ZOO {} {} {}x{} luma={:.0} {} ms", f.file_name().unwrap().to_string_lossy(), if r.is_some() { "thumb" } else { "none" }, w, h, mean, t.elapsed().as_millis());
        }
    }
}
