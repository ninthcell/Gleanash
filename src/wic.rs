//! A picture decoded by the system's own codecs, Windows Imaging Component
//! (WIC) on Windows and ImageIO on macOS and iOS: the fallback for formats the `image`
//! crate does not read (TIFF, AVIF, HEIC/HEIF, JXL, ICO).
//!
//! Why: the web UI can make a preview of some of those from the original in
//! the page (`web/js/5h-video.js`), but only where the webview decodes them and
//! only once a card is on screen (WebView2: AVIF and ICO, not TIFF, HEIC or
//! JXL). WIC reads whatever codecs the PC has installed: TIFF and ICO come with
//! Windows, AVIF needs the AV1 Video Extension, HEIC/HEIF the HEIF Image
//! Extensions, JXL whatever the Windows version or the store provides. ImageIO
//! has its codecs with the system (AVIF since macOS 13, JXL since macOS 14).
//! Without a codec the call gives `None` and the page's fallback still runs.
//!
//! How, on Windows: the bytes go into an in-memory stream (`IWICStream::InitializeFromMemory`),
//! the first frame is decoded (`IWICBitmapDecoder::GetFrame(0)`), its
//! orientation (EXIF / `System.Photo.Orientation`) is read, and the frame is
//! converted to straight 32-bit RGBA (`IWICFormatConverter`) and copied out
//! whole. The original's size and alpha are kept; the picture is turned
//! upright here, as `backend::upright` does for the `image` crate. One request
//! at a time, on a thread of its own with COM initialised (as `shellthumb`),
//! with a time limit so a codec that hangs never holds an import. Nothing is
//! ever scaled here: `backend::preview_of` makes the 640 px preview.
//!
//! How, on macOS and iOS: the same with a `CGImageSource` of the bytes. Its main picture
//! (of an ICO the largest) is drawn into an sRGB bitmap, so a photo in Display P3
//! keeps its colours in a preview that names no colour space, and turned by the
//! source's orientation. ImageIO also reads PDF and SVG, whose previews are the page's
//! work (`web/js/4e-pdf.js`, `svgPreviewFrom`), and many formats nobody asked for:
//! only the listed types are decoded (`imp::TYPES`).
//!
//! Elsewhere `decode` is `None`.

use image::DynamicImage;

/// The picture in `bytes` decoded by the system and turned as its orientation says, with an
/// alpha channel only when some of it is transparent; or `None` (no such system, no codec for
/// the format, a damaged file, too slow).
pub fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    imp::decode(bytes).map(without_idle_alpha)
}

/// Both systems hand over RGBA whatever the file holds. A picture that is opaque everywhere loses
/// the channel here: `backend::preview_of` makes a JPEG of it, and a PNG (several times the size for a
/// photo) only of one that needs its alpha.
fn without_idle_alpha(img: DynamicImage) -> DynamicImage {
    match img {
        DynamicImage::ImageRgba8(p) if p.pixels().all(|p| p[3] == 255) => DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(p).into_rgb8()),
        img => img,
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
mod imp {
    use super::*;
    pub fn decode(_: &[u8]) -> Option<DynamicImage> {
        None
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod imp {
    use super::*;
    use objc2::rc::autoreleasepool;
    use objc2_core_foundation::{CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{kCGColorSpaceSRGB, CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo};
    use objc2_image_io::{kCGImagePropertyOrientation, CGImageSource};
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    /// How long a caller waits for one picture before it gives up on it (as on Windows).
    const LIMIT: Duration = Duration::from_secs(20);
    /// The longest side accepted (the same bound as on Windows).
    const MAX_SIDE: usize = 16384;

    const ICO: &str = "com.microsoft.ico";

    /// What is decoded, by the type ImageIO finds in the bytes (never by a file name): the formats this fallback is for,
    /// and the `image` crate's own, for a file of theirs it gives up on.
    pub const TYPES: [&str; 14] = [
        "public.tiff",
        "public.heic",
        "public.heics",
        "public.heif",
        "public.avci",
        "public.avif",
        "public.avis",
        "public.jpeg-xl",
        ICO,
        "public.jpeg",
        "public.png",
        "com.compuserve.gif",
        "org.webmproject.webp",
        "com.microsoft.bmp",
    ];

    type Req = (Vec<u8>, Sender<Option<DynamicImage>>);

    /// One worker thread, one request at a time.
    fn worker() -> &'static Mutex<Sender<Req>> {
        static W: OnceLock<Mutex<Sender<Req>>> = OnceLock::new();
        W.get_or_init(|| {
            let (tx, rx) = channel::<Req>();
            std::thread::Builder::new()
                .name("gl-imageio".into())
                .spawn(move || {
                    for (bytes, reply) in rx {
                        // What ImageIO autoreleases goes with each picture, not with the thread.
                        let _ = reply.send(autoreleasepool(|_| decode_imageio(bytes)));
                    }
                })
                .expect("the ImageIO thread");
            Mutex::new(tx)
        })
    }

    pub fn decode(bytes: &[u8]) -> Option<DynamicImage> {
        if bytes.is_empty() {
            return None;
        }
        let (tx, rx) = channel();
        worker().lock().ok()?.send((bytes.to_vec(), tx)).ok()?;
        rx.recv_timeout(LIMIT).ok().flatten()
    }

    fn decode_imageio(bytes: Vec<u8>) -> Option<DynamicImage> {
        let data = CFData::from_bytes(&bytes);
        drop(bytes);
        // SAFETY: plain ImageIO calls on objects made here; no options are passed.
        let (source, kind) = unsafe {
            let source = CGImageSource::with_data(&data, None)?;
            let kind = source.r#type()?.to_string();
            (source, kind)
        };
        if !TYPES.contains(&kind.as_str()) {
            return None;
        }
        // SAFETY: as above; an index out of range gives `None`.
        let at = |i: usize| unsafe { source.image_at_index(i, None) };
        let index = if kind == ICO {
            // Every picture of an icon is the same one at another size, in the file's own order.
            let area = |i: &usize| at(*i).map_or(0, |p| CGImage::width(Some(&p)) * CGImage::height(Some(&p)));
            (0..unsafe { source.count() }.min(256)).max_by_key(area)?
        } else {
            unsafe { source.primary_image_index() }
        };
        let mut img = DynamicImage::ImageRgba8(pixels(&*at(index)?)?);
        if let Some(o) = image::metadata::Orientation::from_exif(orientation(&source, index)) {
            img.apply_orientation(o);
        }
        Some(img)
    }

    /// The picture's EXIF orientation (1..=8); ImageIO says a HEIC's or AVIF's own rotation the same way.
    fn orientation(source: &CGImageSource, index: usize) -> u8 {
        // SAFETY: the dictionary's keys are CFStrings and its values CF objects (CGImageProperties.h).
        let value = unsafe {
            source.properties_at_index(index, None).and_then(|p| {
                let p: CFRetained<CFDictionary<CFString, CFType>> = CFRetained::cast_unchecked(p);
                p.get(kCGImagePropertyOrientation)
            })
        };
        let o = value.as_deref().and_then(|v| v.downcast_ref::<CFNumber>()).and_then(CFNumber::as_i64).unwrap_or(1);
        u8::try_from(o).ok().filter(|o| (1..=8).contains(o)).unwrap_or(1)
    }

    /// The picture's pixels: sRGB, 8 bits a channel, straight alpha. `None` when it is too large or nothing could be drawn.
    fn pixels(img: &CGImage) -> Option<image::RgbaImage> {
        let (w, h) = (CGImage::width(Some(img)), CGImage::height(Some(img)));
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let mut data = vec![0u8; w * h * 4];
        // SAFETY: a constant of CoreGraphics.
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
        // SAFETY: `data` outlives the context (it is dropped before `data` is read) and holds `w * h * 4` bytes.
        let ctx = unsafe { CGBitmapContextCreate(data.as_mut_ptr().cast(), w, h, 8, w * 4, Some(&space), CGImageAlphaInfo::PremultipliedLast.0) }?;
        CGContext::draw_image(Some(&ctx), CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: w as f64, height: h as f64 } }, Some(img));
        drop(ctx);
        // A file ImageIO opens and then cannot decode draws nothing and says nothing.
        if data.chunks_exact(4).all(|p| p[3] == 0) {
            return None;
        }
        // CoreGraphics draws premultiplied only.
        for p in data.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            if a != 0 && a != 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        image::RgbaImage::from_raw(w as u32, h as u32, data)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;
    use windows::core::{w, Interface, PCWSTR};
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
        WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToUInt16, PROPVARIANT};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

    /// How long a caller waits for one picture before it gives up on it (a codec that hangs).
    const LIMIT: Duration = Duration::from_secs(20);
    /// The longest side accepted (the same bound as the shell thumbnail's).
    const MAX_SIDE: u32 = 16384;

    type Req = (Vec<u8>, Sender<Option<DynamicImage>>);

    /// One worker thread with its own COM apartment, one request at a time.
    fn worker() -> &'static Mutex<Sender<Req>> {
        static W: OnceLock<Mutex<Sender<Req>>> = OnceLock::new();
        W.get_or_init(|| {
            let (tx, rx) = channel::<Req>();
            std::thread::Builder::new()
                .name("gl-wic".into())
                .spawn(move || {
                    // SAFETY: plain COM initialisation of this thread, once.
                    unsafe {
                        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    }
                    for (bytes, reply) in rx {
                        let _ = reply.send(unsafe { decode_wic(&bytes) });
                    }
                })
                .expect("the WIC thread");
            Mutex::new(tx)
        })
    }

    pub fn decode(bytes: &[u8]) -> Option<DynamicImage> {
        if bytes.is_empty() {
            return None;
        }
        let (tx, rx) = channel();
        worker().lock().ok()?.send((bytes.to_vec(), tx)).ok()?;
        rx.recv_timeout(LIMIT).ok().flatten()
    }

    /// # Safety
    /// Called on the worker thread, after COM is initialised there.
    unsafe fn decode_wic(bytes: &[u8]) -> Option<DynamicImage> {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let orientation = orientation_of(&frame);

        let converter = factory.CreateFormatConverter().ok()?;
        let source: IWICBitmapSource = frame.cast().ok()?;
        converter
            .Initialize(&source, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None::<&IWICPalette>, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        converter.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let stride = w.checked_mul(4)?;
        let len = usize::try_from(stride).ok()?.checked_mul(h as usize)?;
        let mut buf = vec![0u8; len];
        converter.CopyPixels(std::ptr::null(), stride, &mut buf).ok()?;

        let mut img = DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, buf)?);
        if let Some(o) = image::metadata::Orientation::from_exif(orientation) {
            img.apply_orientation(o);
        }
        Some(img)
    }

    /// The frame's EXIF orientation (1..=8): the photo property Windows exposes,
    /// else the EXIF tag where the container keeps it (JPEG's APP1, TIFF's IFD).
    unsafe fn orientation_of(frame: &IWICBitmapFrameDecode) -> u8 {
        let Ok(reader) = frame.GetMetadataQueryReader() else { return 1 };
        let names: [PCWSTR; 3] = [w!("System.Photo.Orientation"), w!("/app1/ifd/{ushort=274}"), w!("/ifd/{ushort=274}")];
        for name in names {
            let mut var = PROPVARIANT::default();
            let got = reader.GetMetadataByName(name, &mut var).is_ok();
            let value = if got { PropVariantToUInt16(&var).ok() } else { None };
            let _ = PropVariantClear(&mut var);
            if let Some(o) = value {
                if (1..=8).contains(&o) {
                    return o as u8;
                }
            }
        }
        1
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
#[path = "wic_tests.rs"]
mod wic_tests;
