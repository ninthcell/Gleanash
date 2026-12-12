//! The target against a drag of our own: a real (named, private) `NSPasteboard` carrying what Finder, Safari and Chrome
//! carry, and a stand-in for the `NSDraggingInfo` AppKit hands over (no window, no mouse). The four core functions are
//! the ones the replaced methods call, so this is the path a real drop takes, minus the OS's delivery.

use super::mock::*;
use super::*;
use objc2::runtime::ClassBuilder;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// The state is global (one drag at a time, as in the app): the tests take turns.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static M: Mutex<()> = Mutex::new(());
    lock(&M)
}

/// One drag: the info over `pb`, a source (none: from another process), and the events the handler gets.
struct Drag {
    info: Retained<AnyObject>,
    events: Receiver<Event>,
    _pb: Retained<AnyObject>,
}

fn drag(pb: Retained<AnyObject>, in_process_source: bool) -> Drag {
    let (tx, events) = channel();
    let tx = Mutex::new(tx);
    *lock(&HANDLER) = Some(Arc::new(move |e| {
        let _ = lock(&tx).send(e);
    }));
    MOCK_PB.store(&*pb as *const AnyObject as usize, Ordering::SeqCst);
    let src: Retained<AnyObject> = unsafe { msg_send![class(c"NSObject").unwrap(), new] };
    MOCK_SRC.store(if in_process_source { &*src as *const AnyObject as usize } else { 0 }, Ordering::SeqCst);
    std::mem::forget(src);
    TAKEN.store(false, Ordering::SeqCst);
    Drag { info: mock_info(), events, _pb: pb }
}

fn plain_view() -> Retained<AnyObject> {
    unsafe {
        let v: objc2::rc::Allocated<AnyObject> = msg_send![class(c"NSView").unwrap(), alloc];
        msg_send![v, initWithFrame: NSRect { origin: NSPoint { x: 0.0, y: 0.0 }, size: objc2_foundation::NSSize { width: 100.0, height: 100.0 } }]
    }
}

fn next(d: &Drag) -> Event {
    d.events.recv_timeout(Duration::from_secs(20)).expect("an event")
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("gl-macdrop-{name}-{}", gleanash_store::new_id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn png(r: u8) -> Vec<u8> {
    let mut v = vec![];
    let img = image::RgbaImage::from_pixel(8, 6, image::Rgba([r, 10, 20, 255]));
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut v), image::ImageFormat::Png).unwrap();
    v
}

#[test]
fn finder_files_are_paths_and_come_back_as_they_were() {
    let _g = serial();
    let dir = tmp("finder");
    let (a, b) = (dir.join("a.png"), dir.join("b 2.jpg"));
    std::fs::write(&a, png(1)).unwrap();
    std::fs::write(&b, png(2)).unwrap();
    let pb = new_pasteboard();
    write_files(&pb, &[&a, &b]);
    let d = drag(pb, false);
    unsafe {
        assert_eq!(entered_core(&d.info), Some(COPY));
        let Event::Enter { paths, web } = next(&d) else { panic!("enter") };
        assert!(!web);
        assert_eq!(paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(), ["a.png", "b 2.jpg"]);
        assert_eq!(updated_core(), Some(COPY));
        let v = plain_view();
        assert_eq!(perform_core(&v, &d.info), Some(true));
        let Event::Drop(dr) = next(&d) else { panic!("drop") };
        assert!(dr.web.is_none() && dr.skipped == 0);
        assert_eq!(dr.paths.len(), 2);
        assert_eq!(std::fs::read(&dr.paths[1]).unwrap(), std::fs::read(&b).unwrap());
        // (the point: the view has no window, so a scale of 1; its y is flipped from the bottom: 100 - 20)
        assert_eq!((dr.x, dr.y), (10.0, 80.0));
        // The drag is over: a second perform is not ours to answer.
        assert_eq!(perform_core(&v, &d.info), None);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_address_and_html_are_a_browsers_picture_with_no_bytes() {
    let _g = serial();
    let pb = new_pasteboard();
    set_string(&pb, "public.url", "https://site.example/post/1");
    set_string(&pb, "public.html", "<meta charset='utf-8'><img src=\"https://cdn.example/a.jpg\" alt=\"\">");
    let d = drag(pb, false);
    unsafe {
        assert_eq!(entered_core(&d.info), Some(COPY));
        let Event::Enter { paths, web } = next(&d) else { panic!("enter") };
        assert!(paths.is_empty() && web);
        assert_eq!(perform_core(&plain_view(), &d.info), Some(true));
        let Event::Drop(dr) = next(&d) else { panic!("drop") };
        let w = dr.web.expect("web");
        assert!(w.files.is_empty());
        assert_eq!((w.url.as_deref(), w.src.as_deref()), (Some("https://site.example/post/1"), Some("https://cdn.example/a.jpg")));
        assert!(dr.formats.iter().any(|f| f.0 == "public.url" && f.1 == Some(27)));
    }
}

#[test]
fn an_address_typed_as_text_is_an_address() {
    let _g = serial();
    let pb = new_pasteboard();
    set_string(&pb, "public.utf8-plain-text", "https://site.example/x");
    let d = drag(pb, false);
    unsafe {
        assert_eq!(entered_core(&d.info), Some(COPY));
        let _ = next(&d);
        assert_eq!(perform_core(&plain_view(), &d.info), Some(true));
        let Event::Drop(dr) = next(&d) else { panic!("drop") };
        assert_eq!(dr.web.unwrap().url.as_deref(), Some("https://site.example/x"));
    }
}

#[test]
fn what_the_shell_does_not_take_is_left_to_webkit() {
    let _g = serial();
    // Selected text, no address.
    let pb = new_pasteboard();
    set_string(&pb, "public.utf8-plain-text", "just some words");
    set_string(&pb, "public.html", "<p>just some words</p>");
    let d = drag(pb, false);
    unsafe {
        assert_eq!(entered_core(&d.info), None);
        assert_eq!(updated_core(), None);
        assert!(!exited_core());
        assert_eq!(perform_core(&plain_view(), &d.info), None);
    }
    assert!(d.events.try_recv().is_err(), "the page hears nothing of it");
}

#[test]
fn a_drag_from_this_process_is_left_to_webkit_even_with_files_in_it() {
    let _g = serial();
    let dir = tmp("own");
    let a = dir.join("a.png");
    std::fs::write(&a, png(3)).unwrap();
    let pb = new_pasteboard();
    write_files(&pb, &[&a]);
    set_string(&pb, "public.url", "https://site.example/p");
    let d = drag(pb, true);
    unsafe {
        assert_eq!(entered_core(&d.info), None);
        assert!(!TAKEN.load(Ordering::SeqCst));
        assert_eq!(perform_core(&plain_view(), &d.info), None);
    }
    assert!(d.events.try_recv().is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn leaving_without_a_drop_tells_the_page_once() {
    let _g = serial();
    let pb = new_pasteboard();
    set_string(&pb, "public.url", "https://site.example/p");
    let d = drag(pb, false);
    unsafe {
        assert_eq!(entered_core(&d.info), Some(COPY));
        assert!(matches!(next(&d), Event::Enter { .. }));
        assert!(exited_core());
        assert!(matches!(next(&d), Event::Leave));
        assert!(!exited_core() && updated_core().is_none());
    }
}

#[test]
fn a_picture_file_with_its_address_is_read_inside_the_drop() {
    let _g = serial();
    let dir = tmp("ff");
    let f = dir.join("cat.png");
    let bytes = png(9);
    std::fs::write(&f, &bytes).unwrap();
    let pb = new_pasteboard();
    write_files(&pb, &[&f]);
    set_string(&pb, "public.url", "https://site.example/cat.png");
    let d = drag(pb, false);
    unsafe {
        assert_eq!(entered_core(&d.info), Some(COPY));
        let Event::Enter { web, .. } = next(&d) else { panic!() };
        assert!(web);
        assert_eq!(perform_core(&plain_view(), &d.info), Some(true));
        let Event::Drop(dr) = next(&d) else { panic!() };
        let w = dr.web.unwrap();
        assert_eq!(w.files, vec![("cat.png".to_string(), bytes)]);
        assert!(dr.paths.is_empty());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn staging_keeps_what_the_sandbox_lets_go_of() {
    let src = tmp("stage-src");
    let root = tmp("stage-root");
    let (a, sub) = (src.join("a.png"), src.join("folder"));
    std::fs::write(&a, png(4)).unwrap();
    std::fs::create_dir_all(sub.join("in")).unwrap();
    std::fs::write(sub.join("in").join("x.jpg"), png(5)).unwrap();
    // Two items of the same name from different folders do not meet.
    let other = tmp("stage-other");
    std::fs::write(other.join("a.png"), png(6)).unwrap();
    let st = stage(&[a.clone(), sub.clone(), other.join("a.png"), src.join("missing.png")], &root);
    assert_eq!(st.failed, 1, "a path that is gone is counted");
    assert_eq!(st.ready.len(), 3);
    // On APFS everything is cloned; elsewhere a file is a handle to copy and a folder a copy made at once. Either way:
    for c in st.pending {
        copy_handle(c.src, &c.dst).unwrap();
    }
    assert_eq!(std::fs::read(&st.ready[0]).unwrap(), std::fs::read(&a).unwrap());
    assert_eq!(std::fs::read(st.ready[1].join("in").join("x.jpg")).unwrap(), std::fs::read(sub.join("in").join("x.jpg")).unwrap());
    assert_eq!(std::fs::read(&st.ready[2]).unwrap(), std::fs::read(other.join("a.png")).unwrap());
    assert_ne!(st.ready[0], st.ready[2]);
    assert!(st.ready.iter().all(|p| p.starts_with(&root)));
    // The sources are untouched, and an old drop folder goes while a new one stays.
    assert!(a.exists());
    let old = root.join("old");
    std::fs::create_dir_all(&old).unwrap();
    let t = std::time::SystemTime::now() - Duration::from_secs(25 * 3600);
    std::fs::File::open(&old).unwrap().set_modified(t).unwrap();
    purge_old(&root);
    assert!(!old.exists());
    assert!(st.ready[0].exists());
    for d in [&src, &root, &other] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn the_files_of_a_sandboxed_drop_reach_the_page_as_copies() {
    let _g = serial();
    let dir = tmp("sandboxed");
    let f = dir.join("pose.png");
    std::fs::write(&f, png(7)).unwrap();
    let pb = new_pasteboard();
    write_files(&pb, &[&f]);
    let d = drag(pb, false);
    // (the variable only changes what `must_stage` says; no other test reads it)
    std::env::set_var("GLEANASH_DROP_STAGE", "1");
    unsafe {
        assert_eq!(entered_core(&d.info), Some(COPY));
        let _ = next(&d);
        assert_eq!(perform_core(&plain_view(), &d.info), Some(true));
    }
    std::env::remove_var("GLEANASH_DROP_STAGE");
    let Event::Drop(dr) = next(&d) else { panic!() };
    assert_eq!(dr.paths.len(), 1);
    assert!(dr.paths[0].starts_with(stage_root()) && dr.paths[0].file_name().unwrap() == "pose.png");
    assert_eq!(std::fs::read(&dr.paths[0]).unwrap(), std::fs::read(&f).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- file promises: what Safari and Chrome put on the pasteboard for a dragged picture
//
// AppKit lets a file promise be received only while a real `performDragOperation:` runs, so the receipt itself is a
// check by hand (the task's check list). What is tested here: a promise AppKit refuses still gives the address, and
// the part after the receipt (the files read, the folder removed, the drop sent).

use crate::webdrop::WebDrop;

fn browser_offer() -> Offer {
    Offer { virtual_files: 2, url: Some("https://site.example/post/1".into()), html: Some("<img src=\"https://cdn.example/cat.png\">".into()), ..Default::default() }
}

#[test]
fn a_promise_that_cannot_be_received_still_gives_the_address() {
    let _g = serial();
    // A pasteboard that promises a file (a provider of ours); the mock info is no real drag, so AppKit refuses to receive.
    let (pb, _provider) = promised_pasteboard();
    let d = drag(pb, false);
    unsafe {
        assert_eq!(entered_core(&d.info), Some(COPY));
        let Event::Enter { paths, web } = next(&d) else { panic!("enter") };
        assert!(paths.is_empty() && web, "a promise alone is a browser's picture");
        assert_eq!(perform_core(&plain_view(), &d.info), Some(true));
        let Event::Drop(dr) = next(&d) else { panic!("drop") };
        assert_eq!(dr.skipped, 1);
        let w = dr.web.expect("the addresses still come");
        assert!(w.files.is_empty());
        assert_eq!((w.url.as_deref(), w.src.as_deref()), (Some("https://cdn.example/cat.png"), Some("https://cdn.example/cat.png")));
    }
}

#[test]
fn received_files_are_read_the_folder_removed_and_the_drop_sent_by_the_last_answer() {
    let _g = serial();
    let dir = tmp("promised");
    let (a, b) = (dir.join("cat.png"), dir.join("dog.png"));
    std::fs::write(&a, png(12)).unwrap();
    std::fs::write(&b, png(13)).unwrap();
    let d = drag(new_pasteboard(), false);
    let state = Mutex::new(Promised { left: 3, got: vec![], failed: 0, end: Some((browser_offer(), Dropped { x: 5.0, y: 6.0, ..Default::default() }, dir.clone())) });
    promise_answered(&state, Some(a.clone()));
    promise_answered(&state, None);
    assert!(d.events.try_recv().is_err(), "not before the last answer");
    promise_answered(&state, Some(b.clone()));
    // (read before the folder went: the bytes are the files')
    let Event::Drop(dr) = next(&d) else { panic!("drop") };
    assert!(!dir.exists(), "the received files are not left behind");
    let w: WebDrop = dr.web.unwrap();
    assert_eq!(w.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["cat.png", "dog.png"]);
    assert_eq!(w.files[0].1, png(12));
    assert_eq!((dr.skipped, dr.x, dr.y), (1, 5.0, 6.0));
    assert_eq!(w.url.as_deref(), Some("https://site.example/post/1"));
    // An answer after the end changes nothing.
    promise_answered(&state, None);
    assert!(d.events.try_recv().is_err());
}

static PROMISED: OnceLock<Vec<u8>> = OnceLock::new();

unsafe extern "C-unwind" fn p_name(_: *mut AnyObject, _: Sel, _: *mut AnyObject, _: *mut AnyObject) -> *mut AnyObject {
    let s: Retained<AnyObject> = unsafe { msg_send![&*NSString::from_str("promised-cat.png"), copy] };
    Retained::into_raw(s)
}
unsafe extern "C-unwind" fn p_write(_: *mut AnyObject, _: Sel, _: *mut AnyObject, url: *mut AnyObject, done: *const block2::Block<dyn Fn(*mut AnyObject)>) {
    let path = unsafe { url_path(&*url) }.unwrap();
    std::fs::write(path, PROMISED.get_or_init(|| png(11))).unwrap();
    unsafe { &*done }.call((std::ptr::null_mut(),));
}

/// A pasteboard with one promised picture and its address, as a browser leaves it (the promise is kept by a provider of
/// ours that writes the bytes when the receiver asks).
fn promised_pasteboard() -> (Retained<AnyObject>, Retained<AnyObject>) {
    static CLS: OnceLock<usize> = OnceLock::new();
    let c = *CLS.get_or_init(|| unsafe {
        let mut b = ClassBuilder::new(c"GLMockPromiseDelegate", class(c"NSObject").unwrap()).unwrap();
        b.add_protocol(objc2::runtime::AnyProtocol::get(c"NSFilePromiseProviderDelegate").unwrap());
        b.add_method(sel!(filePromiseProvider:fileNameForType:), p_name as unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> *mut AnyObject);
        b.add_method(
            sel!(filePromiseProvider:writePromiseToURL:completionHandler:),
            p_write as unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *const block2::Block<dyn Fn(*mut AnyObject)>),
        );
        b.register() as *const AnyClass as usize
    });
    unsafe {
        let delegate: Retained<AnyObject> = msg_send![&*(c as *const AnyClass), new];
        let alloc: objc2::rc::Allocated<AnyObject> = msg_send![class(c"NSFilePromiseProvider").unwrap(), alloc];
        let ty = NSString::from_str("public.png");
        let provider: Retained<AnyObject> = msg_send![alloc, initWithFileType: &*ty, delegate: &*delegate];
        let pb = new_pasteboard();
        // (the address and html are items of their own here; a browser has them in the promise's item)
        set_string(&pb, "public.url", "https://cdn.example/cat.png");
        set_string(&pb, "public.html", "<img src=\"https://cdn.example/cat.png\">");
        let arr: Retained<AnyObject> = msg_send![class(c"NSMutableArray").unwrap(), array];
        let _: () = msg_send![&*arr, addObject: &*provider];
        let ok: bool = msg_send![&*pb, writeObjects: &*arr];
        assert!(ok);
        // (the provider keeps its delegate weakly: this one lives for the test run)
        std::mem::forget(delegate);
        (pb, provider)
    }
}
