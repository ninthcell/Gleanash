//! A picture decoded by Windows Imaging Component (WIC): the fallback for
//! formats the `image` crate does not read (TIFF, AVIF, HEIC/HEIF, JXL, ICO).
//!
//! Why: the web UI can make a preview of some of those from the original in
//! the page (`web/js/5h-video.js`), but only where WebView2 decodes them and
//! only once a card is on screen (AVIF and ICO, not TIFF, HEIC or JXL). WIC
//! reads whatever codecs the PC has installed: TIFF and ICO come with Windows,
//! AVIF needs the AV1 Video Extension, HEIC/HEIF the HEIF Image Extensions,
//! JXL whatever the Windows version or the store provides. Without a codec the
//! call gives `None` and the page's fallback still runs.
//!
//! How: the bytes go into an in-memory stream (`IWICStream::InitializeFromMemory`),
//! the first frame is decoded (`IWICBitmapDecoder::GetFrame(0)`), its
//! orientation (EXIF / `System.Photo.Orientation`) is read, and the frame is
//! converted to straight 32-bit RGBA (`IWICFormatConverter`) and copied out
//! whole. The original's size and alpha are kept; the picture is turned
//! upright here, as `backend::upright` does for the `image` crate. One request
//! at a time, on a thread of its own with COM initialised (as `shellthumb`),
//! with a time limit so a codec that hangs never holds an import. Nothing is
//! ever scaled here: `backend::preview_of` makes the 640 px preview.
//!
//! Elsewhere `decode` is `None` (macOS would do the same with ImageIO).

use image::DynamicImage;

/// The picture in `bytes` decoded with WIC and turned as its orientation says,
/// or `None` (not Windows, no codec for the format, a damaged file, too slow).
pub fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    imp::decode(bytes)
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn decode(_: &[u8]) -> Option<DynamicImage> {
        None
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

#[cfg(all(test, windows))]
#[path = "wic_tests.rs"]
mod wic_tests;
