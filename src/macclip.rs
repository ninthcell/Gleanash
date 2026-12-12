//! macOS: the pasteboard (`NSPasteboard`) for Ctrl+C / ⌘C on pictures, and its change counter.
//!
//! - A copy puts **file URLs** (one pasteboard item per file, written by `NSURL`: `public.file-url` and the
//!   legacy `NSFilenamesPboardType` that older apps read) and, for one picture, its **PNG** data on the same
//!   pasteboard. The system derives `public.tiff` from the PNG. A sandboxed app may do this and a process
//!   outside reads both.
//! - The **sequence** is `changeCount`: it grows by one for every `clearContents` and (a declared type's)
//!   `setData`. Nothing else is promised, so the dispatcher compares it for equality only (`clip::sequence`).
//!   Reading the counter is not an access to the contents: it raises no "pasted from another app" alert.
//!
//! Every function takes the pasteboard, so the tests use their own named pasteboard and never the person's.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};
use std::path::{Path, PathBuf};

/// The pasteboard a window test stands in for the general one (name), see [`set_test_pasteboard`].
static TEST_PASTEBOARD: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Tests of the whole copy path (window shell, real watch) use the pasteboard called `name` where the code means the
/// general pasteboard, so the person's clipboard is not touched. Only builds that read the test hooks
/// ([`crate::TEST_HOOKS`]) obey; a release never does. `None`: back to the general one.
pub fn set_test_pasteboard(name: Option<&str>) {
    if crate::TEST_HOOKS {
        *TEST_PASTEBOARD.lock().unwrap_or_else(|e| e.into_inner()) = name.map(str::to_string);
    }
}

/// The system's general pasteboard (what ⌘C and ⌘V use).
pub fn general() -> Retained<NSPasteboard> {
    if crate::TEST_HOOKS {
        if let Some(n) = TEST_PASTEBOARD.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return NSPasteboard::pasteboardWithName(&NSString::from_str(&n));
        }
    }
    NSPasteboard::generalPasteboard()
}

/// The pasteboard called `name` (shared by name with every process; the window tests' stand-in for the general one).
pub fn named(name: &str) -> Retained<NSPasteboard> {
    NSPasteboard::pasteboardWithName(&NSString::from_str(name))
}

/// What another app does when it copies some text: clear, then set the string.
pub fn put_text(pb: &NSPasteboard, text: &str) {
    pb.clearContents();
    // SAFETY: the type is a constant of AppKit's.
    pb.setString_forType(&NSString::from_str(text), unsafe { objc2_app_kit::NSPasteboardTypeString });
}

/// Give a named pasteboard back to the system (its contents go with it).
pub fn release(pb: &NSPasteboard) {
    // SAFETY: `releaseGlobally` takes nothing and returns nothing; AppKit has no binding for this old call.
    let _: () = unsafe { objc2::msg_send![pb, releaseGlobally] };
}

/// The pasteboard's change counter. It differs after anything changed what the pasteboard holds, whoever did it.
pub fn change_count(pb: &NSPasteboard) -> u32 {
    pb.changeCount() as u32
}

/// Replace the pasteboard's contents with `files` (one item each) and, when given, the PNG bytes of a picture.
/// Failing leaves the pasteboard cleared (as the call that failed left it).
pub fn write_files(pb: &NSPasteboard, files: &[PathBuf], png: Option<&[u8]>) -> Result<(), String> {
    if files.is_empty() {
        return Err("no files".into());
    }
    let mut urls: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = Vec::with_capacity(files.len());
    for f in files {
        let s = f.to_str().filter(|s| !s.contains('\0')).ok_or_else(|| format!("not a usable path: {}", f.display()))?;
        urls.push(ProtocolObject::from_retained(NSURL::fileURLWithPath(&NSString::from_str(s))));
    }
    pb.clearContents();
    if !pb.writeObjects(&NSArray::from_retained_slice(&urls)) {
        return Err("NSPasteboard writeObjects: returned NO".into());
    }
    if let Some(bytes) = png {
        // SAFETY: the type is a constant of AppKit's.
        let ok = pb.setData_forType(Some(&NSData::with_bytes(bytes)), unsafe { NSPasteboardTypePNG });
        if !ok {
            return Err("NSPasteboard setData:forType: returned NO".into());
        }
    }
    Ok(())
}

/// The type identifiers on the pasteboard (`public.file-url`, `public.png`, …), for tests and logs.
pub fn types(pb: &NSPasteboard) -> Vec<String> {
    pb.types().map(|t| t.iter().map(|s| s.to_string()).collect()).unwrap_or_default()
}

/// The PNG bytes on the pasteboard, if any.
pub fn png(pb: &NSPasteboard) -> Option<Vec<u8>> {
    // SAFETY: the type is a constant of AppKit's.
    pb.dataForType(unsafe { NSPasteboardTypePNG }).map(|d| d.to_vec())
}

/// The file URLs the pasteboard's items hold (`public.file-url`), as paths.
pub fn file_paths(pb: &NSPasteboard) -> Vec<PathBuf> {
    let Some(items) = pb.pasteboardItems() else { return vec![] };
    items
        .iter()
        // SAFETY: the type is a constant of AppKit's.
        .filter_map(|it| it.stringForType(unsafe { NSPasteboardTypeFileURL }))
        .filter_map(|s| NSURL::URLWithString(&s))
        .filter_map(|u| u.path())
        .map(|p| Path::new(&p.to_string()).to_path_buf())
        .collect()
}

/// The folder for temporary files: `NSTemporaryDirectory()` (a sandboxed app's container `tmp/`; otherwise the
/// per-user temp folder, which Rust's `std::env::temp_dir()` takes from `TMPDIR` and falls back to `/tmp`
/// without it). The plain copies of originals live below it.
pub fn temp_dir() -> PathBuf {
    PathBuf::from(objc2_foundation::NSTemporaryDirectory().to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A pasteboard of its own: shared by name across processes, gone with [`Scratch::drop`].
    pub struct Scratch(pub Retained<NSPasteboard>);

    impl Scratch {
        pub fn new() -> Scratch {
            Scratch(NSPasteboard::pasteboardWithUniqueName())
        }
        pub fn name(&self) -> String {
            self.0.name().to_string()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            release(&self.0);
        }
    }

    pub fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 100, 50, 255])).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn files(n: usize) -> (PathBuf, Vec<PathBuf>) {
        let dir = std::env::temp_dir().join(format!("gl350-macclip-{}-{}", std::process::id(), gleanash_store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let v = (0..n)
            .map(|i| {
                let p = dir.join(format!("노을 {i}.png"));
                std::fs::write(&p, png_bytes(4 + i as u32, 3)).unwrap();
                p
            })
            .collect();
        (dir, v)
    }

    #[test]
    fn several_file_urls_and_a_picture_go_on_together() {
        let pb = Scratch::new();
        let (dir, f) = files(3);
        write_files(&pb.0, &f, Some(&png_bytes(4, 3))).unwrap();
        let t = types(&pb.0);
        for want in ["public.file-url", "public.png", "public.tiff", "NSFilenamesPboardType"] {
            assert!(t.iter().any(|x| x == want), "{want} in {t:?}");
        }
        // The files in the order they were given, with their names (non-ASCII too).
        let canon = |v: Vec<PathBuf>| v.into_iter().map(|p| std::fs::canonicalize(p).unwrap()).collect::<Vec<_>>();
        assert_eq!(canon(file_paths(&pb.0)), canon(f.clone()));
        let back = image::load_from_memory(&png(&pb.0).unwrap()).unwrap();
        assert_eq!((back.width(), back.height()), (4, 3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_alone_carry_no_picture() {
        let pb = Scratch::new();
        let (dir, f) = files(2);
        write_files(&pb.0, &f, None).unwrap();
        assert_eq!(file_paths(&pb.0).len(), 2);
        assert!(png(&pb.0).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_copy_replaces_what_was_there() {
        let pb = Scratch::new();
        let (dir, f) = files(2);
        write_files(&pb.0, &f, Some(&png_bytes(4, 3))).unwrap();
        write_files(&pb.0, &f[1..], None).unwrap();
        assert_eq!(file_paths(&pb.0).len(), 1);
        assert!(png(&pb.0).is_none(), "the earlier picture is gone");
        assert!(write_files(&pb.0, &[], None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_counter_changes_with_every_write_and_with_another_writers_change() {
        let pb = Scratch::new();
        let (dir, f) = files(1);
        let a = change_count(&pb.0);
        assert_eq!(change_count(&pb.0), a, "reading it changes nothing");
        write_files(&pb.0, &f, Some(&png_bytes(4, 3))).unwrap();
        let ours = change_count(&pb.0);
        assert_ne!(ours, a);
        assert_eq!(change_count(&pb.0), ours, "stable right after our own write: `clip::write` records this number");
        // "Another app copies": the same pasteboard written through a second handle (by name, as another process does).
        put_text(&named(&pb.name()), "something else");
        assert_ne!(change_count(&pb.0), ours);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_process_outside_reads_both_the_file_urls_and_the_picture() {
        // The receiving side as another program is: JavaScript for Automation in `osascript`, a separate process that
        // opens the pasteboard by its name (no touch to the person's clipboard).
        if !Path::new("/usr/bin/osascript").exists() {
            return;
        }
        let pb = Scratch::new();
        let (dir, f) = files(2);
        write_files(&pb.0, &f, Some(&png_bytes(4, 3))).unwrap();
        let script = format!(
            "ObjC.import('AppKit'); var p = $.NSPasteboard.pasteboardWithName('{}'); \
             var n = p.pasteboardItems.count; var urls = []; \
             for (var i = 0; i < n; i++) {{ var s = p.pasteboardItems.objectAtIndex(i).stringForType('public.file-url'); if (s.js) urls.push(ObjC.unwrap($.NSURL.URLWithString(s).path)); }} \
             var png = p.dataForType('public.png'); \
             JSON.stringify({{urls: urls, png: Number(png.length)}})",
            pb.name()
        );
        let out = std::process::Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e", &script]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(out.status.success(), "osascript: {text} {}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        let urls: Vec<String> = v["urls"].as_array().unwrap().iter().map(|u| std::fs::canonicalize(u.as_str().unwrap()).unwrap().to_string_lossy().to_string()).collect();
        let want: Vec<String> = f.iter().map(|p| std::fs::canonicalize(p).unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(urls, want, "{text}");
        assert!(v["png"].as_u64().unwrap() > 0, "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
