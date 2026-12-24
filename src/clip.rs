//! The system clipboard, Eagle-style:
//! - Ctrl/⌘+C on pictures puts the files on the clipboard (paste them into
//!   Explorer/Finder or a chat app) and, for one picture on Windows, the
//!   picture itself too (paste into an image editor).
//! - Ctrl/⌘+V adds whatever is on the clipboard: files copied in
//!   Explorer/Finder, a copied picture (screenshot, "copy image" in a
//!   browser), or web addresses.
//!
//! iOS: nothing here. The page reads and writes the clipboard itself (`web/js/5b-clipboard.js`).

use crate::i18n::tr;
use std::path::{Path, PathBuf};

pub enum Pasted {
    Files(Vec<PathBuf>),
    /// A picture; `source` is the address it was copied from, when the
    /// browser said so (the original file is then downloaded instead).
    Image { w: usize, h: usize, rgba: Vec<u8>, source: Option<String> },
    Urls(Vec<String>),
    Nothing,
}

const MAX_FILES: usize = 5000;

#[cfg(target_os = "ios")]
pub fn read() -> Result<Pasted, String> {
    Ok(Pasted::Nothing)
}

/// Read what is on the clipboard, most useful kind first.
#[cfg(not(target_os = "ios"))]
pub fn read() -> Result<Pasted, String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    if let Ok(list) = cb.get().file_list() {
        let mut files = Vec::new();
        for p in list {
            collect(&p, &mut files);
        }
        if !files.is_empty() {
            return Ok(Pasted::Files(files));
        }
    }
    let source = cb.get().html().ok().as_deref().and_then(img_src);
    if let Ok(img) = cb.get().image() {
        return Ok(Pasted::Image { w: img.width, h: img.height, rgba: img.bytes.into_owned(), source });
    }
    if let Ok(t) = cb.get().text() {
        let u = urls_in(&t);
        if !u.is_empty() {
            return Ok(Pasted::Urls(u));
        }
    }
    Ok(match source {
        Some(s) => Pasted::Urls(vec![s]),
        None => Pasted::Nothing,
    })
}

/// The files of these paths: files as they are, folders by their files
/// (recursively, hidden files skipped, at most `MAX_FILES`). For dropped and
/// copied folders.
pub fn files_of(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = vec![];
    for p in paths {
        collect(p, &mut out);
    }
    out
}

/// Files of a copied folder are added too (hidden files skipped).
fn collect(p: &Path, out: &mut Vec<PathBuf>) {
    if out.len() >= MAX_FILES {
        return;
    }
    if p.is_file() {
        out.push(p.to_path_buf());
    } else if p.is_dir() {
        let Ok(rd) = std::fs::read_dir(p) else { return };
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|x| !x.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(true)).collect();
        entries.sort();
        for e in entries {
            collect(&e, out);
        }
    }
}

/// The OS clipboard's change counter: it differs after anything changed what the clipboard holds (Windows:
/// `GetClipboardSequenceNumber`; macOS: the general pasteboard's `changeCount`, which no app needs a permission to
/// read). `None` where there is no such counter (or no access to it).
pub fn sequence() -> Option<u32> {
    #[cfg(windows)]
    {
        // SAFETY: no arguments, no state of ours.
        let n = unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        // 0: this process may not read the clipboard of its window station.
        (n != 0).then_some(n)
    }
    #[cfg(target_os = "macos")]
    {
        Some(crate::macclip::change_count(&crate::macclip::general()))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    None
}

/// How often [`watch`] reads the counter on a system that does not say when the clipboard changed (macOS has no
/// notification for it). The rule it feeds waits a minute after a change, so a second is
/// plenty; reading the counter is one message to the pasteboard.
pub const WATCH_EVERY: std::time::Duration = std::time::Duration::from_millis(1000);

/// A thread that reads `seq` every `every` and calls `on_change` when the number is not the one it saw last (the
/// first read is the start: no call). It ends when the value is dropped.
pub struct Watch {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Start a [`Watch`]. `on_change` runs on the watch's own thread, so it must be quick (the dispatcher's
/// `clipboard_updated` is: a lock, a compare, maybe a note for the timer).
pub fn watch(every: std::time::Duration, seq: impl Fn() -> Option<u32> + Send + 'static, on_change: impl Fn() + Send + 'static) -> Watch {
    use std::sync::atomic::Ordering::SeqCst;
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    let mut last = seq();
    let spawned = std::thread::Builder::new().name("clip-watch".into()).spawn(move || loop {
        std::thread::sleep(every);
        if flag.load(SeqCst) {
            return;
        }
        let now = seq();
        if now != last {
            last = now;
            on_change();
        }
    });
    // No thread: nothing is heard, as on a system without a counter.
    let _ = spawned;
    Watch { stop }
}

/// (how many successful [`write`]s this process made, the clipboard's [`sequence`] right after the last one).
/// The dispatcher compares the count before and after a copy job to learn whether the job wrote, and what
/// "the clipboard is still ours" means.
pub fn last_write() -> (u64, Option<u32>) {
    *LAST_WRITE.lock().unwrap_or_else(|e| e.into_inner())
}

static LAST_WRITE: std::sync::Mutex<(u64, Option<u32>)> = std::sync::Mutex::new((0, None));

/// Put pictures on the clipboard: the files, plus (one picture) the picture
/// itself where the system allows both at once, or text for bookmarks.
pub fn write(files: &[PathBuf], image: Option<&Path>, text: Option<&str>) -> Result<(), String> {
    write_inner(files, image, text)?;
    // Straight after the last change, on this thread: the number of our own content.
    let seq = sequence();
    let mut g = LAST_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    *g = (g.0 + 1, seq);
    Ok(())
}

#[cfg(target_os = "ios")]
fn write_inner(_: &[PathBuf], _: Option<&Path>, _: Option<&str>) -> Result<(), String> {
    Err(tr("복사할 것이 없습니다").into())
}

#[cfg(not(target_os = "ios"))]
fn write_inner(files: &[PathBuf], image: Option<&Path>, text: Option<&str>) -> Result<(), String> {
    use std::borrow::Cow;
    #[cfg(target_os = "macos")]
    if !files.is_empty() {
        return write_files_mac(&crate::macclip::general(), files, image);
    }
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let picture = image.and_then(|p| image::open(p).ok()).filter(|i| (i.width() as u64) * (i.height() as u64) <= 40_000_000).map(|i| {
        let rgba = i.to_rgba8();
        arboard::ImageData { width: rgba.width() as usize, height: rgba.height() as usize, bytes: Cow::Owned(rgba.into_raw()) }
    });
    if cfg!(windows) {
        // Windows keeps several formats side by side: the picture (PNG +
        // bitmap) first, then the file list, which arboard adds without
        // clearing.
        let _ = cb.clear();
        if let Some(p) = picture {
            cb.set().image(p).map_err(|e| e.to_string())?;
            if !files.is_empty() {
                cb.set().file_list(files).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
    }
    if !files.is_empty() {
        cb.set().file_list(files).map_err(|e| e.to_string())
    } else if let Some(t) = text {
        cb.set().text(t.to_string()).map_err(|e| e.to_string())
    } else if let Some(p) = picture {
        cb.set().image(p).map_err(|e| e.to_string())
    } else {
        Err(tr("복사할 것이 없습니다").into())
    }
}

/// The files (one pasteboard item each) and, for one picture, its PNG data, side by side.
#[cfg(target_os = "macos")]
fn write_files_mac(pb: &objc2_app_kit::NSPasteboard, files: &[PathBuf], image: Option<&Path>) -> Result<(), String> {
    let png = image.and_then(png_of_file);
    crate::macclip::write_files(pb, files, png.as_deref())
}

/// A picture file as PNG bytes for the clipboard (what an image editor pastes); `None`: not a picture the app can
/// decode, or too large to hold in memory twice (40 megapixels, as on Windows).
#[cfg(target_os = "macos")]
fn png_of_file(p: &Path) -> Option<Vec<u8>> {
    let img = image::open(p).ok().filter(|i| (i.width() as u64) * (i.height() as u64) <= 40_000_000)?;
    let rgba = img.to_rgba8();
    png(rgba.width() as usize, rgba.height() as usize, rgba.into_raw()).ok()
}

/// Web addresses in pasted text (one per line or separated by spaces).
pub fn urls_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '(' | '[')) {
        let w = w.trim_end_matches(|c: char| matches!(c, ')' | ']' | ',' | '.' | ';' | '!' | '?'));
        let lower = w.to_ascii_lowercase();
        if (lower.starts_with("http://") || lower.starts_with("https://")) && w.len() > 10 && !out.iter().any(|x| x == w) {
            out.push(w.to_string());
        }
        if out.len() >= 50 {
            break;
        }
    }
    out
}

/// The address of the first picture in copied web content (`<img src=…>`).
pub fn img_src(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let at = lower.find("<img")?;
    let tag_end = lower[at..].find('>').map(|e| at + e).unwrap_or(lower.len());
    let tag = &html[at..tag_end];
    let tl = &lower[at..tag_end];
    let mut from = 0;
    while let Some(i) = tl[from..].find("src") {
        let s = from + i;
        from = s + 3;
        // "src" must be the attribute itself, not "data-src" / "srcset".
        if s > 0 && !tl.as_bytes()[s - 1].is_ascii_whitespace() {
            continue;
        }
        let rest = tl[s + 3..].trim_start();
        if !rest.starts_with('=') {
            continue;
        }
        let off = tag.len() - rest.len() + 1;
        let v = tag[off..].trim_start();
        let val = match v.chars().next() {
            Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or(""),
            _ => v.split(|c: char| c.is_whitespace()).next().unwrap_or(""),
        };
        let val = val.replace("&amp;", "&");
        let l = val.to_ascii_lowercase();
        return (l.starts_with("http://") || l.starts_with("https://")).then_some(val);
    }
    None
}

/// A pasted picture as a PNG file.
pub fn png(w: usize, h: usize, rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    let img = image::RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or(tr("그림 크기가 맞지 않습니다"))?;
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn pasted_name() -> String {
    trf!("붙여넣은 이미지 {0}.png", chrono::Local::now().format("%Y-%m-%d %H%M%S"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_addresses_in_text() {
        assert_eq!(urls_in("https://a.com/x.jpg"), vec!["https://a.com/x.jpg"]);
        assert_eq!(urls_in("  https://a.com/x.jpg\r\n"), vec!["https://a.com/x.jpg"]);
        assert_eq!(urls_in("see (https://a.com/p?q=1), and https://b.org/y.png."), vec!["https://a.com/p?q=1", "https://b.org/y.png"]);
        assert_eq!(urls_in("HTTPS://A.COM/Z\nhttps://a.com/z https://a.com/z"), vec!["HTTPS://A.COM/Z", "https://a.com/z"]);
        assert!(urls_in("just some text").is_empty());
        assert!(urls_in("http://").is_empty());
    }

    #[test]
    fn finds_the_picture_address_in_copied_web_content() {
        assert_eq!(img_src(r#"<html><body><!--StartFragment--><img src="https://x.com/a.jpg?w=1&amp;h=2" alt=""/>"#).as_deref(), Some("https://x.com/a.jpg?w=1&h=2"));
        assert_eq!(img_src(r#"<img data-src="https://no" src='https://yes/b.png'>"#).as_deref(), Some("https://yes/b.png"));
        assert_eq!(img_src(r#"<IMG SRC=https://c.org/c.webp width=3>"#).as_deref(), Some("https://c.org/c.webp"));
        assert_eq!(img_src(r#"<img src="data:image/png;base64,AAAA">"#), None);
        assert_eq!(img_src("<p>no picture</p>"), None);
    }

    /// Uses the real system clipboard (overwrites it), so it only runs on request:
    /// `cargo test -p gleanash -- --ignored system_clipboard`
    #[test]
    #[ignore]
    fn system_clipboard_round_trip() {
        let dir = std::env::temp_dir().join(format!("gleanash-clip-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let a = dir.join("노을.png");
        image::RgbaImage::from_pixel(4, 3, image::Rgba([200, 100, 50, 255])).save(&a).unwrap();
        let b = dir.join("sub").join("b.jpg");
        std::fs::write(&b, b"jpg").unwrap();
        // Ctrl+C of one picture: the file and the picture are both on the clipboard.
        write(&[a.clone()], Some(&a), None).unwrap();
        match read().unwrap() {
            Pasted::Files(f) => assert_eq!(f, vec![a.clone()]),
            _ => panic!("expected the copied file"),
        }
        let pic = arboard::Clipboard::new().unwrap().get().image().unwrap();
        assert_eq!((pic.width, pic.height), (4, 3));
        // A copied folder adds the files inside it.
        write(&[a.clone(), dir.join("sub")], None, None).unwrap();
        match read().unwrap() {
            Pasted::Files(f) => assert_eq!(f, vec![a.clone(), b.clone()]),
            _ => panic!("expected files"),
        }
        // A copied picture alone (a screenshot).
        arboard::Clipboard::new().unwrap().set().image(arboard::ImageData { width: 2, height: 2, bytes: vec![9; 16].into() }).unwrap();
        match read().unwrap() {
            Pasted::Image { w, h, rgba, source } => assert_eq!((w, h, rgba.len(), source), (2, 2, 16, None)),
            _ => panic!("expected a picture"),
        }
        // Copied web content with a picture: the picture's address comes along.
        arboard::Clipboard::new().unwrap().set().html(r#"<img src="https://example.com/pic.jpg">"#.to_string(), Some("x".to_string())).unwrap();
        match read().unwrap() {
            Pasted::Urls(u) => assert_eq!(u, vec!["https://example.com/pic.jpg"]),
            _ => panic!("expected the picture's address"),
        }
        // A copied web address (the bug: this did nothing before).
        arboard::Clipboard::new().unwrap().set().text("https://example.com/page\r\n".to_string()).unwrap();
        match read().unwrap() {
            Pasted::Urls(u) => assert_eq!(u, vec!["https://example.com/page"]),
            _ => panic!("expected an address"),
        }
        // A bookmark copied out of the library is its address.
        write(&[], None, Some("https://example.com/bookmark")).unwrap();
        assert_eq!(arboard::Clipboard::new().unwrap().get().text().unwrap(), "https://example.com/bookmark");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_watch_calls_back_when_the_counter_moves_and_stops_when_dropped() {
        use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let counter = Arc::new(AtomicU32::new(7));
        let calls = Arc::new(AtomicUsize::new(0));
        let (c, n) = (counter.clone(), calls.clone());
        let w = watch(Duration::from_millis(5), move || Some(c.load(SeqCst)), move || {
            n.fetch_add(1, SeqCst);
        });
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(10);
            while !f() {
                assert!(Instant::now() < end, "not within 10 s: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // Unchanged: no call (the number at the start is the baseline, not a change).
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(calls.load(SeqCst), 0);
        counter.store(8, SeqCst);
        until("a change is heard", &|| calls.load(SeqCst) == 1);
        // One change is one call, however long the number stays there.
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(calls.load(SeqCst), 1);
        counter.store(9, SeqCst);
        until("the next change is heard", &|| calls.load(SeqCst) == 2);
        drop(w);
        std::thread::sleep(Duration::from_millis(40));
        counter.store(10, SeqCst);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(calls.load(SeqCst), 2, "a dropped watch is silent");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_on_the_mac_puts_file_urls_and_the_first_picture_on_the_pasteboard() {
        use crate::macclip::{change_count, file_paths, png as pb_png, tests::Scratch, types};
        let dir = std::env::temp_dir().join(format!("gl350-clip-{}-{}", std::process::id(), gleanash_store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pic, other, text) = (dir.join("노을.png"), dir.join("b.png"), dir.join("note.txt"));
        image::RgbaImage::from_pixel(4, 3, image::Rgba([200, 100, 50, 255])).save(&pic).unwrap();
        image::RgbaImage::from_pixel(9, 9, image::Rgba([1, 2, 3, 255])).save(&other).unwrap();
        std::fs::write(&text, b"not a picture").unwrap();
        let canon = |v: Vec<PathBuf>| v.into_iter().map(|p| std::fs::canonicalize(p).unwrap()).collect::<Vec<_>>();
        let pb = Scratch::new();
        let before = change_count(&pb.0);
        // One picture: its file and its picture (what an image editor pastes).
        write_files_mac(&pb.0, &[pic.clone()], Some(&pic)).unwrap();
        assert_ne!(change_count(&pb.0), before);
        assert_eq!(canon(file_paths(&pb.0)), canon(vec![pic.clone()]));
        let img = image::load_from_memory(&pb_png(&pb.0).unwrap()).unwrap();
        assert_eq!((img.width(), img.height()), (4, 3));
        assert!(types(&pb.0).iter().any(|t| t == "public.tiff"), "{:?}", types(&pb.0));
        // Several files: all the URLs, the picture only of the one the caller names (as on Windows, a single picture).
        write_files_mac(&pb.0, &[pic.clone(), other.clone(), text.clone()], Some(&other)).unwrap();
        assert_eq!(canon(file_paths(&pb.0)), canon(vec![pic.clone(), other.clone(), text.clone()]));
        let img = image::load_from_memory(&pb_png(&pb.0).unwrap()).unwrap();
        assert_eq!((img.width(), img.height()), (9, 9));
        // A file that is no picture (a video, a PDF): the URL alone.
        write_files_mac(&pb.0, &[text.clone()], Some(&text)).unwrap();
        assert_eq!(file_paths(&pb.0).len(), 1);
        assert!(pb_png(&pb.0).is_none());
        assert!(png_of_file(&dir.join("missing.png")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pasted_picture_becomes_png() {
        let b = png(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        let back = image::load_from_memory(&b).unwrap().to_rgba8();
        assert_eq!((back.width(), back.height(), back.get_pixel(1, 0).0), (2, 1, [0, 255, 0, 128]));
        assert!(png(3, 3, vec![0; 4]).is_err());
    }
}
