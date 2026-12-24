//! A picture dragged out of a web browser onto the window.
//!
//! The parts of it that need no Windows API: reading what a drag's data object carries (the file descriptors of
//! virtual files, the `HTML Format` text), deciding what a drag is (files from Explorer, a browser's picture, nothing
//! of ours), the shell's stash of the dropped bytes (the page only ever gets a token, `Shell::web_drops`) and the
//! diagnostic line of a drop. The OLE side that fills these is `win::drop_target`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One virtual file at most this big is read; a bigger one is left out (its address may still be kept).
pub const MAX_FILE: u64 = 256 << 20;
/// All the virtual files of one drop together.
pub const MAX_TOTAL: u64 = 1 << 30;
/// Virtual files of one drop (a descriptor list that claims more is cut).
pub const MAX_FILES: usize = 200;
/// What the page has to ask for dropped bytes (`web_drop {token}`) before the shell forgets them.
pub const KEEP: Duration = Duration::from_secs(60);
/// The `HTML Format` text is read up to this size (a page can put a whole document in it).
pub const MAX_HTML: usize = 4 << 20;
/// The diagnostic log is cut in two when it grows past this.
const LOG_MAX: u64 = 64 << 10;
/// Its file, in the app data folder.
pub const LOG_FILE: &str = "drop.log";

/// One entry of a `FileGroupDescriptorW`.
#[derive(Clone, Debug, PartialEq)]
pub struct Descriptor {
    pub name: String,
    /// `FD_FILESIZE` was set: the size the source says (the data may be shorter).
    pub size: Option<u64>,
    pub dir: bool,
}

/// `FILEGROUPDESCRIPTORW`: a `u32` count and that many packed `FILEDESCRIPTORW` of 592 bytes each (flags 4, clsid 16,
/// sizel 8, pointl 8, attributes 4, three file times 24, size high 4, size low 4, name 520).
pub fn descriptors(buf: &[u8]) -> Vec<Descriptor> {
    const SIZE: usize = 592;
    const NAME: usize = 72;
    let Some(n) = buf.get(..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize) else { return vec![] };
    let mut out = vec![];
    for i in 0..n.min(MAX_FILES) {
        let at = 4 + i * SIZE;
        let Some(d) = buf.get(at..at + SIZE) else { break };
        let u32_at = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
        let flags = u32_at(0);
        let attributes = u32_at(56);
        let units: Vec<u16> = d[NAME..NAME + 520].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
        let size = (flags & 0x40 != 0).then(|| ((u32_at(64) as u64) << 32) | u32_at(68) as u64);
        out.push(Descriptor { name: String::from_utf16_lossy(&units), size, dir: attributes & 0x10 != 0 });
    }
    out
}

/// A browser makes a `.url` shortcut file out of every link it drags (so that Explorer can keep it). It is no picture.
pub fn is_shortcut(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".url")
}

/// A file name for the page: no folders, no control characters.
pub fn clean_name(name: &str) -> String {
    let n = name.rsplit(['/', '\\']).next().unwrap_or("");
    n.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

/// The text of an `HTML Format` clipboard block (UTF-8, with its `Version:`/`StartHTML:` header, usually NUL ended).
pub fn html_text(buf: &[u8]) -> String {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len()).min(MAX_HTML);
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// A `UniformResourceLocatorW` / text block: UTF-16, NUL ended.
pub fn wide_text(buf: &[u8]) -> String {
    let units: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
    String::from_utf16_lossy(&units)
}

/// The page's address in the header of an `HTML Format` block (`SourceURL:`).
pub fn html_source_url(html: &str) -> Option<String> {
    html.lines().take_while(|l| !l.trim_start().starts_with('<')).find_map(|l| l.strip_prefix("SourceURL:")).map(|u| u.trim().to_string()).filter(|u| !u.is_empty())
}

/// `http(s)` addresses only, one line, no spaces, at most 2000 bytes: what the dispatcher keeps as an item's address.
pub fn web_address(s: &str) -> Option<String> {
    let s = s.trim();
    let l = s.to_ascii_lowercase();
    let ok = (l.starts_with("http://") || l.starts_with("https://")) && s.len() > 10 && s.len() <= 2000 && !s.chars().any(|c| c.is_control() || c.is_whitespace() || c == '"' || c == '<' || c == '>');
    ok.then(|| s.to_string())
}

/// An address of the app's own pages and pictures (`gl://`, `http://gl.localhost`, `http://tauri.localhost`, a `blob:` of
/// them): a drag that starts at the window's own picture must not come back in as a browser's.
pub fn is_own_address(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    // (WKWebView's `blob:tauri://localhost/<uuid>` too.)
    let l = l.strip_prefix("blob:").unwrap_or(&l);
    if l.starts_with("gl:") || l.starts_with("tauri:") {
        return true;
    }
    // The host must be the app's own, not one that only begins like it.
    ["http://gl.localhost", "https://gl.localhost", "http://tauri.localhost", "https://tauri.localhost"].iter().any(|p| l.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', ':', '?', '#'])))
}

/// The first `<img …>` tag of an `HTML Format` block names one of the app's own addresses (raw: a `blob:` or `data:`
/// source is not an address [`crate::webdrop::web_address`] would keep).
fn own_image_tag(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    let Some(at) = lower.find("<img") else { return false };
    let end = lower[at..].find('>').map(|e| at + e).unwrap_or(lower.len());
    let tag = &lower[at..end];
    ["gl://", "tauri://", "gl.localhost", "tauri.localhost"].iter().any(|p| tag.contains(p))
}

/// The drag started in the app's own window (its own picture or link).
pub fn is_ours(url: Option<&str>, html: Option<&str>) -> bool {
    url.is_some_and(is_own_address) || html.is_some_and(|h| html_source_url(h).is_some_and(|u| is_own_address(&u)) || own_image_tag(h))
}

/// A file of the app's own drag out (`%TEMP%\gleanash-plain\<instance>\drag|copy\…`); the page filters these, the shell
/// does not make a browser drop of one.
pub fn is_own_drag_path(p: &Path) -> bool {
    let v: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect();
    v.windows(3).any(|w| w[0] == "gleanash-plain" && (w[2] == "drag" || w[2] == "copy"))
}

/// Whether `p` is `dir` or lies inside it (Windows: either separator, any case).
pub fn under_dir(p: &Path, dir: &Path) -> bool {
    #[cfg(windows)]
    {
        let norm = |x: &Path| x.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
        let (p, d) = (norm(p), norm(dir));
        !d.is_empty() && (p == d || p.strip_prefix(&d).is_some_and(|rest| rest.starts_with('\\')))
    }
    #[cfg(not(windows))]
    {
        !dir.as_os_str().is_empty() && p.starts_with(dir)
    }
}

/// A picture file by its extension (what Firefox leaves in the temp folder for a dragged picture).
pub fn is_picture_path(p: &Path) -> bool {
    let e = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "avif", "svg", "ico", "tif", "tiff", "heic", "heif", "apng"].contains(&e.as_str())
}

/// What a drag's data object offers, as far as the shell can tell without reading file bytes.
#[derive(Clone, Debug, Default)]
pub struct Offer {
    /// `CF_HDROP` / shell items with a file-system path.
    pub paths: Vec<PathBuf>,
    /// Virtual files that are not shortcuts (`FileGroupDescriptorW`).
    pub virtual_files: usize,
    /// `UniformResourceLocatorW`, as it came.
    pub url: Option<String>,
    /// The `HTML Format` text, as it came.
    pub html: Option<String>,
}

impl Offer {
    /// The picture's own address: the first `<img src>` of the HTML (`gleanash::clip::img_src`, `http(s)` only).
    pub fn src(&self) -> Option<String> {
        self.html.as_deref().and_then(gleanash::clip::img_src).and_then(|s| web_address(&s))
    }

    /// The address of the link the picture was in (or the page, for a dragged link).
    pub fn link(&self) -> Option<String> {
        self.url.as_deref().and_then(web_address)
    }
}

/// What the shell does with a drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Nothing it takes: the cursor says so.
    Nothing,
    /// Files with a path (Explorer): the page gets the paths, as always.
    Paths,
    /// A browser's picture or link, or virtual files: the bytes and addresses go to the shell's stash.
    Web,
}

/// What the shell does with a drag. `own_keep`: the keep folder (`drag_keep_dir`) when this app's own drag out runs
/// (`None` otherwise): its files are own drag files too, like the temp copies, and never a browser's picture.
pub fn classify_with(o: &Offer, own_keep: Option<&Path>) -> Kind {
    if is_ours(o.url.as_deref(), o.html.as_deref()) {
        return Kind::Nothing;
    }
    let addressed = o.src().is_some() || o.link().is_some();
    if !o.paths.is_empty() {
        // Firefox leaves the dragged picture as a file in the temp folder and also names where it came from.
        let own = is_own_drag_path(&o.paths[0]) || own_keep.is_some_and(|k| under_dir(&o.paths[0], k));
        let firefox = o.paths.len() == 1 && addressed && is_picture_path(&o.paths[0]) && !own;
        return if firefox { Kind::Web } else { Kind::Paths };
    }
    if o.virtual_files > 0 || addressed {
        Kind::Web
    } else {
        Kind::Nothing
    }
}

/// [`classify_with`] with no keep folder (macOS: no keep folder, file promises).
pub fn classify(o: &Offer) -> Kind {
    classify_with(o, None)
}

/// What a web drop leaves for the page to ask for.
#[derive(Clone, Debug, Default)]
pub struct WebDrop {
    pub files: Vec<(String, Vec<u8>)>,
    pub url: Option<String>,
    pub src: Option<String>,
}

impl WebDrop {
    /// The page's view of it: `{token, count, names, url, src}` (never a byte).
    pub fn view(&self, token: &str) -> serde_json::Value {
        serde_json::json!({"token": token, "count": self.files.len(), "names": self.files.iter().map(|f| f.0.clone()).collect::<Vec<_>>(), "url": self.url, "src": self.src})
    }
}

/// Dropped bytes kept for [`KEEP`] under a token the page names in `web_drop` (the page never holds the bytes).
#[derive(Default)]
pub struct Stash(Mutex<HashMap<String, (Instant, WebDrop)>>);

impl Stash {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, WebDrop)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keep `d`: its token and the page's view of it. Whatever is older than [`KEEP`] goes now, and `d` goes by itself
    /// after [`KEEP`].
    pub fn put(self: &Arc<Self>, d: WebDrop) -> (String, serde_json::Value) {
        let token = format!("wd-{}", gleanash_store::new_id());
        let view = d.view(&token);
        let now = Instant::now();
        {
            let mut m = self.lock();
            m.retain(|_, (t, _)| now.duration_since(*t) < KEEP);
            m.insert(token.clone(), (now, d));
        }
        let (me, t) = (self.clone(), token.clone());
        // (a thread that sleeps: a drop is rare, and without it the bytes would stay until the next one)
        let _ = std::thread::Builder::new().name("web-drop-expiry".into()).spawn(move || {
            std::thread::sleep(KEEP + Duration::from_millis(50));
            me.lock().remove(&t);
        });
        (token, view)
    }

    /// The drop under `token`, once: taken out. `None`: never made, taken already or older than [`KEEP`].
    pub fn take(&self, token: &str, now: Instant) -> Option<WebDrop> {
        let (t, d) = self.lock().remove(token)?;
        (now.duration_since(t) < KEEP).then_some(d)
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The line the app keeps of a drop: the names of the formats that came and their sizes (`-`: not readable), what
/// the shell made of them. No bytes, no file names, no addresses.
pub fn log_line(time: &str, formats: &[(String, Option<u64>)], outcome: &str) -> String {
    let f: Vec<String> = formats.iter().map(|(n, s)| format!("{n}={}", s.map(|s| s.to_string()).unwrap_or_else(|| "-".into()))).collect();
    format!("{time} drop formats=[{}] {outcome}", f.join(", "))
}

/// Append `line` to `drop.log` in `dir`. A log past [`LOG_MAX`] becomes `drop.log.1` (the one before it goes).
pub fn append_log(dir: &Path, line: &str) {
    use std::io::Write;
    let path = dir.join(LOG_FILE);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::rename(&path, dir.join(format!("{LOG_FILE}.1")));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{descriptor, group};
    use super::*;

    /// A Windows path as the platform spells it: off Windows `\` is no separator, so `C:\a\b` would be one file name.
    fn native(s: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(s)
        } else {
            PathBuf::from(s.strip_prefix("C:").unwrap_or(s).replace('\\', "/"))
        }
    }

    #[test]
    fn a_descriptor_list_is_read_and_a_cut_one_is_not_trusted() {
        let g = group(&[descriptor("그림 1.png", Some(5_000_000_000), false), descriptor("sub", None, true)]);
        let d = descriptors(&g);
        assert_eq!(d, vec![Descriptor { name: "그림 1.png".into(), size: Some(5_000_000_000), dir: false }, Descriptor { name: "sub".into(), size: None, dir: true }]);
        // The count says three, the buffer holds one and a half.
        let mut cut = group(&[descriptor("a.jpg", None, false)]);
        cut[0] = 3;
        cut.extend_from_slice(&[0; 100]);
        assert_eq!(descriptors(&cut).len(), 1);
        assert!(descriptors(&[]).is_empty() && descriptors(&[1, 0]).is_empty());
        // A count in the billions reads what is there, no more.
        assert!(descriptors(&u32::MAX.to_le_bytes()).is_empty());
    }

    #[test]
    fn names_and_addresses() {
        assert!(is_shortcut("Some page.URL") && !is_shortcut("a.png"));
        assert_eq!(clean_name("C:\\x\\y/z.png\r\n"), "z.png");
        assert_eq!(wide_text(&[b'h', 0, b't', 0, 0, 0, b'x', 0]), "ht");
        assert_eq!(web_address(" https://a.com/x.jpg?w=1 ").as_deref(), Some("https://a.com/x.jpg?w=1"));
        for bad in ["ftp://a.com/x", "file:///C:/x.png", "data:image/png;base64,AAAA", "https://a.com/a b", "http://", "javascript:alert(1)", "https://a.com/\"x"] {
            assert_eq!(web_address(bad), None, "{bad}");
        }
        let html = "Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000200\r\nSourceURL:https://site.example/page\r\n<html><body><!--StartFragment--><img src=\"https://cdn.example/a.jpg\"></body></html>\0";
        assert_eq!(html_source_url(&html_text(html.as_bytes())).as_deref(), Some("https://site.example/page"));
        assert_eq!(html_source_url("<p>SourceURL:https://x</p>"), None);
    }

    #[test]
    fn the_apps_own_drag_is_known() {
        for u in ["gl://localhost/p/abc", "http://gl.localhost/o/abc", "HTTP://TAURI.LOCALHOST/index.html", "blob:http://tauri.localhost/4b0c", "tauri://localhost/", "blob:tauri://localhost/4b0c"] {
            assert!(is_own_address(u), "{u}");
        }
        for u in ["https://gl.example.com/x", "https://localhost/x", "http://tauri.localhost.evil.com/x", "http://tauri.localhost@evil.com/x", "https://i.pinimg.com/a.jpg"] {
            assert!(!is_own_address(u), "{u}");
        }
        let own = Offer { url: Some("http://gl.localhost/p/1".into()), ..Default::default() };
        assert_eq!(classify(&own), Kind::Nothing);
        // A blob: picture of the page has no address the dispatcher would keep; the tag still gives it away.
        let blob = Offer { html: Some("<img src=\"blob:http://tauri.localhost/1\">".into()), virtual_files: 1, ..Default::default() };
        assert_eq!(classify(&blob), Kind::Nothing);
        let by_source = Offer { html: Some("Version:0.9\r\nSourceURL:http://tauri.localhost/index.html\r\n<img src=\"data:image/png;base64,AA\">".into()), virtual_files: 1, ..Default::default() };
        assert_eq!(classify(&by_source), Kind::Nothing);
        assert!(is_own_drag_path(&native("C:\\Users\\x\\AppData\\Local\\Temp\\gleanash-plain\\1a2b\\drag\\p1\\pose.jpg")));
        assert!(!is_own_drag_path(&native("C:\\Users\\x\\Pictures\\gleanash-plain-notes\\a.jpg")));
    }

    #[test]
    fn a_file_in_the_keep_folder_is_ours_while_the_keep_drag_runs() {
        let keep = native("C:\\Users\\x\\Pictures\\Gleanash");
        let in_keep = native("C:\\Users\\x\\Pictures\\Gleanash\\pose.jpg");
        assert!(under_dir(&in_keep, &keep));
        assert_eq!(under_dir(&native("C:\\Users\\x\\Pictures\\gleanash"), &keep), cfg!(windows)); // (any case, on Windows)
        assert!(under_dir(&in_keep, &native("C:\\Users\\x\\Pictures\\Gleanash\\")));
        assert!(!under_dir(&native("C:\\Users\\x\\Pictures\\Gleanash 2\\pose.jpg"), &keep));
        assert!(!under_dir(&native("C:\\Users\\x\\Pictures\\Other\\pose.jpg"), &keep));
        assert!(!under_dir(&in_keep, &native("")));
        // A picture with an address (as a Firefox drag leaves it) is our own file drop while the keep drag runs.
        let o = Offer { paths: vec![in_keep], url: Some("https://site.example/pose.jpg".into()), ..Default::default() };
        assert_eq!(classify_with(&o, Some(&keep)), Kind::Paths);
        assert_eq!(classify_with(&o, None), Kind::Web);
    }

    #[test]
    fn what_a_drag_is() {
        let img = "<html><!--StartFragment--><img src=\"https://cdn.example/a.jpg\" alt=\"\">";
        // A browser's picture: virtual file, link and html.
        let chrome = Offer { virtual_files: 1, url: Some("https://cdn.example/a.jpg".into()), html: Some(img.into()), ..Default::default() };
        assert_eq!((classify(&chrome), chrome.src().as_deref(), chrome.link().as_deref()), (Kind::Web, Some("https://cdn.example/a.jpg"), Some("https://cdn.example/a.jpg")));
        // A link alone (its .url shortcut does not count as a file), and a picture's address alone.
        assert_eq!(classify(&Offer { url: Some("https://site.example/post/1".into()), ..Default::default() }), Kind::Web);
        assert_eq!(classify(&Offer { html: Some(img.into()), ..Default::default() }), Kind::Web);
        // Selected text and nothing else.
        assert_eq!(classify(&Offer { html: Some("<p>hello</p>".into()), ..Default::default() }), Kind::Nothing);
        assert_eq!(classify(&Offer::default()), Kind::Nothing);
        // Virtual files alone (a zip folder, a mail attachment) are taken too.
        assert_eq!(classify(&Offer { virtual_files: 2, ..Default::default() }), Kind::Web);
        // Explorer: paths, whatever else came.
        let p = native;
        assert_eq!(classify(&Offer { paths: vec![p("C:\\a.jpg"), p("C:\\b.jpg")], ..Default::default() }), Kind::Paths);
        assert_eq!(classify(&Offer { paths: vec![p("C:\\a.jpg")], ..Default::default() }), Kind::Paths);
        // Firefox: one picture file and where it came from.
        let ff = Offer { paths: vec![p("C:\\Temp\\a.jpg")], url: Some("https://site.example/a.jpg".into()), ..Default::default() };
        assert_eq!(classify(&ff), Kind::Web);
        let doc = Offer { paths: vec![p("C:\\Temp\\a.pdf")], url: Some("https://site.example/a.pdf".into()), ..Default::default() };
        assert_eq!(classify(&doc), Kind::Paths);
        let own_file = Offer { paths: vec![p("C:\\Temp\\gleanash-plain\\k\\drag\\1\\a.jpg")], url: Some("https://site.example/a.jpg".into()), ..Default::default() };
        assert_eq!(classify(&own_file), Kind::Paths);
    }

    #[test]
    fn the_stash_gives_a_drop_once_and_forgets_it() {
        let s = Arc::new(Stash::default());
        let (t, view) = s.put(WebDrop { files: vec![("a.png".into(), vec![1, 2, 3])], url: Some("https://x.example/p".into()), src: None });
        assert_eq!(view, serde_json::json!({"token": t, "count": 1, "names": ["a.png"], "url": "https://x.example/p", "src": null}));
        assert_eq!(s.len(), 1);
        let d = s.take(&t, Instant::now()).expect("there");
        assert_eq!((d.files[0].1.clone(), d.url.as_deref()), (vec![1, 2, 3], Some("https://x.example/p")));
        assert!(s.take(&t, Instant::now()).is_none(), "only once");
        assert!(s.take("wd-nope", Instant::now()).is_none());
        // Asked for after the time is over: gone, and the page never sees the bytes.
        let (t2, _) = s.put(WebDrop::default());
        assert!(s.take(&t2, Instant::now() + KEEP + Duration::from_secs(1)).is_none());
        assert!(s.is_empty());
        // The view has no bytes.
        let v = WebDrop { files: vec![("a.png".into(), vec![9; 10]), ("b.png".into(), vec![])], url: None, src: Some("https://x.example/a.png".into()) }.view("wd-1");
        assert_eq!(v, serde_json::json!({"token": "wd-1", "count": 2, "names": ["a.png", "b.png"], "url": null, "src": "https://x.example/a.png"}));
    }

    #[test]
    fn the_log_line_has_names_and_sizes_only() {
        let l = log_line("2026-12-09T13:00:00", &[("FileGroupDescriptorW".into(), Some(596)), ("FileContents[0]".into(), Some(42_000)), ("CF_HDROP".into(), None)], "web files=1 bytes=42000 url=y src=y");
        assert_eq!(l, "2026-12-09T13:00:00 drop formats=[FileGroupDescriptorW=596, FileContents[0]=42000, CF_HDROP=-] web files=1 bytes=42000 url=y src=y");
        let dir = std::env::temp_dir().join(format!("gl-droplog-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        append_log(&dir, "one");
        append_log(&dir, "two");
        assert_eq!(std::fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "one\ntwo\n");
        append_log(&dir, &"x".repeat(LOG_MAX as usize + 1));
        append_log(&dir, "after");
        assert_eq!(std::fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "after\n");
        assert!(std::fs::metadata(dir.join(format!("{LOG_FILE}.1"))).unwrap().len() > LOG_MAX);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Builders of the byte blocks a drag carries (tests of this file and of `win::drop_target`).
#[cfg(test)]
pub(crate) mod testing {
    /// One `FILEDESCRIPTORW`.
    pub fn descriptor(name: &str, size: Option<u64>, dir: bool) -> Vec<u8> {
        let mut d = vec![0u8; 592];
        let flags: u32 = if size.is_some() { 0x40 | 0x04 } else { 0 };
        d[0..4].copy_from_slice(&flags.to_le_bytes());
        d[56..60].copy_from_slice(&(if dir { 0x10u32 } else { 0x80 }).to_le_bytes());
        let s = size.unwrap_or(0);
        d[64..68].copy_from_slice(&((s >> 32) as u32).to_le_bytes());
        d[68..72].copy_from_slice(&(s as u32).to_le_bytes());
        for (i, u) in name.encode_utf16().enumerate() {
            d[72 + i * 2..74 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        d
    }

    pub fn group(items: &[Vec<u8>]) -> Vec<u8> {
        let mut g = (items.len() as u32).to_le_bytes().to_vec();
        for i in items {
            g.extend_from_slice(i);
        }
        g
    }
}
