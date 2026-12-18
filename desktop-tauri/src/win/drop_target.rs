//! The window's own OLE drop target.
//!
//! Tauri's drop handler (wry `webview2/drag_drop.rs`) takes `CF_HDROP` only: a picture dragged out of Chrome or Edge
//! carries no file path but a virtual file (`FileGroupDescriptorW` + `FileContents`), an address and the HTML of the
//! picture, so wry refuses it. The window is made with `disable_drag_drop_handler()`; this module does what wry's
//! `DragDropController` does (`RevokeDragDrop` then `RegisterDragDrop` on every child window of the webview's
//! container, `SetAllowExternalDrop(false)` before, revoked while the windows still exist) with a target that also reads
//! those formats.
//!
//! What a drag is and what the page gets of it is decided in `crate::webdrop`; this file only talks to OLE.

use crate::webdrop::{self, Descriptor, Kind, Offer, WebDrop};
use std::cell::Cell;
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use windows::core::{implement, Ref, Result as WResult, BOOL, PCWSTR};
use windows::Win32::Foundation::{DRAGDROP_E_INVALIDHWND, HGLOBAL, HWND, LPARAM, LRESULT, POINT, POINTL, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject, IStream, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM};
use windows::Win32::System::DataExchange::{GetClipboardFormatNameW, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DefSubclassProc, DragQueryFileW, IShellItemArray, RemoveWindowSubclass, SHCreateShellItemArrayFromDataObject, SetWindowSubclass, HDROP, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, IsChild, WM_DESTROY};

/// What the window's targets tell the shell.
#[derive(Clone, Debug)]
pub enum Event {
    /// A drag the shell takes came over the window. `paths`: the files with a path (Explorer; Firefox's temp file);
    /// `web`: the bytes and addresses of a browser's picture will come with the drop.
    Enter { paths: Vec<PathBuf>, web: bool },
    /// The drag moved over the window (client coordinates, physical pixels), after an accepted `Enter`. The shell
    /// passes it on only during our own drag out (`own_drag`).
    Over { x: f64, y: f64 },
    /// The drag went away without a drop.
    Leave,
    Drop(Dropped),
}

/// A drop: client coordinates (physical pixels) like Tauri's drop event.
#[derive(Clone, Debug, Default)]
pub struct Dropped {
    pub paths: Vec<PathBuf>,
    /// `Some`: a browser's picture (or link, or virtual files): the bytes and addresses; `paths` is empty then.
    pub web: Option<WebDrop>,
    pub x: f64,
    pub y: f64,
    /// Every format the data object listed with its size (`None`: not read), for the diagnostic line.
    pub formats: Vec<(String, Option<u64>)>,
    /// Virtual files left out (too big, or not readable).
    pub skipped: usize,
}

/// Formats registered by name.
struct Names {
    descriptor: u16,
    contents: u16,
    url: u16,
    html: u16,
}

fn names() -> &'static Names {
    static N: OnceLock<Names> = OnceLock::new();
    N.get_or_init(|| {
        let reg = |s: &str| {
            let w: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
            unsafe { RegisterClipboardFormatW(PCWSTR(w.as_ptr())) as u16 }
        };
        Names { descriptor: reg("FileGroupDescriptorW"), contents: reg("FileContents"), url: reg("UniformResourceLocatorW"), html: reg("HTML Format") }
    })
}

fn fmt(cf: u16, lindex: i32, tymed: u32) -> FORMATETC {
    FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex, tymed }
}

/// The name of a clipboard format: the standard ones by their `CF_` name, a registered one by its name.
fn format_name(cf: u16) -> String {
    let std = match cf {
        1 => "CF_TEXT",
        2 => "CF_BITMAP",
        3 => "CF_METAFILEPICT",
        7 => "CF_OEMTEXT",
        8 => "CF_DIB",
        9 => "CF_PALETTE",
        13 => "CF_UNICODETEXT",
        14 => "CF_ENHMETAFILE",
        15 => "CF_HDROP",
        16 => "CF_LOCALE",
        17 => "CF_DIBV5",
        _ => "",
    };
    if !std.is_empty() {
        return std.to_string();
    }
    let mut buf = [0u16; 128];
    let n = unsafe { GetClipboardFormatNameW(cf as u32, &mut buf) };
    if n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
    } else {
        format!("format#{cf}")
    }
}

/// The bytes of an `HGLOBAL` medium, `None` when it is bigger than `max`. A size the source gave (`want`) cuts them.
unsafe fn global_bytes(m: &STGMEDIUM, max: u64, want: Option<u64>) -> Option<Vec<u8>> {
    unsafe {
        let h: HGLOBAL = m.u.hGlobal;
        if h.0.is_null() {
            return None;
        }
        let mut n = GlobalSize(h);
        if n as u64 > max {
            return None;
        }
        let p = GlobalLock(h) as *const u8;
        if p.is_null() {
            return None;
        }
        if let Some(w) = want {
            n = n.min(w as usize);
        }
        let v = std::slice::from_raw_parts(p, n).to_vec();
        let _ = GlobalUnlock(h);
        Some(v)
    }
}

/// An `IStream` medium read from its start; `None` when it holds more than `max`.
unsafe fn stream_bytes(s: &IStream, max: u64) -> Option<Vec<u8>> {
    unsafe {
        // (some sources hand out the stream at its end)
        let _ = s.Seek(0, STREAM_SEEK_SET, None);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 64 << 10];
        loop {
            let mut got = 0u32;
            let hr = s.Read(buf.as_mut_ptr() as *mut c_void, buf.len() as u32, Some(&mut got));
            if hr.is_err() {
                return None;
            }
            if got == 0 {
                break;
            }
            out.extend_from_slice(&buf[..got as usize]);
            if out.len() as u64 > max {
                return None;
            }
        }
        Some(out)
    }
}

/// One format of the data object as bytes (`HGLOBAL` or a stream), `None` when it is not there or too big.
unsafe fn read(data: &IDataObject, cf: u16, lindex: i32, max: u64, want: Option<u64>) -> Option<Vec<u8>> {
    unsafe {
        let mut m = data.GetData(&fmt(cf, lindex, (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32)).ok()?;
        let r = if m.tymed == TYMED_HGLOBAL.0 as u32 {
            global_bytes(&m, max, want)
        } else if m.tymed == TYMED_ISTREAM.0 as u32 {
            (*m.u.pstm).as_ref().and_then(|s| stream_bytes(s, max)).map(|mut v| {
                if let Some(w) = want {
                    v.truncate(w as usize);
                }
                v
            })
        } else {
            None
        };
        ReleaseStgMedium(&mut m);
        r
    }
}

/// The file-system paths of the drag: `CF_HDROP`, else the shell item array (Explorer cannot build `CF_HDROP` for a
/// path of 260 characters or more; wry's `iterate_filenames`).
unsafe fn read_paths(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let mut out = vec![];
        if let Ok(mut m) = data.GetData(&fmt(CF_HDROP.0, -1, TYMED_HGLOBAL.0 as u32)) {
            let hdrop = HDROP(m.u.hGlobal.0 as _);
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(hdrop, i, Some(&mut buf));
                out.push(OsString::from_wide(&buf[..len]).into());
            }
            ReleaseStgMedium(&mut m);
            return out;
        }
        if let Ok(items) = SHCreateShellItemArrayFromDataObject::<_, IShellItemArray>(data) {
            for i in 0..items.GetCount().unwrap_or(0) {
                // (fails for an item with no file-system path: a virtual or device item)
                let Ok(item) = items.GetItemAt(i) else { continue };
                let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH) else { continue };
                out.push(OsString::from_wide(name.as_wide()).into());
                CoTaskMemFree(Some(name.0 as _));
            }
        }
        out
    }
}

/// What the data object offers, from the small formats only (no file bytes).
struct Seen {
    offer: Offer,
    descriptors: Vec<Descriptor>,
}

unsafe fn read_offer(data: &IDataObject) -> Seen {
    unsafe {
        let n = names();
        let paths = read_paths(data);
        let descriptors = read(data, n.descriptor, -1, 1 << 20, None).map(|b| webdrop::descriptors(&b)).unwrap_or_default();
        let url = read(data, n.url, -1, 64 << 10, None).map(|b| webdrop::wide_text(&b)).filter(|s| !s.trim().is_empty());
        let html = read(data, n.html, -1, webdrop::MAX_HTML as u64, None).map(|b| webdrop::html_text(&b)).filter(|s| !s.is_empty());
        let virtual_files = descriptors.iter().filter(|d| !d.dir && !webdrop::is_shortcut(&d.name)).count();
        Seen { offer: Offer { paths, virtual_files, url, html }, descriptors }
    }
}

/// Every format the data object lists, with its size when it is a plain `HGLOBAL` (a bitmap is not read for its size).
/// `FileContents` is left out: the files' own sizes are added when they are read.
unsafe fn list_formats(data: &IDataObject) -> Vec<(String, Option<u64>)> {
    unsafe {
        let mut out: Vec<(String, Option<u64>)> = vec![];
        let Ok(e) = data.EnumFormatEtc(DATADIR_GET.0 as u32) else { return out };
        let contents = names().contents;
        let mut seen: Vec<u16> = vec![];
        for _ in 0..64 {
            let mut one = [FORMATETC::default()];
            let mut got = 0u32;
            if e.Next(&mut one, Some(&mut got)).0 != 0 || got == 0 {
                break;
            }
            let f = one[0];
            if f.cfFormat == contents || seen.contains(&f.cfFormat) {
                continue;
            }
            seen.push(f.cfFormat);
            let heavy = matches!(f.cfFormat, 2 | 3 | 8 | 9 | 14 | 17);
            let size = if heavy || f.tymed & TYMED_HGLOBAL.0 as u32 == 0 {
                None
            } else {
                data.GetData(&FORMATETC { tymed: TYMED_HGLOBAL.0 as u32, ptd: std::ptr::null_mut(), ..f }).ok().map(|mut m| {
                    let n = if m.tymed == TYMED_HGLOBAL.0 as u32 { GlobalSize(m.u.hGlobal) as u64 } else { 0 };
                    ReleaseStgMedium(&mut m);
                    n
                })
            };
            out.push((format_name(f.cfFormat), size));
        }
        out
    }
}

/// The drop: what the shell makes of the data object, with the bytes of a browser's picture read.
unsafe fn read_drop(data: &IDataObject, own_keep: Option<&Path>) -> Dropped {
    unsafe {
        let mut formats = list_formats(data);
        let seen = read_offer(data);
        let o = &seen.offer;
        let mut d = Dropped { formats: vec![], ..Default::default() };
        match webdrop::classify_with(o, own_keep) {
            Kind::Nothing => {}
            Kind::Paths => d.paths = o.paths.clone(),
            Kind::Web => {
                let mut files: Vec<(String, Vec<u8>)> = vec![];
                // Firefox: the picture is a file in the temp folder.
                if let [p] = o.paths.as_slice() {
                    if std::fs::metadata(p).is_ok_and(|m| m.len() <= webdrop::MAX_FILE) {
                        if let Ok(b) = std::fs::read(p) {
                            formats.push(("file(Firefox)".into(), Some(b.len() as u64)));
                            files.push((webdrop::clean_name(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), b));
                        }
                    }
                }
                if files.is_empty() {
                    let mut total = 0u64;
                    for (i, f) in seen.descriptors.iter().enumerate() {
                        if f.dir || webdrop::is_shortcut(&f.name) {
                            continue;
                        }
                        let left = webdrop::MAX_TOTAL.saturating_sub(total).min(webdrop::MAX_FILE);
                        // A size the source names that is over the limit is not even asked for.
                        let bytes = if f.size.is_some_and(|s| s > left) { None } else { read(data, names().contents, i as i32, left, f.size) };
                        match bytes {
                            Some(b) => {
                                total += b.len() as u64;
                                formats.push((format!("FileContents[{i}]"), Some(b.len() as u64)));
                                files.push((webdrop::clean_name(&f.name), b));
                            }
                            None => {
                                formats.push((format!("FileContents[{i}]"), None));
                                d.skipped += 1;
                            }
                        }
                    }
                }
                let w = WebDrop { files, url: o.link(), src: o.src() };
                // Nothing came that can be used (a file too big and no address): no drop.
                if !(w.files.is_empty() && w.url.is_none() && w.src.is_none()) {
                    d.web = Some(w);
                }
            }
        }
        d.formats = formats;
        d
    }
}

/// One window of the webview. Several of them are registered; OLE picks the one under the pointer.
#[implement(IDropTarget)]
struct Target {
    hwnd: HWND,
    // Weak on purpose (as wry's): a revoke can fail on a window of the browser process and the target then lives on;
    // it must not keep the handler (and what that holds) alive with it.
    handler: Weak<dyn Fn(Event)>,
    /// The keep folder of this app's own drag out while one runs (`None` otherwise), held weakly like `handler`.
    own_keep: Weak<dyn Fn() -> Option<PathBuf>>,
    effect: Cell<DROPEFFECT>,
    entered: Cell<bool>,
}

impl Target {
    fn new(hwnd: HWND, handler: Weak<dyn Fn(Event)>, own_keep: Weak<dyn Fn() -> Option<PathBuf>>) -> Target {
        Target { hwnd, handler, own_keep, effect: Cell::new(DROPEFFECT_NONE), entered: Cell::new(false) }
    }
}

impl Target_Impl {
    fn emit(&self, e: Event) {
        if let Some(h) = self.handler.upgrade() {
            h(e);
        }
    }

    fn keep(&self) -> Option<PathBuf> {
        self.own_keep.upgrade().and_then(|f| f())
    }

    fn client(&self, pt: &POINTL) -> (f64, f64) {
        let mut p = POINT { x: pt.x, y: pt.y };
        let _ = unsafe { ScreenToClient(self.hwnd, &mut p) };
        (p.x as f64, p.y as f64)
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, pdataobj: Ref<IDataObject>, _key: MODIFIERKEYS_FLAGS, _pt: &POINTL, pdweffect: *mut DROPEFFECT) -> WResult<()> {
        // The state of the drag before is gone.
        self.entered.set(false);
        self.effect.set(DROPEFFECT_NONE);
        let keep = self.keep();
        let kind = pdataobj.as_ref().map(|data| {
            let seen = unsafe { read_offer(data) };
            (webdrop::classify_with(&seen.offer, keep.as_deref()), seen.offer.paths)
        });
        let Some((kind, paths)) = kind.filter(|(k, _)| *k != Kind::Nothing) else {
            unsafe { *pdweffect = DROPEFFECT_NONE };
            return Ok(());
        };
        self.entered.set(true);
        self.effect.set(DROPEFFECT_COPY);
        self.emit(Event::Enter { paths, web: kind == Kind::Web });
        unsafe { *pdweffect = DROPEFFECT_COPY };
        Ok(())
    }

    fn DragOver(&self, _key: MODIFIERKEYS_FLAGS, pt: &POINTL, pdweffect: *mut DROPEFFECT) -> WResult<()> {
        unsafe { *pdweffect = self.effect.get() };
        if self.entered.get() {
            let (x, y) = self.client(pt);
            self.emit(Event::Over { x, y });
        }
        Ok(())
    }

    fn DragLeave(&self) -> WResult<()> {
        if self.entered.replace(false) {
            self.emit(Event::Leave);
        }
        Ok(())
    }

    fn Drop(&self, pdataobj: Ref<IDataObject>, _key: MODIFIERKEYS_FLAGS, pt: &POINTL, pdweffect: *mut DROPEFFECT) -> WResult<()> {
        // (a drop is not followed by `DragLeave`)
        if !self.entered.replace(false) {
            return Ok(());
        }
        let Some(data) = pdataobj.as_ref() else { return Ok(()) };
        let (x, y) = self.client(pt);
        let keep = self.keep();
        let mut d = unsafe { read_drop(data, keep.as_deref()) };
        (d.x, d.y) = (x, y);
        // A copy: the source never deletes what it dragged (a move of a browser's picture would be refused anyway).
        unsafe { *pdweffect = DROPEFFECT_COPY };
        self.emit(Event::Drop(d));
        Ok(())
    }
}

/// Live registrations (`test_drop_targets`).
static REGISTERED: AtomicUsize = AtomicUsize::new(0);

/// How many windows have our target right now.
pub fn registered() -> usize {
    REGISTERED.load(Ordering::Relaxed)
}

/// wry's `DragDropController`: the targets on the descendants of the webview's container window.
pub struct Controller {
    /// The webview's container window; the windows the targets sit on are its descendants.
    container: HWND,
    targets: Vec<(HWND, IDropTarget)>,
    /// The only strong reference to the handler (the targets hold weak ones).
    handler: Rc<dyn Fn(Event)>,
    /// The keep folder of this app's own running drag out (the targets hold it weakly).
    own_keep: Rc<dyn Fn() -> Option<PathBuf>>,
}

impl Controller {
    pub fn new(container: HWND, handler: Rc<dyn Fn(Event)>, own_keep: Rc<dyn Fn() -> Option<PathBuf>>) -> Controller {
        let mut c = Controller { container, targets: vec![], handler, own_keep };
        let mut all: Vec<HWND> = vec![];
        unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> BOOL {
            unsafe { (*(l.0 as *mut Vec<HWND>)).push(h) };
            BOOL(1)
        }
        let _ = unsafe { EnumChildWindows(Some(container), Some(collect), LPARAM(&mut all as *mut Vec<HWND> as isize)) };
        for h in all {
            let target: IDropTarget = Target::new(h, Rc::downgrade(&c.handler), Rc::downgrade(&c.own_keep)).into();
            // Revoke what WebView2 (or anyone) registered, then take the window. A window that is not valid is left.
            if unsafe { RevokeDragDrop(h) } != Err(DRAGDROP_E_INVALIDHWND.into()) && unsafe { RegisterDragDrop(h, &target) }.is_ok() {
                REGISTERED.fetch_add(1, Ordering::Relaxed);
                c.targets.push((h, target));
            }
        }
        c
    }
}

impl Drop for Controller {
    /// A registered window must be revoked before it is destroyed, or OLE keeps its reference to the target for good:
    /// this runs while the descendants of the container still exist (from the container's `WM_DESTROY`).
    fn drop(&mut self) {
        for (h, _) in self.targets.drain(..) {
            REGISTERED.fetch_sub(1, Ordering::Relaxed);
            // A window WebView2 destroyed already cannot be revoked, and its handle may have been reused.
            if !unsafe { IsChild(self.container, h) }.as_bool() {
                continue;
            }
            let _ = unsafe { RevokeDragDrop(h) };
        }
    }
}

const SUBCLASS_ID: usize = 0x474c_4454; // "GLDT"

unsafe extern "system" fn container_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, data: usize) -> LRESULT {
    unsafe {
        if msg == WM_DESTROY && data != 0 {
            let _ = RemoveWindowSubclass(hwnd, Some(container_proc), SUBCLASS_ID);
            drop(Box::from_raw(data as *mut Controller));
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

/// Take the drops of the webview whose container window is `container` (`ICoreWebView2Controller::ParentWindow`). Call
/// on the window's own thread. `own_keep`: the keep folder while this app's own drag out runs (`None` otherwise).
/// The targets go when the container is destroyed. Returns how many windows got one.
pub fn attach(container: isize, own_keep: impl Fn() -> Option<PathBuf> + 'static, handler: impl Fn(Event) + 'static) -> usize {
    let hwnd = HWND(container as *mut c_void);
    let c = Box::new(Controller::new(hwnd, Rc::new(handler), Rc::new(own_keep)));
    let n = c.targets.len();
    let p = Box::into_raw(c);
    if !unsafe { SetWindowSubclass(hwnd, Some(container_proc), SUBCLASS_ID, p as usize) }.as_bool() {
        drop(unsafe { Box::from_raw(p) });
        return 0;
    }
    n
}

#[cfg(test)]
mod tests;
