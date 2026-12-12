//! The window's drop target on macOS.
//!
//! The Windows shell has its own OLE `IDropTarget` (`win::drop_target`); this is its Mac counterpart. The page's
//! contract is the same (`gl:shell` events `drag` / `drop`, the bytes of a browser's picture stay in the shell under a
//! token); what a drag is is decided in [`crate::webdrop`] by the same rules. Only the platform side differs.
//!
//! **Where the drag is taken.** The window is made with `disable_drag_drop_handler()`, so wry's `WryWebView` (a
//! `WKWebView` subclass) answers every `NSDraggingDestination` call with `super`: WebKit's own handling (the page's
//! `dragenter`/`drop` events, in-page drags such as moving cards). We replace the four methods of that class
//! (`draggingEntered:`, `draggingUpdated:`, `draggingExited:`, `performDragOperation:`) with ones that decide per drag:
//!
//! - a drag whose source is in this process (`draggingSource` not nil: a card or an image of the page, an embedded
//!   player, our own drag out) is **not ours**: the original method runs, so the page's own drags work as before;
//! - a drag from outside that the shell takes ([`webdrop::classify`] says `Paths` or `Web`) is answered with `Copy` and
//!   handled here; the page gets no DOM drag events from it, only the shell's, as on Windows;
//! - anything else from outside (selected text, ...) goes to the original method too.
//!
//! No transparent overlay view: AppKit finds the destination through hit testing, which an overlay that lets the
//! mouse through cannot take part in.
//!
//! **What a drag carries on the Mac** and the order the shell takes it in (the same as `webdrop::classify`):
//!
//! 1. file URLs (`public.file-url`: Finder; several): the paths. One picture file with an address next to it is a
//!    browser's picture (Firefox) and is read at once, as on Windows.
//! 2. file promises (`NSFilePromiseReceiver`: Safari, Chrome and others for a dragged picture): received into a folder of
//!    the app's temp dir (the container's, in the sandbox), read, deleted; the page gets the bytes' token.
//! 3. an address (`public.url`; or an `http(s)` text) and HTML (`public.html`, its first `<img src>`).
//!
//! **Access in the sandbox.** A file the person dropped is readable for the time of the drop only (forums 729485,
//! 749094). The page imports the paths a little later, so in the sandbox the shell takes the
//! files into `<tmp>/gleanash-drop/<id>/` inside the drop: `clonefile` (APFS, no data copied) when it can, else the file
//! is opened inside the drop and copied from that handle by a thread (an open handle keeps working). The page gets the
//! copies' paths. Outside the sandbox (a plain run) the paths are given as they are.

use crate::webdrop::{self, Kind, Offer, WebDrop};
use block2::RcBlock;
use objc2::ffi;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSString};
use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// What the window's target tells the shell (the Windows one's events, without `Over`: the Mac's own drag out
/// has its source in this process and is left to WebKit).
#[derive(Clone, Debug)]
pub enum Event {
    /// A drag the shell takes came over the window.
    Enter { paths: Vec<PathBuf>, web: bool },
    /// The drag went away without a drop.
    Leave,
    Drop(Dropped),
}

/// A drop: client coordinates in physical pixels (like Tauri's and the Windows target's), top left origin.
#[derive(Clone, Debug, Default)]
pub struct Dropped {
    pub paths: Vec<PathBuf>,
    /// `Some`: a browser's picture, promised files or an address; `paths` is empty then.
    pub web: Option<WebDrop>,
    pub x: f64,
    pub y: f64,
    /// Every pasteboard type the drag listed, with the size where it was read (`None`: not read), for the diagnostic line.
    pub formats: Vec<(String, Option<u64>)>,
    /// Promised or dropped files left out (too big, not received).
    pub skipped: usize,
}

type Handler = Arc<dyn Fn(Event) + Send + Sync>;

static HANDLER: Mutex<Option<Handler>> = Mutex::new(None);
/// The one webview whose drags are looked at (its address; compared, never used as a pointer).
static VIEW: AtomicUsize = AtomicUsize::new(0);
/// The drag that is going on is taken by the shell (set by `draggingEntered:`).
static TAKEN: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit(e: Event) {
    let h = lock(&HANDLER).clone();
    if let Some(h) = h {
        h(e);
    }
}

/// `NSDragOperationCopy`.
const COPY: usize = 1;

// ------------------------------------------------------------------ AppKit helpers (raw messages: no feature of
// objc2-app-kit beyond what the build has)

fn class(name: &CStr) -> Option<&'static AnyClass> {
    AnyClass::get(name)
}

fn as_object(c: &AnyClass) -> &AnyObject {
    // SAFETY: a class is an object (`id`).
    unsafe { &*(c as *const AnyClass as *const AnyObject) }
}

unsafe fn ns_to_string(o: &AnyObject) -> Option<String> {
    unsafe {
        let p: *const c_char = msg_send![o, UTF8String];
        (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
    }
}

unsafe fn array_items(a: &AnyObject) -> Vec<Retained<AnyObject>> {
    unsafe {
        let n: usize = msg_send![a, count];
        (0..n).filter_map(|i| msg_send![a, objectAtIndex: i]).collect()
    }
}

unsafe fn pb_string(pb: &AnyObject, ty: &str) -> Option<String> {
    unsafe {
        let t = NSString::from_str(ty);
        let s: Option<Retained<AnyObject>> = msg_send![pb, stringForType: &*t];
        s.and_then(|s| ns_to_string(&s))
    }
}

/// The objects of `cls` the pasteboard can make (`readObjectsForClasses:options:`).
unsafe fn pb_objects(pb: &AnyObject, cls: &AnyClass) -> Vec<Retained<AnyObject>> {
    unsafe {
        let Some(ac) = class(c"NSArray") else { return vec![] };
        let classes: Option<Retained<AnyObject>> = msg_send![ac, arrayWithObject: as_object(cls)];
        let Some(classes) = classes else { return vec![] };
        let r: Option<Retained<AnyObject>> = msg_send![pb, readObjectsForClasses: &*classes, options: None::<&AnyObject>];
        r.map(|a| array_items(&a)).unwrap_or_default()
    }
}

unsafe fn file_url(p: &Path) -> Option<Retained<AnyObject>> {
    unsafe {
        let s = NSString::from_str(&p.to_string_lossy());
        msg_send![class(c"NSURL")?, fileURLWithPath: &*s]
    }
}

/// The path of a file `NSURL`: `filePathURL` resolves a file reference URL (`file:///.file/id=…`).
unsafe fn url_path(u: &AnyObject) -> Option<PathBuf> {
    unsafe {
        let f: Option<Retained<AnyObject>> = msg_send![u, filePathURL];
        let p: Option<Retained<AnyObject>> = f.and_then(|f| msg_send![&*f, path]);
        p.and_then(|p| ns_to_string(&p)).map(PathBuf::from)
    }
}

// ------------------------------------------------------------------ what the pasteboard offers

/// What a drag's pasteboard offers.
struct Seen {
    offer: Offer,
    /// The file promises (one receiver per promised file).
    receivers: Vec<Retained<AnyObject>>,
    formats: Vec<(String, Option<u64>)>,
}

unsafe fn read_offer(pb: &AnyObject) -> Seen {
    unsafe {
        let mut formats: Vec<(String, Option<u64>)> = vec![];
        let types: Option<Retained<AnyObject>> = msg_send![pb, types];
        for t in types.map(|a| array_items(&a)).unwrap_or_default() {
            if let Some(n) = ns_to_string(&t) {
                formats.push((n, None));
            }
        }
        let mut paths: Vec<PathBuf> = vec![];
        for u in class(c"NSURL").map(|c| pb_objects(pb, c)).unwrap_or_default() {
            let is_file: bool = msg_send![&*u, isFileURL];
            if is_file {
                paths.extend(url_path(&u));
            }
        }
        let receivers = class(c"NSFilePromiseReceiver").map(|c| pb_objects(pb, c)).unwrap_or_default();
        let url = pb_string(pb, "public.url").filter(|s| !s.trim().is_empty());
        let html = pb_string(pb, "public.html").map(|h| h.chars().take(webdrop::MAX_HTML).collect::<String>()).filter(|s| !s.is_empty());
        let text = pb_string(pb, "public.utf8-plain-text");
        for (name, v) in [("public.url", &url), ("public.html", &html), ("public.utf8-plain-text", &text)] {
            if let (Some(v), Some(f)) = (v, formats.iter_mut().find(|f| f.0 == name)) {
                f.1 = Some(v.len() as u64);
            }
        }
        // An address in plain text (a link dragged out of an address bar, a text with nothing but an address) is an address.
        let url = url.or_else(|| text.filter(|t| webdrop::web_address(t).is_some()));
        Seen { offer: Offer { paths, virtual_files: receivers.len(), url, html }, receivers, formats }
    }
}

// ------------------------------------------------------------------ the four methods

type DragFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;
type ExitFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
type PerformFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> Bool;

/// The methods `WryWebView` had before they were replaced.
struct Orig {
    entered: Imp,
    updated: Imp,
    exited: Imp,
    perform: Imp,
}

static ORIG: OnceLock<Orig> = OnceLock::new();

/// `draggingEntered:` for a drag the shell takes: `Some(Copy)`. `None`: not ours, the original method answers.
unsafe fn entered_core(info: &AnyObject) -> Option<usize> {
    unsafe {
        TAKEN.store(false, Ordering::SeqCst);
        // A source in this process: the page's own drag (a card, a picture, a player) or our drag out.
        let src: *mut AnyObject = msg_send![info, draggingSource];
        if !src.is_null() {
            return None;
        }
        let pb: Retained<AnyObject> = msg_send![info, draggingPasteboard];
        let seen = read_offer(&pb);
        let kind = webdrop::classify(&seen.offer);
        if kind == Kind::Nothing {
            return None;
        }
        TAKEN.store(true, Ordering::SeqCst);
        emit(Event::Enter { paths: seen.offer.paths, web: kind == Kind::Web });
        Some(COPY)
    }
}

/// `draggingUpdated:`: `Some(Copy)` while the drag is ours.
fn updated_core() -> Option<usize> {
    TAKEN.load(Ordering::SeqCst).then_some(COPY)
}

/// `draggingExited:`: true when the drag was ours (the original method must not hear of it: it never heard of its start).
fn exited_core() -> bool {
    let ours = TAKEN.swap(false, Ordering::SeqCst);
    if ours {
        emit(Event::Leave);
    }
    ours
}

/// The point of the drop in the page's physical pixels (top left origin).
unsafe fn drop_point(view: &AnyObject, info: &AnyObject) -> (f64, f64) {
    unsafe {
        let loc: NSPoint = msg_send![info, draggingLocation];
        let p: NSPoint = msg_send![view, convertPoint: loc, fromView: None::<&AnyObject>];
        let flipped: bool = msg_send![view, isFlipped];
        let b: NSRect = msg_send![view, bounds];
        let y = if flipped { p.y } else { b.size.height - p.y };
        let win: Option<Retained<AnyObject>> = msg_send![view, window];
        let scale = match win {
            Some(w) => {
                let s: f64 = msg_send![&*w, backingScaleFactor];
                if s > 0.0 {
                    s
                } else {
                    1.0
                }
            }
            None => 1.0,
        };
        (p.x * scale, y * scale)
    }
}

/// `performDragOperation:` for a drag that is ours: `Some(true)`. `None`: not ours.
///
/// Everything that needs the sandbox's right to read a dropped file happens in here: the files are opened or cloned
/// ([`stage`]), the promises are asked for and the picture file of Firefox is read. What takes time (the copy from an
/// open handle, the promised files arriving) goes on in a thread and ends in the `Drop` event.
unsafe fn perform_core(view: &AnyObject, info: &AnyObject) -> Option<bool> {
    unsafe {
        if !TAKEN.swap(false, Ordering::SeqCst) {
            return None;
        }
        let (x, y) = drop_point(view, info);
        let pb: Retained<AnyObject> = msg_send![info, draggingPasteboard];
        let Seen { offer, receivers, formats } = read_offer(&pb);
        let mut d = Dropped { x, y, formats, ..Default::default() };
        match webdrop::classify(&offer) {
            Kind::Nothing => emit(Event::Drop(d)),
            Kind::Paths => {
                if must_stage() {
                    let st = stage(&offer.paths, &stage_root());
                    d.formats.push((format!("staged(clone={} handle={} tree={})", st.cloned, st.pending.len(), st.copied), None));
                    d.skipped = st.failed;
                    d.paths = st.ready;
                    let pending = st.pending;
                    if pending.is_empty() {
                        emit(Event::Drop(d));
                    } else {
                        // (a thread: the copy of a file that cannot be cloned may be long; the open handle keeps the right to read)
                        let _ = std::thread::Builder::new().name("mac-drop-copy".into()).spawn(move || {
                            for c in pending {
                                if copy_handle(c.src, &c.dst).is_err() {
                                    d.paths.retain(|p| *p != c.dst);
                                    d.skipped += 1;
                                }
                            }
                            emit(Event::Drop(d));
                        });
                    }
                } else {
                    d.paths = offer.paths;
                    emit(Event::Drop(d));
                }
            }
            Kind::Web => {
                let mut files: Vec<(String, Vec<u8>)> = vec![];
                // Firefox: the picture is one file and its address comes next to it.
                if let [p] = offer.paths.as_slice() {
                    if std::fs::metadata(p).is_ok_and(|m| m.len() <= webdrop::MAX_FILE) {
                        if let Ok(b) = std::fs::read(p) {
                            d.formats.push(("file(picture)".into(), Some(b.len() as u64)));
                            files.push((webdrop::clean_name(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), b));
                        }
                    }
                }
                if files.is_empty() && !receivers.is_empty() {
                    receive_promises(receivers, offer, d);
                } else {
                    d.web = web_of(&offer, files);
                    emit(Event::Drop(d));
                }
            }
        }
        Some(true)
    }
}

/// The web drop of `files` and the addresses of the offer. `None`: nothing came that can be used.
fn web_of(o: &Offer, files: Vec<(String, Vec<u8>)>) -> Option<WebDrop> {
    let w = WebDrop { files, url: o.link(), src: o.src() };
    (!(w.files.is_empty() && w.url.is_none() && w.src.is_none())).then_some(w)
}

// ------------------------------------------------------------------ file promises

/// Where the promised files and the copies of dropped ones are put: `<tmp>/gleanash-drop` (the container's in the sandbox).
fn stage_root() -> PathBuf {
    std::env::temp_dir().join("gleanash-drop")
}

/// A new folder under `root` for one drop.
fn new_stage_dir(root: &Path) -> std::io::Result<PathBuf> {
    purge_old(root);
    let d = root.join(gleanash_store::new_id());
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

/// What a drop left in `root` more than a day ago goes (the page imports its files in minutes; a huge folder in hours).
pub fn purge_old(root: &Path) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    let now = std::time::SystemTime::now();
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age > std::time::Duration::from_secs(24 * 3600));
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// What is left to do when every promise has been answered.
struct Promised {
    left: usize,
    got: Vec<PathBuf>,
    failed: usize,
    /// What the drop ends with, taken by the last answer.
    end: Option<(Offer, Dropped, PathBuf)>,
}

/// One answer of a promise (`None`: it failed). The last one reads the files and ends in the `Drop` event.
fn promise_answered(state: &Mutex<Promised>, path: Option<PathBuf>) {
    let done = {
        let mut s = lock(state);
        match path {
            Some(p) => s.got.push(p),
            None => s.failed += 1,
        }
        s.left = s.left.saturating_sub(1);
        if s.left == 0 {
            s.end.take().map(|(o, d, dir)| (o, d, dir, std::mem::take(&mut s.got), s.failed))
        } else {
            None
        }
    };
    if let Some((offer, d, dir, got, failed)) = done {
        finish_promises(offer, d, &dir, &got, failed);
    }
}

/// The promised files that came (`got`, in `dir`) read, the folder removed, the drop sent.
fn finish_promises(offer: Offer, mut d: Dropped, dir: &Path, got: &[PathBuf], failed: usize) {
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    let mut total = 0u64;
    d.skipped += failed;
    for (i, p) in got.iter().enumerate() {
        let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX);
        let left = webdrop::MAX_TOTAL.saturating_sub(total).min(webdrop::MAX_FILE);
        match if size <= left { std::fs::read(p).ok() } else { None } {
            Some(b) => {
                total += b.len() as u64;
                d.formats.push((format!("promised[{i}]"), Some(b.len() as u64)));
                files.push((webdrop::clean_name(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), b));
            }
            None => {
                d.formats.push((format!("promised[{i}]"), None));
                d.skipped += 1;
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
    d.web = web_of(&offer, files);
    emit(Event::Drop(d));
}

/// Ask for every promised file (AppKit allows it only while `performDragOperation:` runs); the last answer ends in the
/// `Drop` event. A promise AppKit refuses (it raises an exception) or that fails counts as one that did not come: the
/// drop still gives the address.
unsafe fn receive_promises(receivers: Vec<Retained<AnyObject>>, offer: Offer, mut d: Dropped) {
    unsafe {
        let root = stage_root();
        let Ok(dir) = new_stage_dir(&root) else {
            d.web = web_of(&offer, vec![]);
            d.skipped = receivers.len();
            emit(Event::Drop(d));
            return;
        };
        let dest = file_url(&dir);
        let queue: Option<Retained<AnyObject>> = class(c"NSOperationQueue").and_then(|c| msg_send![c, new]);
        let opts: Option<Retained<AnyObject>> = class(c"NSDictionary").and_then(|c| msg_send![c, dictionary]);
        let (Some(dest), Some(queue), Some(opts)) = (dest, queue, opts) else {
            d.web = web_of(&offer, vec![]);
            d.skipped = receivers.len();
            emit(Event::Drop(d));
            return;
        };
        let state = Arc::new(Mutex::new(Promised { left: receivers.len(), got: vec![], failed: 0, end: Some((offer, d, dir)) }));
        for r in &receivers {
            let st = state.clone();
            let block = RcBlock::new(move |url: *mut AnyObject, err: *mut AnyObject| {
                let path = if err.is_null() && !url.is_null() { url_path(&*url) } else { None };
                promise_answered(&st, path);
            });
            let asked = objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                let _: () = msg_send![&**r, receivePromisedFilesAtDestination: &*dest, options: &*opts, operationQueue: &*queue, reader: &*block];
            }));
            if let Err(e) = asked {
                // (the block is not called then)
                eprintln!("drop target: a file promise was refused: {e:?}");
                promise_answered(&state, None);
            }
        }
    }
}

// ------------------------------------------------------------------ files dropped in the sandbox

/// In a sandboxed process the dropped files are readable during the drop only.
pub fn must_stage() -> bool {
    std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some() || std::env::var_os("GLEANASH_DROP_STAGE").is_some()
}

/// A file that could not be cloned: opened inside the drop, copied afterwards.
pub struct Pending {
    src: std::fs::File,
    dst: PathBuf,
}

/// The paths of the dropped items as copies the page can read later.
#[derive(Default)]
pub struct Staged {
    pub ready: Vec<PathBuf>,
    pub pending: Vec<Pending>,
    /// Items cloned (no data copied); folders copied at once (not cloned).
    pub cloned: usize,
    pub copied: usize,
    pub failed: usize,
}

/// `clonefile(2)`: a copy-on-write copy of a file or a whole folder tree, on one APFS volume.
fn clone_item(src: &Path, dst: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let (Ok(s), Ok(d)) = (CString::new(src.as_os_str().as_bytes()), CString::new(dst.as_os_str().as_bytes())) else { return false };
    // SAFETY: two NUL ended paths.
    unsafe { libc::clonefile(s.as_ptr(), d.as_ptr(), 0) == 0 }
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    if std::fs::metadata(src)?.is_dir() {
        std::fs::create_dir_all(dst)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_tree(&e.path(), &dst.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dst).map(|_| ())
    }
}

fn copy_handle(mut src: std::fs::File, dst: &Path) -> std::io::Result<()> {
    let mut out = std::fs::File::create(dst)?;
    std::io::copy(&mut src, &mut out)?;
    Ok(())
}

/// Take `paths` into a new folder of `root`, one folder per item so that names never meet. Call inside the drop.
pub fn stage(paths: &[PathBuf], root: &Path) -> Staged {
    let mut s = Staged::default();
    let Ok(dir) = new_stage_dir(root) else {
        s.failed = paths.len();
        return s;
    };
    for (i, p) in paths.iter().enumerate() {
        let Some(name) = p.file_name() else {
            s.failed += 1;
            continue;
        };
        let slot = dir.join(i.to_string());
        if std::fs::create_dir_all(&slot).is_err() {
            s.failed += 1;
            continue;
        }
        let dst = slot.join(name);
        if clone_item(p, &dst) {
            s.cloned += 1;
            s.ready.push(dst);
        } else if std::fs::metadata(p).is_ok_and(|m| m.is_file()) {
            match std::fs::File::open(p) {
                Ok(f) => {
                    s.ready.push(dst.clone());
                    s.pending.push(Pending { src: f, dst });
                }
                Err(_) => s.failed += 1,
            }
        } else if copy_tree(p, &dst).is_ok() {
            s.copied += 1;
            s.ready.push(dst);
        } else {
            s.failed += 1;
        }
    }
    s
}

// ------------------------------------------------------------------ installing it

unsafe extern "C-unwind" fn entered(this: *mut AnyObject, cmd: Sel, info: *mut AnyObject) -> usize {
    unsafe {
        if this as usize == VIEW.load(Ordering::SeqCst) {
            if let Some(op) = entered_core(&*info) {
                return op;
            }
        }
        let f: DragFn = std::mem::transmute(ORIG.get().expect("installed").entered);
        f(this, cmd, info)
    }
}

unsafe extern "C-unwind" fn updated(this: *mut AnyObject, cmd: Sel, info: *mut AnyObject) -> usize {
    unsafe {
        if this as usize == VIEW.load(Ordering::SeqCst) {
            if let Some(op) = updated_core() {
                return op;
            }
        }
        let f: DragFn = std::mem::transmute(ORIG.get().expect("installed").updated);
        f(this, cmd, info)
    }
}

unsafe extern "C-unwind" fn exited(this: *mut AnyObject, cmd: Sel, info: *mut AnyObject) {
    unsafe {
        if this as usize == VIEW.load(Ordering::SeqCst) && exited_core() {
            return;
        }
        let f: ExitFn = std::mem::transmute(ORIG.get().expect("installed").exited);
        f(this, cmd, info)
    }
}

unsafe extern "C-unwind" fn perform(this: *mut AnyObject, cmd: Sel, info: *mut AnyObject) -> Bool {
    unsafe {
        if this as usize == VIEW.load(Ordering::SeqCst) {
            if let Some(ok) = perform_core(&*this, &*info) {
                return Bool::new(ok);
            }
        }
        let f: PerformFn = std::mem::transmute(ORIG.get().expect("installed").perform);
        f(this, cmd, info)
    }
}

/// Replace `sel` of `cls` (a method the class has itself) by `new`; the one it had. `None`: the class did not have it.
unsafe fn replace(cls: &AnyClass, sel: Sel, new: Imp) -> Option<Imp> {
    unsafe {
        let m = cls.instance_method(sel)?;
        let types = ffi::method_getTypeEncoding(m as *const _ as *const _);
        ffi::class_replaceMethod(cls as *const AnyClass as *mut AnyClass, sel, new, types)
    }
}

/// Take the drags of the webview `webview` (a `WKWebView*`: `PlatformWebview::inner`). Call on the main thread.
/// Returns whether the target is on. The class's four methods are replaced once per process.
pub fn attach(webview: *mut std::ffi::c_void, handler: impl Fn(Event) + Send + Sync + 'static) -> bool {
    let this = webview as *mut AnyObject;
    if this.is_null() {
        return false;
    }
    // SAFETY: `webview` is the live `WKWebView` Tauri gave, and this runs on the main thread.
    unsafe {
        // `[view class]`, not the isa: KVO (wry observes the webview) makes the isa a `NSKVONotifying_…` subclass, and `class`
        // still answers with the class wry defined, the one whose methods are replaced.
        let cls: &AnyClass = {
            let c: *const AnyClass = msg_send![&*this, class];
            &*c
        };
        if ORIG.get().is_none() {
            let (Some(e), Some(u), Some(x), Some(p)) = (
                replace(cls, sel!(draggingEntered:), std::mem::transmute::<DragFn, Imp>(entered)),
                replace(cls, sel!(draggingUpdated:), std::mem::transmute::<DragFn, Imp>(updated)),
                replace(cls, sel!(draggingExited:), std::mem::transmute::<ExitFn, Imp>(exited)),
                replace(cls, sel!(performDragOperation:), std::mem::transmute::<PerformFn, Imp>(perform)),
            ) else {
                eprintln!("drop target: {} has no NSDraggingDestination methods of its own", cls.name().to_string_lossy());
                return false;
            };
            let _ = ORIG.set(Orig { entered: e, updated: u, exited: x, perform: p });
        }
        *lock(&HANDLER) = Some(Arc::new(handler));
        VIEW.store(this as usize, Ordering::SeqCst);
        TAKEN.store(false, Ordering::SeqCst);
        register_types(&*this);
        // What an earlier run staged is not needed any more (nothing of this run is in it yet); a window made again in
        // the same run leaves what the imports under way read.
        static FIRST: AtomicBool = AtomicBool::new(true);
        if FIRST.swap(false, Ordering::SeqCst) {
            let _ = std::fs::remove_dir_all(stage_root());
        } else {
            purge_old(&stage_root());
        }
    }
    true
}

/// Types the view must be registered for for the target to be asked at all: WebKit registers what the page can take;
/// the file promises (Safari, Chrome), file URLs, addresses and HTML are added (`registerForDraggedTypes:` replaces).
const TYPES: [&str; 6] = ["public.file-url", "NSFilenamesPboardType", "public.url", "public.html", "public.utf8-plain-text", "com.apple.pasteboard.promised-file-url"];

unsafe fn register_types(view: &AnyObject) {
    unsafe {
        let Some(arr_cls) = class(c"NSMutableArray") else { return };
        let all: Option<Retained<AnyObject>> = msg_send![arr_cls, array];
        let Some(all) = all else { return };
        let cur: Option<Retained<AnyObject>> = msg_send![view, registeredDraggedTypes];
        for t in cur.map(|a| array_items(&a)).unwrap_or_default() {
            let _: () = msg_send![&*all, addObject: &*t];
        }
        let promise: Option<Retained<AnyObject>> = class(c"NSFilePromiseReceiver").and_then(|c| msg_send![c, readableDraggedTypes]);
        for t in promise.map(|a| array_items(&a)).unwrap_or_default() {
            let _: () = msg_send![&*all, addObject: &*t];
        }
        for t in TYPES {
            let s = NSString::from_str(t);
            let _: () = msg_send![&*all, addObject: &*s];
        }
        let _: () = msg_send![view, registerForDraggedTypes: &*all];
    }
}

/// The target is on (`test_drop_targets`).
pub fn registered() -> usize {
    usize::from(VIEW.load(Ordering::SeqCst) != 0)
}

#[cfg(any(test, debug_assertions))]
mod mock;
#[cfg(test)]
mod tests;

/// Test mode only (`test_mac_drag` of the stdin control): a drag of ours `kind` is run through the **real** webview's
/// `NSDraggingDestination` methods, so the replaced ones answer it as they answer the system's. The `NSDraggingInfo` is a
/// stand-in (the OS delivers no drag without a mouse): `web` (an address and html: the shell takes it), `text` (selected
/// text: the original `WKWebView` method must answer; the stand-in lacks what WebKit asks of a real one, so an exception that
/// names it is the proof that the original was reached), `own` (a source in this process: left to WebKit as well).
/// Call on the main thread.
#[cfg(debug_assertions)]
pub fn selftest(kind: &str) -> serde_json::Value {
    use serde_json::json;
    let view = VIEW.load(Ordering::SeqCst) as *mut AnyObject;
    if view.is_null() {
        return json!({"ok": false, "error": "the drop target is not on"});
    }
    let pb = mock::new_pasteboard();
    match kind {
        "web" => {
            mock::set_string(&pb, "public.url", "https://site.example/test-drag");
            mock::set_string(&pb, "public.html", "<img src=\"https://cdn.example/test-drag.jpg\">");
        }
        // A picture file of the app's temp folder, as Finder would put it: the sandbox run then takes it into `gleanash-drop`.
        "files" => {
            let dir = std::env::temp_dir().join("gleanash-selftest");
            let _ = std::fs::create_dir_all(&dir);
            let f = dir.join(format!("pose-{}.png", gleanash_store::new_id()));
            let mut png = vec![];
            let img = image::RgbImage::from_pixel(24, 16, image::Rgb([200, 90, 30]));
            let _ = image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
            let _ = std::fs::write(&f, png);
            mock::write_files(&pb, &[&f]);
        }
        _ => mock::set_string(&pb, "public.utf8-plain-text", "just some words"),
    }
    mock::MOCK_PB.store(&*pb as *const AnyObject as usize, Ordering::SeqCst);
    let own: Option<Retained<AnyObject>> = (kind == "own").then(|| unsafe { msg_send![class(c"NSObject").unwrap(), new] });
    mock::MOCK_SRC.store(own.as_ref().map_or(0, |o| &**o as *const AnyObject as usize), Ordering::SeqCst);
    let info = mock::mock_info();
    // SAFETY: `view` is the live webview (main thread); messages to it go through its class's methods.
    unsafe {
        let v = &*view;
        let entered = objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
            let op: usize = msg_send![v, draggingEntered: &*info];
            op
        }));
        match entered {
            Err(e) => json!({"ok": true, "taken": false, "original": format!("{e:?}")}),
            Ok(op) => {
                let performed = objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                    let r: Bool = msg_send![v, performDragOperation: &*info];
                    r.as_bool()
                }));
                json!({"ok": true, "taken": TAKEN.load(Ordering::SeqCst) || op == COPY, "operation": op, "performed": performed.ok()})
            }
        }
    }
}
