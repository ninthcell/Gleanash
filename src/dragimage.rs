//! The picture shown under the pointer while items are dragged out of the window
//!
//! Why: given only the temp copy's file, the shell makes the drag picture itself, by asking its
//! thumbnail machinery for the file, and that leaves a small copy of the picture in Explorer's
//! thumbnail cache (`thumbcache_*.db`), a place the app cannot clean. The app already holds a
//! preview of every item (the one the grid shows), so the host hands the shell this picture
//! instead: [`for_items`] decodes the first item that has a preview into a small bitmap.
//! Items without one (a link, a video whose frame is not made yet) get the host's generic icon.
//!
//! The pixels are premultiplied BGRA, top row first: what a 32-bit Windows bitmap with per-pixel
//! alpha holds. Pure; the host (`desktop-tauri/src/win.rs`) turns it into an `HBITMAP`.

use crate::control::{Control, Which};

/// The longest side of the picture, in pixels.
pub const MAX_SIDE: u32 = 120;

/// A small picture: `bgra` is `width * height * 4` bytes, colour premultiplied by alpha.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// The picture of an encoded preview (JPEG or PNG), scaled down to [`MAX_SIDE`], or `None` when it
/// does not decode.
pub fn from_preview(bytes: &[u8]) -> Option<DragImage> {
    let img = image::load_from_memory(bytes).ok()?;
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    let img = if img.width().max(img.height()) > MAX_SIDE { img.thumbnail(MAX_SIDE, MAX_SIDE) } else { img };
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut bgra = Vec::with_capacity((width * height * 4) as usize);
    for p in rgba.pixels() {
        let [r, g, b, a] = p.0;
        let m = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
        bgra.extend_from_slice(&[m(b), m(g), m(r), a]);
    }
    Some(DragImage { width, height, bgra })
}

/// The picture for dragging `ids`: the preview of the first of them that has one in memory
/// (a missing one is asked for as the grid does; an original is never read), else `None`.
pub fn for_items(control: &Control, ids: &[String]) -> Option<DragImage> {
    ids.iter().find_map(|id| {
        let blob = control.blob(id, Which::Preview).ok()?;
        from_preview(blob.all().ok()?.bytes())
    })
}

/// A preview scaled down to fit `side` pixels and encoded as PNG (straight alpha), for a host whose drag picture
/// takes an encoded image: the Mac's (`NSImage`, which asks for twice [`MAX_SIDE`] on a Retina screen).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScaledPng {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// [`ScaledPng`] of an encoded preview, or `None` when it does not decode.
pub fn scaled_png(bytes: &[u8], side: u32) -> Option<ScaledPng> {
    let img = image::load_from_memory(bytes).ok()?;
    if img.width() == 0 || img.height() == 0 || side == 0 {
        return None;
    }
    let img = if img.width().max(img.height()) > side { img.thumbnail(side, side) } else { img };
    let mut png = std::io::Cursor::new(vec![]);
    img.to_rgba8().write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(ScaledPng { png: png.into_inner(), width: img.width(), height: img.height() })
}

/// The picture of each of the first `limit` items of `ids` that has a preview in memory (as [`for_items`] looks for
/// it, one by one); the rest of the list, and an item without one, is `None`.
pub fn scaled_pngs_for_items(control: &Control, ids: &[String], side: u32, limit: usize) -> Vec<Option<ScaledPng>> {
    ids.iter()
        .enumerate()
        .map(|(i, id)| {
            if i >= limit {
                return None;
            }
            let blob = control.blob(id, Which::Preview).ok()?;
            scaled_png(blob.all().ok()?.bytes(), side)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(px));
        let mut out = std::io::Cursor::new(vec![]);
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_preview_becomes_premultiplied_bgra() {
        let d = from_preview(&png(4, 2, [200, 100, 50, 255])).unwrap();
        assert_eq!((d.width, d.height), (4, 2));
        assert_eq!(d.bgra.len(), 4 * 2 * 4);
        assert_eq!(&d.bgra[..4], &[50, 100, 200, 255], "blue, green, red, alpha");
        // Half transparent: colour is scaled by alpha.
        let d = from_preview(&png(1, 1, [200, 100, 50, 128])).unwrap();
        assert_eq!(&d.bgra[..], &[25, 50, 100, 128]);
    }

    #[test]
    fn a_big_preview_is_scaled_to_fit_and_a_small_one_is_kept() {
        let d = from_preview(&png(640, 320, [1, 2, 3, 255])).unwrap();
        assert_eq!((d.width, d.height), (MAX_SIDE, MAX_SIDE / 2));
        let d = from_preview(&png(30, 40, [1, 2, 3, 255])).unwrap();
        assert_eq!((d.width, d.height), (30, 40));
    }

    #[test]
    fn what_is_not_a_picture_gives_nothing() {
        assert!(from_preview(b"").is_none());
        assert!(from_preview(b"not an image").is_none());
        assert!(from_preview(&png(8, 8, [0, 0, 0, 255])[..20]).is_none());
    }

    #[test]
    fn a_scaled_png_keeps_the_proportions_and_decodes_back() {
        let big = png(640, 320, [10, 20, 30, 200]);
        let p = scaled_png(&big, 240).unwrap();
        assert_eq!((p.width, p.height), (240, 120));
        let back = image::load_from_memory(&p.png).unwrap().to_rgba8();
        assert_eq!(back.dimensions(), (240, 120));
        assert_eq!(back.get_pixel(0, 0).0, [10, 20, 30, 200], "straight alpha, not premultiplied");
        assert_eq!(scaled_png(&png(30, 40, [1, 2, 3, 255]), 240).map(|p| (p.width, p.height)), Some((30, 40)), "a small one is kept");
        assert!(scaled_png(b"not an image", 240).is_none() && scaled_png(&big, 0).is_none());
    }
}
