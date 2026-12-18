//! The target against a data object of our own that carries what Chrome, Firefox and Explorer carry (no window, no
//! mouse): the real COM calls `DragEnter` / `DragOver` / `Drop` of the interface OLE would use.

use super::*;
use crate::webdrop::testing::{descriptor, group};
use std::cell::RefCell;
use std::mem::ManuallyDrop;
use windows::core::HRESULT;
use windows::Win32::Foundation::{DV_E_FORMATETC, E_NOTIMPL, S_OK};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{IAdviseSink, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, STGMEDIUM_0, STREAM_SEEK_END};
use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::SHCreateStdEnumFmtEtc;

#[derive(Clone)]
enum Medium {
    Global(Vec<u8>),
    Stream(Vec<u8>),
    /// A stream whose position is at its end, as some sources hand it out.
    StreamAtEnd(Vec<u8>),
}

#[derive(Clone)]
struct Entry {
    cf: u16,
    lindex: i32,
    medium: Medium,
}

fn global(b: &[u8]) -> HGLOBAL {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, b.len().max(1)).unwrap();
        let p = GlobalLock(h) as *mut u8;
        std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
        let _ = GlobalUnlock(h);
        h
    }
}

#[implement(IDataObject)]
struct Mock {
    entries: Vec<Entry>,
}

#[allow(non_snake_case)]
impl IDataObject_Impl for Mock_Impl {
    fn GetData(&self, f: *const FORMATETC) -> WResult<STGMEDIUM> {
        let f = unsafe { *f };
        let e = self.entries.iter().find(|e| e.cf == f.cfFormat && (f.lindex == -1 || e.lindex == f.lindex)).ok_or(windows::core::Error::from(DV_E_FORMATETC))?;
        let (tymed, u) = match &e.medium {
            Medium::Global(b) => (TYMED_HGLOBAL.0 as u32, STGMEDIUM_0 { hGlobal: global(b) }),
            Medium::Stream(b) | Medium::StreamAtEnd(b) => {
                let s = unsafe { CreateStreamOnHGlobal(global(b), true) }?;
                if matches!(e.medium, Medium::StreamAtEnd(_)) {
                    unsafe { s.Seek(0, STREAM_SEEK_END, None) }?;
                }
                (TYMED_ISTREAM.0 as u32, STGMEDIUM_0 { pstm: ManuallyDrop::new(Some(s)) })
            }
        };
        if f.tymed & tymed == 0 {
            return Err(DV_E_FORMATETC.into());
        }
        Ok(STGMEDIUM { tymed, u, pUnkForRelease: ManuallyDrop::new(None) })
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> WResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT {
        let f = unsafe { *f };
        if self.entries.iter().any(|e| e.cf == f.cfFormat) {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }
    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT {
        E_NOTIMPL
    }
    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> WResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumFormatEtc(&self, _dir: u32) -> WResult<IEnumFORMATETC> {
        let list: Vec<FORMATETC> = self
            .entries
            .iter()
            .map(|e| fmt(e.cf, e.lindex, (if matches!(e.medium, Medium::Global(_)) { TYMED_HGLOBAL.0 } else { TYMED_ISTREAM.0 }) as u32))
            .collect();
        unsafe { SHCreateStdEnumFmtEtc(&list) }
    }
    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> WResult<u32> {
        Err(E_NOTIMPL.into())
    }
    fn DUnadvise(&self, _: u32) -> WResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumDAdvise(&self) -> WResult<IEnumSTATDATA> {
        Err(E_NOTIMPL.into())
    }
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(Some(0)).flat_map(|u| u.to_le_bytes()).collect()
}

/// A `CF_HDROP` block of these paths.
fn hdrop(paths: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 20];
    b[0..4].copy_from_slice(&20u32.to_le_bytes());
    b[16..20].copy_from_slice(&1u32.to_le_bytes()); // fWide
    for p in paths {
        b.extend(p.encode_utf16().flat_map(|u| u.to_le_bytes()));
        b.extend([0, 0]);
    }
    b.extend([0, 0]);
    b
}

fn html(img: &str, source: &str) -> Vec<u8> {
    format!("Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000300\r\nSourceURL:{source}\r\n<html><body><!--StartFragment--><a href=\"{source}\"><img src=\"{img}\" alt=\"\"></a><!--EndFragment--></body></html>\0").into_bytes()
}

fn entry(cf: u16, lindex: i32, medium: Medium) -> Entry {
    Entry { cf, lindex, medium }
}

/// Chrome's picture: descriptor, the bytes, the address, the html.
fn chrome(name: &str, bytes: &[u8], size: Option<u64>, medium: fn(Vec<u8>) -> Medium) -> Vec<Entry> {
    let n = names();
    vec![
        entry(n.descriptor, -1, Medium::Global(group(&[descriptor(name, size, false)]))),
        entry(n.contents, 0, medium(bytes.to_vec())),
        entry(n.url, -1, Medium::Global(utf16z("https://site.example/post/7"))),
        entry(n.html, -1, Medium::Global(html("https://cdn.example/cat.jpg", "https://site.example/post/7"))),
        entry(13, -1, Medium::Global(utf16z("https://site.example/post/7"))),
    ]
}

/// A drag of `entries` over a target and dropped: the effect after the enter, the events.
fn drag(entries: Vec<Entry>) -> (DROPEFFECT, Vec<Event>) {
    drag_with(entries, Rc::new(|| None))
}

/// A drag of `entries` with `own_keep` as the keep folder of a running drag out.
fn drag_with(entries: Vec<Entry>, own_keep: Rc<dyn Fn() -> Option<PathBuf>>) -> (DROPEFFECT, Vec<Event>) {
    let seen: Rc<RefCell<Vec<Event>>> = Default::default();
    let s2 = seen.clone();
    let handler: Rc<dyn Fn(Event)> = Rc::new(move |e| s2.borrow_mut().push(e));
    let target: IDropTarget = Target::new(HWND(std::ptr::null_mut()), Rc::downgrade(&handler), Rc::downgrade(&own_keep)).into();
    let data: IDataObject = Mock { entries }.into();
    let pt = POINTL { x: 10, y: 20 };
    let mut eff = DROPEFFECT(1 | 2);
    unsafe {
        target.DragEnter(&data, MODIFIERKEYS_FLAGS(0), pt, &mut eff).unwrap();
        let entered = eff;
        if eff != DROPEFFECT_NONE {
            target.DragOver(MODIFIERKEYS_FLAGS(0), pt, &mut eff).unwrap();
            assert_eq!(eff, DROPEFFECT_COPY);
            eff = DROPEFFECT(1 | 2);
            target.Drop(&data, MODIFIERKEYS_FLAGS(0), pt, &mut eff).unwrap();
            assert_eq!(eff, DROPEFFECT_COPY, "a copy, never a move of the browser's picture");
        }
        let events = seen.borrow().clone();
        (entered, events)
    }
}

fn dropped(events: &[Event]) -> &Dropped {
    match events.last() {
        Some(Event::Drop(d)) => d,
        other => panic!("no drop: {other:?}"),
    }
}

#[test]
fn a_chrome_picture_comes_with_its_bytes_and_addresses() {
    let jpeg = b"\xff\xd8\xff\xe0 pretend jpeg bytes \xff\xd9".to_vec();
    for medium in [Medium::Global as fn(Vec<u8>) -> Medium, Medium::Stream, Medium::StreamAtEnd] {
        let (eff, ev) = drag(chrome("cat.jpg", &jpeg, Some(jpeg.len() as u64), medium));
        assert_eq!(eff, DROPEFFECT_COPY);
        assert!(matches!(&ev[0], Event::Enter { paths, web: true } if paths.is_empty()), "{:?}", ev[0]);
        let d = dropped(&ev);
        let w = d.web.as_ref().expect("web");
        assert_eq!(w.files, vec![("cat.jpg".to_string(), jpeg.clone())]);
        assert_eq!((w.url.as_deref(), w.src.as_deref()), (Some("https://site.example/post/7"), Some("https://cdn.example/cat.jpg")));
        assert!(d.paths.is_empty() && d.skipped == 0);
        assert_eq!((d.x, d.y), (10.0, 20.0));
        // The diagnostic list: every format's name, sizes, the file's own size, no bytes.
        let by = |n: &str| d.formats.iter().find(|f| f.0 == n).map(|f| f.1);
        assert_eq!(by("FileGroupDescriptorW"), Some(Some(4 + 592)));
        assert_eq!(by("UniformResourceLocatorW"), Some(Some(utf16z("https://site.example/post/7").len() as u64)));
        assert!(by("HTML Format").flatten().is_some() && by("CF_UNICODETEXT").flatten().is_some(), "{:?}", d.formats);
        assert_eq!(by("FileContents[0]"), Some(Some(jpeg.len() as u64)));
    }
}

#[test]
fn a_source_that_says_less_than_it_holds_is_cut_to_what_it_says() {
    // (an HGLOBAL is often a little bigger than the data)
    let (_, ev) = drag(chrome("a.png", b"0123456789", Some(4), Medium::Global));
    assert_eq!(dropped(&ev).web.as_ref().unwrap().files[0].1, b"0123");
}

#[test]
fn a_link_alone_is_an_address_not_a_shortcut_file() {
    let n = names();
    let entries = vec![
        entry(n.descriptor, -1, Medium::Global(group(&[descriptor("A post.url", None, false)]))),
        entry(n.contents, 0, Medium::Global(b"[InternetShortcut]\r\nURL=https://site.example/post/7\r\n".to_vec())),
        entry(n.url, -1, Medium::Global(utf16z("https://site.example/post/7"))),
    ];
    let (eff, ev) = drag(entries);
    assert_eq!(eff, DROPEFFECT_COPY);
    let w = dropped(&ev).web.clone().unwrap();
    assert!(w.files.is_empty(), "the .url file is no picture");
    assert_eq!((w.url.as_deref(), w.src.as_deref()), (Some("https://site.example/post/7"), None));
}

#[test]
fn the_apps_own_picture_is_refused() {
    let n = names();
    for (url, src) in [("http://gl.localhost/p/abc", "http://gl.localhost/p/abc"), ("blob:http://tauri.localhost/1", "blob:http://tauri.localhost/1"), ("http://tauri.localhost/index.html", "data:image/png;base64,AA")] {
        let entries = vec![
            entry(n.descriptor, -1, Medium::Global(group(&[descriptor("abc.jpg", None, false)]))),
            entry(n.contents, 0, Medium::Global(vec![1, 2, 3])),
            entry(n.url, -1, Medium::Global(utf16z(url))),
            entry(n.html, -1, Medium::Global(html(src, "http://tauri.localhost/index.html"))),
        ];
        let (eff, ev) = drag(entries);
        assert_eq!((eff, ev.len()), (DROPEFFECT_NONE, 0), "{url}");
    }
}

#[test]
fn what_is_too_big_is_left_out_and_the_address_stays() {
    let n = names();
    let entries = vec![
        entry(n.descriptor, -1, Medium::Global(group(&[descriptor("huge.png", Some(webdrop::MAX_FILE + 1), false), descriptor("ok.png", Some(3), false)]))),
        entry(n.contents, 0, Medium::Global(vec![9; 8])),
        entry(n.contents, 1, Medium::Global(vec![1, 2, 3])),
        entry(n.url, -1, Medium::Global(utf16z("https://site.example/a"))),
    ];
    let (_, ev) = drag(entries);
    let d = dropped(&ev);
    let w = d.web.as_ref().unwrap();
    assert_eq!(w.files, vec![("ok.png".to_string(), vec![1, 2, 3])]);
    assert_eq!(d.skipped, 1);
    // Only the big one: no file, the address alone.
    let only = vec![
        entry(n.descriptor, -1, Medium::Global(group(&[descriptor("huge.png", Some(webdrop::MAX_FILE + 1), false)]))),
        entry(n.contents, 0, Medium::Global(vec![9; 8])),
        entry(n.url, -1, Medium::Global(utf16z("https://site.example/a"))),
    ];
    let w = dropped(&drag(only).1).web.clone().unwrap();
    assert!(w.files.is_empty() && w.url.as_deref() == Some("https://site.example/a"));
    // Nothing usable at all (the file is too big, no address): no drop event, the page hears nothing.
    let none = vec![entry(n.descriptor, -1, Medium::Global(group(&[descriptor("huge.png", Some(webdrop::MAX_FILE + 1), false)]))), entry(n.contents, 0, Medium::Global(vec![9; 8]))];
    let ev = drag(none).1;
    assert!(matches!(ev.last(), Some(Event::Drop(d)) if d.web.is_none() && d.paths.is_empty()), "{ev:?}");
}

#[test]
fn a_drag_with_only_text_is_refused() {
    let (eff, ev) = drag(vec![entry(13, -1, Medium::Global(utf16z("just words"))), entry(names().html, -1, Medium::Global(b"Version:0.9\r\n<p>words</p>\0".to_vec()))]);
    assert_eq!((eff, ev.len()), (DROPEFFECT_NONE, 0));
}

#[test]
fn explorer_files_are_handed_over_as_paths_as_before() {
    let (eff, ev) = drag(vec![entry(CF_HDROP.0, -1, Medium::Global(hdrop(&["C:\\pics\\a.jpg", "C:\\pics\\b 한글.png"])))]);
    assert_eq!(eff, DROPEFFECT_COPY);
    let want = vec![PathBuf::from("C:\\pics\\a.jpg"), PathBuf::from("C:\\pics\\b 한글.png")];
    assert!(matches!(&ev[0], Event::Enter { paths, web: false } if *paths == want), "{:?}", ev[0]);
    let d = dropped(&ev);
    assert_eq!((d.paths.clone(), d.web.is_none()), (want, true));
    assert!(d.formats.iter().any(|f| f.0 == "CF_HDROP"), "{:?}", d.formats);
}

#[test]
fn a_keep_folder_file_coming_back_during_our_drag_is_a_file_drop() {
    let keep = PathBuf::from("C:\\Users\\x\\Pictures\\Gleanash");
    let file = "C:\\Users\\x\\Pictures\\Gleanash\\pose.png";
    let n = names();
    let entries = || {
        vec![
            entry(CF_HDROP.0, -1, Medium::Global(hdrop(&[file]))),
            entry(n.url, -1, Medium::Global(utf16z("https://site.example/pose.png"))),
        ]
    };
    // With no own drag running, a picture with an address is a browser's.
    let (_, ev) = drag(entries());
    assert!(matches!(&ev[0], Event::Enter { web: true, .. }), "{:?}", ev[0]);
    // While our own drag runs, the same file is ours: handed over as a path, no web drop.
    let k = keep;
    let (eff, ev) = drag_with(entries(), Rc::new(move || Some(k.clone())));
    assert_eq!(eff, DROPEFFECT_COPY);
    assert!(matches!(&ev[0], Event::Enter { paths, web: false } if *paths == [PathBuf::from(file)]), "{:?}", ev[0]);
    let d = dropped(&ev);
    assert!(d.web.is_none() && d.paths == [PathBuf::from(file)]);
}

#[test]
fn a_firefox_picture_is_read_from_its_temp_file() {
    let dir = std::env::temp_dir().join(format!("gl-ff-{}", gleanash_store::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("kitten.png");
    std::fs::write(&file, b"\x89PNG pretend").unwrap();
    let n = names();
    let entries = vec![
        entry(CF_HDROP.0, -1, Medium::Global(hdrop(&[file.to_str().unwrap()]))),
        entry(n.url, -1, Medium::Global(utf16z("https://site.example/kitten.png"))),
        entry(n.html, -1, Medium::Global(html("https://site.example/kitten.png", "https://site.example/"))),
    ];
    let (eff, ev) = drag(entries);
    assert_eq!(eff, DROPEFFECT_COPY);
    assert!(matches!(&ev[0], Event::Enter { web: true, .. }));
    let w = dropped(&ev).web.clone().unwrap();
    assert_eq!(w.files, vec![("kitten.png".to_string(), b"\x89PNG pretend".to_vec())]);
    assert_eq!(w.src.as_deref(), Some("https://site.example/kitten.png"));
    // A document with an address stays a file drop.
    let pdf = dir.join("a.pdf");
    std::fs::write(&pdf, b"%PDF").unwrap();
    let (_, ev) = drag(vec![entry(CF_HDROP.0, -1, Medium::Global(hdrop(&[pdf.to_str().unwrap()]))), entry(n.url, -1, Medium::Global(utf16z("https://site.example/a.pdf")))]);
    assert!(dropped(&ev).web.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_drag_that_leaves_says_so_once() {
    let seen: Rc<RefCell<Vec<Event>>> = Default::default();
    let s2 = seen.clone();
    let handler: Rc<dyn Fn(Event)> = Rc::new(move |e| s2.borrow_mut().push(e));
    let own_keep: Rc<dyn Fn() -> Option<PathBuf>> = Rc::new(|| None);
    let target: IDropTarget = Target::new(HWND(std::ptr::null_mut()), Rc::downgrade(&handler), Rc::downgrade(&own_keep)).into();
    let accepted: IDataObject = Mock { entries: vec![entry(CF_HDROP.0, -1, Medium::Global(hdrop(&["C:\\a.jpg"])))] }.into();
    let refused: IDataObject = Mock { entries: vec![entry(13, -1, Medium::Global(utf16z("x")))] }.into();
    let mut eff = DROPEFFECT_NONE;
    unsafe {
        target.DragEnter(&accepted, MODIFIERKEYS_FLAGS(0), POINTL { x: 0, y: 0 }, &mut eff).unwrap();
        target.DragLeave().unwrap();
        target.DragLeave().unwrap();
        // A refused drag after an accepted one leaves nothing of the first: no `Over`, no leave, no drop.
        target.DragEnter(&refused, MODIFIERKEYS_FLAGS(0), POINTL { x: 0, y: 0 }, &mut eff).unwrap();
        assert_eq!(eff, DROPEFFECT_NONE);
        target.DragLeave().unwrap();
        target.Drop(&refused, MODIFIERKEYS_FLAGS(0), POINTL { x: 0, y: 0 }, &mut eff).unwrap();
    }
    let kinds: Vec<&str> = seen.borrow().iter().map(|e| match e { Event::Enter { .. } => "enter", Event::Over { .. } => "over", Event::Leave => "leave", Event::Drop(_) => "drop" }).collect();
    assert_eq!(kinds, ["enter", "leave"]);
}

/// The registration on real windows and its release with the container: a container with a child, a target on the
/// child, revoked and counted out when the container is destroyed.
#[test]
fn the_targets_are_registered_on_the_children_and_leave_with_the_container() {
    use windows::core::w;
    use windows::Win32::System::Ole::OleInitialize;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_CHILD, WS_OVERLAPPED, WS_VISIBLE};
    unsafe {
        let _ = OleInitialize(None);
        let parent = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("gl-drop-test"), WS_OVERLAPPED, 0, 0, 100, 100, None, None, None, None).unwrap();
        let child = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("child"), WS_CHILD | WS_VISIBLE, 0, 0, 50, 50, Some(parent), None, None, None).unwrap();
        let before = registered();
        let n = attach(parent.0 as isize, || None, |_| {});
        assert_eq!(n, 1, "the child (the container itself is not a descendant)");
        assert_eq!(registered(), before + 1);
        // The window is ours now: registering again is refused until it is revoked.
        let other: IDropTarget = Target::new(child, Weak::<fn(Event)>::new() as Weak<dyn Fn(Event)>, Weak::<fn() -> Option<PathBuf>>::new() as Weak<dyn Fn() -> Option<PathBuf>>).into();
        assert!(RegisterDragDrop(child, &other).is_err());
        let _ = DestroyWindow(parent);
        assert_eq!(registered(), before, "revoked and forgotten with the container");
    }
}
