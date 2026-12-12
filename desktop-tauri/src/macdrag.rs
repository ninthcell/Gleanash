//! Drag out on the Mac: an `NSDraggingSession` whose items are
//! `NSFilePromiseProvider`s.
//!
//! The receiver (Finder, Preview, Slack, a browser's upload box, Photoshop, PureRef) chooses where the file goes and asks
//! each promise to write it; the app then writes the **plain original straight there** under its own name
//! ([`gleanash::control::Control::write_promise`]), on an operation queue (a big video does not block the window). So
//! no decrypted `drag` temp copy exists on the Mac, and nothing in the sandbox container's temp folder is
//! handed to another process (a temp file URL in a sandbox drag: error -20 reports).
//!
//! A link item is a `.webloc` promise that also carries `public.url` (the address), for receivers that take a URL.
//!
//! The drag picture is each item's own preview (up to three, piled; the system adds the count for several). The session
//! starts on the main thread; AppKit then runs it by itself and tells the source ([`Source`]) as the pointer moves and
//! when it ends, which is how `drag_out` learns its result. `GLEANASH_DRAG_TRACE=1` traces the steps (`win::drag_trace`).

use block2::DynBlock;
use gleanash::control::{Control, DragPromise};
use gleanash::dragimage::ScaledPng;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingFormation, NSDraggingItem, NSDraggingSession, NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSFilePromiseProvider,
    NSFilePromiseProviderDelegate, NSImage, NSPasteboard, NSPasteboardType, NSPasteboardWriting, NSWindow, NSWorkspace,
};
use objc2_foundation::{NSArray, NSData, NSError, NSObject, NSObjectProtocol, NSOperationQueue, NSPoint, NSProcessInfo, NSRect, NSSize, NSString, NSURL};
use objc2_uniform_type_identifiers::UTType;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::win::drag_trace;

/// The address a link item is offered as besides its `.webloc`.
const PUBLIC_URL: &str = "public.url";

// ------------------------------------------------------------------ one promised file

struct ProviderIvars {
    /// A link's address (`public.url`).
    url: Option<String>,
}

define_class!(
    // `NSFilePromiseProvider` that also writes `public.url` for a link. Everything else is the super class's: the
    // promise types and their data.
    #[unsafe(super(NSFilePromiseProvider))]
    #[name = "GleanashFilePromise"]
    #[ivars = ProviderIvars]
    struct Promise;

    unsafe impl NSObjectProtocol for Promise {}

    unsafe impl NSPasteboardWriting for Promise {
        #[unsafe(method_id(writableTypesForPasteboard:))]
        fn writable_types(&self, pasteboard: &NSPasteboard) -> Retained<NSArray<NSPasteboardType>> {
            // SAFETY: the super class's own method, same selector and arguments.
            let own: Retained<NSArray<NSPasteboardType>> = unsafe { msg_send![super(self), writableTypesForPasteboard: pasteboard] };
            if self.ivars().url.is_some() {
                let mut all: Vec<Retained<NSString>> = own.to_vec();
                all.push(NSString::from_str(PUBLIC_URL));
                NSArray::from_retained_slice(&all)
            } else {
                own
            }
        }

        #[unsafe(method_id(pasteboardPropertyListForType:))]
        fn property_list(&self, ty: &NSPasteboardType) -> Option<Retained<AnyObject>> {
            match self.ivars().url.as_deref() {
                // The address as a string: what `setString:forType:` puts under `public.url`.
                Some(url) if ty.to_string() == PUBLIC_URL => Some(Retained::into_super(Retained::into_super(NSString::from_str(url)))),
                // SAFETY: the super class's own method, same selector and arguments.
                _ => unsafe { msg_send![super(self), pasteboardPropertyListForType: ty] },
            }
        }
    }
);

// ------------------------------------------------------------------ the delegate: name and writing of one promise

struct DelegateIvars {
    ctl: Arc<Control>,
    id: String,
    /// The promised file name.
    name: String,
    /// Where `write` runs: not the main thread.
    queue: Retained<NSOperationQueue>,
}

define_class!(
    // The provider holds its delegate weakly: `Keep` holds it.
    #[unsafe(super(NSObject))]
    #[name = "GleanashPromiseDelegate"]
    #[ivars = DelegateIvars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSFilePromiseProviderDelegate for Delegate {
        #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
        fn file_name(&self, _provider: &NSFilePromiseProvider, _file_type: &NSString) -> Retained<NSString> {
            NSString::from_str(&self.ivars().name)
        }

        // The receiver asked: write the plain original at `url` (the folder it chose + the promised name), then say so.
        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn write(&self, _provider: &NSFilePromiseProvider, url: &NSURL, done: &DynBlock<dyn Fn(*mut NSError)>) {
            let iv = self.ivars();
            let t0 = std::time::Instant::now();
            let r = match url.path() {
                Some(p) => iv.ctl.write_promise(&iv.id, Path::new(&p.to_string())).map(|_| ()).map_err(|e| e.message),
                None => Err("the destination is not a file URL".to_string()),
            };
            drag_trace(format_args!("promise: written {} after {} ms", if r.is_ok() { "ok" } else { "failed" }, t0.elapsed().as_millis()));
            match r {
                Ok(()) => done.call((std::ptr::null_mut(),)),
                Err(msg) => {
                    let domain = NSString::from_str("app.gleanash.drag");
                    // SAFETY: a plain error without a user info.
                    let err = unsafe { NSError::errorWithDomain_code_userInfo(&domain, 1, None) };
                    drag_trace(format_args!("promise: {}", msg.chars().take(80).collect::<String>()));
                    done.call((Retained::as_ptr(&err).cast_mut(),));
                }
            }
        }

        #[unsafe(method_id(operationQueueForFilePromiseProvider:))]
        fn queue(&self, _provider: &NSFilePromiseProvider) -> Retained<NSOperationQueue> {
            self.ivars().queue.clone()
        }
    }
);

/// What stays alive for the promises: the providers hold their delegate weakly, and a receiver may ask a while after the
/// drop. Replaced by the next drag.
struct Keep {
    _source: Option<Retained<Source>>,
    _delegates: Vec<Retained<Delegate>>,
    _providers: Vec<Retained<Promise>>,
}
// SAFETY: only put in and dropped by `begin`, on the main thread; nothing in it is touched from another thread (the
// delegates' state is `Send` and what AppKit calls on its queues goes through their own retained references).
unsafe impl Send for Keep {}
static LAST: Mutex<Option<Keep>> = Mutex::new(None);

/// The file type (UTI) the promise is for: from the extension, as the original had it.
fn file_type(ext: &str) -> Retained<NSString> {
    UTType::typeWithFilenameExtension(&NSString::from_str(ext)).map(|t| t.identifier()).unwrap_or_else(|| NSString::from_str("public.data"))
}

/// One provider with its delegate for each promise.
fn providers(ctl: &Arc<Control>, promises: &[DragPromise]) -> (Vec<Retained<Promise>>, Vec<Retained<Delegate>>) {
    let queue = NSOperationQueue::new();
    let (mut ps, mut ds) = (vec![], vec![]);
    for p in promises {
        let d = Delegate::alloc().set_ivars(DelegateIvars { ctl: ctl.clone(), id: p.id.clone(), name: p.file_name.clone(), queue: queue.clone() });
        // SAFETY: `init` of NSObject on a freshly allocated, ivar-initialised instance.
        let d: Retained<Delegate> = unsafe { msg_send![super(d), init] };
        let this = Promise::alloc().set_ivars(ProviderIvars { url: p.url.clone() });
        // SAFETY: the super class's designated initialiser, with a file type and a delegate that outlives it (`Keep`).
        let provider: Retained<Promise> = unsafe { msg_send![super(this), initWithFileType: &*file_type(&p.ext), delegate: &*ProtocolObject::<dyn NSFilePromiseProviderDelegate>::from_ref(&*d)] };
        ps.push(provider);
        ds.push(d);
    }
    (ps, ds)
}

// ------------------------------------------------------------------ the session's source

/// How the drag ended: `result` is what `drag_out` answers ("copy", "inside", "none"); `at` where it was dropped on our
/// own window (page pixels), for "inside".
pub struct End {
    pub result: &'static str,
    pub at: Option<(f64, f64)>,
}

struct SourceIvars {
    window: Retained<NSWindow>,
    scale: f64,
    /// The pointer over our own page (page pixels) or away from it.
    moved: Box<dyn Fn(Option<(f64, f64)>)>,
    ended: RefCell<Option<Box<dyn FnOnce(End)>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GleanashDragSource"]
    #[ivars = SourceIvars]
    struct Source;

    unsafe impl NSObjectProtocol for Source {}

    unsafe impl NSDraggingSource for Source {
        // Another program may copy. Inside this app nothing takes the items (the sidebar's folders and the trash are the
        // page's own: it gets "inside" and where); so our own window's drop target never imports an item back.
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(&self, _session: &NSDraggingSession, context: NSDraggingContext) -> NSDragOperation {
            if context == NSDraggingContext::OutsideApplication {
                NSDragOperation::Copy
            } else {
                NSDragOperation::None
            }
        }

        #[unsafe(method(draggingSession:movedToPoint:))]
        fn moved(&self, _session: &NSDraggingSession, screen_point: NSPoint) {
            let iv = self.ivars();
            (iv.moved)(in_page(&iv.window, screen_point, iv.scale));
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, screen_point: NSPoint, operation: NSDragOperation) {
            let iv = self.ivars();
            let at = in_page(&iv.window, screen_point, iv.scale);
            let result = if at.is_some() {
                "inside"
            } else if operation == NSDragOperation::None {
                "none"
            } else {
                "copy"
            };
            drag_trace(format_args!("drag ended: {result} (operation {})", operation.0));
            if let Some(f) = iv.ended.borrow_mut().take() {
                f(End { result, at });
            }
        }
    }
);

/// Where the screen point is in the page (physical pixels from its top left), when it is over the window's content.
fn in_page(w: &NSWindow, p: NSPoint, scale: f64) -> Option<(f64, f64)> {
    let c = w.contentRectForFrameRect(w.frame());
    let inside = p.x >= c.origin.x && p.x < c.origin.x + c.size.width && p.y >= c.origin.y && p.y < c.origin.y + c.size.height;
    inside.then(|| ((p.x - c.origin.x) * scale, (c.origin.y + c.size.height - p.y) * scale))
}

// ------------------------------------------------------------------ starting the session

/// Why no session started.
#[derive(Debug)]
pub enum Begin {
    /// The primary button was up already: started without it, the drag would drop at once on what is under the pointer.
    Released,
    Failed(String),
}

/// What `begin` tells its caller. All on the main thread.
pub struct Hooks {
    /// The session began (the page ends its own drag).
    pub started: Box<dyn FnOnce()>,
    /// The pointer moved during the drag: over our page at these pixels, or away from it.
    pub moved: Box<dyn Fn(Option<(f64, f64)>)>,
    /// The drag ended.
    pub ended: Box<dyn FnOnce(End)>,
}

/// The longest side, in points, of a drag picture; the picture is `scale` times as many pixels.
pub const PICTURE_POINTS: u32 = 120;

/// Start the drag of `promises` from the window `ns_window` (an `NSWindow*`), the pointer being where it is now. Main
/// thread only. `pictures[i]` is the picture of `promises[i]` (PNG), when it has one.
pub fn begin(ns_window: *mut std::ffi::c_void, ctl: Arc<Control>, promises: &[DragPromise], pictures: &[Option<ScaledPng>], hooks: Hooks) -> Result<(), Begin> {
    // An Objective-C exception must not unwind through Rust (it aborts the process): the drag just does not start.
    objc2::exception::catch(std::panic::AssertUnwindSafe(|| begin_inner(ns_window, ctl, promises, pictures, hooks))).unwrap_or_else(|e| {
        let why = e.map(|e| format!("{e:?}")).unwrap_or_default();
        drag_trace(format_args!("drag begin: AppKit raised an exception: {}", why.chars().take(200).collect::<String>()));
        Err(Begin::Failed("AppKit refused the drag".into()))
    })
}

fn begin_inner(ns_window: *mut std::ffi::c_void, ctl: Arc<Control>, promises: &[DragPromise], pictures: &[Option<ScaledPng>], hooks: Hooks) -> Result<(), Begin> {
    let mtm = MainThreadMarker::new().ok_or_else(|| Begin::Failed("not on the main thread".into()))?;
    if promises.is_empty() || ns_window.is_null() {
        return Err(Begin::Failed("nothing to drag".into()));
    }
    if NSEvent::pressedMouseButtons() & 1 == 0 {
        drag_trace(format_args!("drag begin: the button is up"));
        return Err(Begin::Released);
    }
    // SAFETY: `ns_window` is the `NSWindow*` Tauri gave for the live window, and this is its thread.
    let window: Retained<NSWindow> = unsafe { Retained::retain(ns_window.cast::<NSWindow>()) }.ok_or_else(|| Begin::Failed("no window".into()))?;
    let view = window.contentView().ok_or_else(|| Begin::Failed("no content view".into()))?;
    let scale = window.backingScaleFactor().max(1.0);

    // The session wants a mouse event: made from where the pointer is (the real one was the page's, in another view).
    let screen = NSEvent::mouseLocation();
    let at = window.convertPointFromScreen(screen);
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDragged,
        at,
        NSEventModifierFlags::empty(),
        NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    )
    .ok_or_else(|| Begin::Failed("no mouse event".into()))?;

    let (provs, delegates) = providers(&ctl, promises);
    let centre = view.convertPoint_fromView(at, None);
    let mut items = vec![];
    let mut first_picture: Option<Retained<NSImage>> = None;
    for (i, prov) in provs.iter().enumerate() {
        let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&**prov);
        let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), writer);
        let own = pictures.get(i).and_then(|p| p.as_ref()).and_then(|p| picture(p, scale));
        // The first picture stands for the items that have none, and for those after the third (a pile shows few).
        let img = own.or_else(|| first_picture.clone()).unwrap_or_else(|| generic_icon(&promises[i].ext));
        if first_picture.is_none() {
            first_picture = Some(img.clone());
        }
        let size = img.size();
        let k = i.min(2) as f64 * 6.0;
        let frame = NSRect::new(NSPoint::new(centre.x - size.width / 2.0 + k, centre.y - size.height / 2.0 - k), size);
        // SAFETY: the contents are an `NSImage`, which `setDraggingFrame:contents:` takes.
        unsafe { item.setDraggingFrame_contents(frame, Some(&**img)) };
        items.push(item);
    }

    let source = mtm.alloc::<Source>().set_ivars(SourceIvars { window: window.clone(), scale, moved: hooks.moved, ended: RefCell::new(Some(hooks.ended)) });
    // SAFETY: `init` of NSObject on a freshly allocated, ivar-initialised instance.
    let source: Retained<Source> = unsafe { msg_send![super(source), init] };
    let array = NSArray::from_retained_slice(&items);
    let session = view.beginDraggingSessionWithItems_event_source(&array, &event, ProtocolObject::from_ref(&*source));
    session.setDraggingFormation(NSDraggingFormation::Pile);
    drag_trace(format_args!("drag begin: {} promises, session started", promises.len()));
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Keep { _source: Some(source), _delegates: delegates, _providers: provs });
    (hooks.started)();
    Ok(())
}

/// The drag picture of a preview: `scale` pixels to the point, so it is sharp on a Retina screen.
fn picture(p: &ScaledPng, scale: f64) -> Option<Retained<NSImage>> {
    let img = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&p.png))?;
    img.setSize(NSSize::new(p.width as f64 / scale, p.height as f64 / scale));
    Some(img)
}

/// The system's icon for a file type, for an item with no preview (a link, a video whose frame is not made yet).
#[allow(deprecated)] // `iconForContentType:` needs a `UTType`; the extension's own icon is what is wanted
fn generic_icon(ext: &str) -> Retained<NSImage> {
    let img = NSWorkspace::sharedWorkspace().iconForFileType(&NSString::from_str(if ext.is_empty() { "public.data" } else { ext }));
    img.setSize(NSSize::new(64.0, 64.0));
    img
}

// ------------------------------------------------------------------ watching the pointer (`drag_watch`)

/// A window's frame in screen points (AppKit: origin at the bottom left of the primary screen).
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// The frame of the window `ns_window` now. Main thread.
pub fn window_frame(ns_window: *mut std::ffi::c_void) -> Option<Frame> {
    if ns_window.is_null() {
        return None;
    }
    // SAFETY: as in `begin`.
    let w = unsafe { &*ns_window.cast::<NSWindow>() };
    let f = w.frame();
    Some(Frame { x: f.origin.x, y: f.origin.y, w: f.size.width, h: f.size.height })
}

/// Whether the primary mouse button is down (any thread: the class method reads the system's state).
pub fn primary_down() -> bool {
    NSEvent::pressedMouseButtons() & 1 != 0
}

/// Whether the pointer is outside `f`.
pub fn pointer_outside(f: &Frame) -> bool {
    let p = NSEvent::mouseLocation();
    !(p.x >= f.x && p.x < f.x + f.w && p.y >= f.y && p.y < f.y + f.h)
}

// ------------------------------------------------------------------ tests without a person's hand

/// One promise as a receiver gets it (`receive_promises`).
#[derive(Debug)]
pub struct Received {
    /// Where the receiver put it (the folder it chose and the promised name).
    pub path: PathBuf,
    /// The types the item's pasteboard writer offers (`com.apple.…promised-file…` types, and `public.url` for a link).
    pub types: Vec<String>,
    /// What `public.url` holds, for a link.
    pub url: Option<String>,
}

/// What a receiver does, without a drag (test mode, `test_drag_drop`): each promise is put on a private pasteboard (its
/// `types` are what a receiver sees), then asked the way AppKit asks the source: the delegate's `fileNameForType`, then
/// `writePromiseToURL:` on the delegate's own queue, at `dir`/name. (`NSFilePromiseReceiver` itself works only inside
/// a real drag's `performDragOperation:`, so a real receiver cannot be run here: the Finder, Preview, Slack and
/// browser checks are the person's) An error when a promise did not finish in `secs`.
pub fn receive_promises(ctl: &Arc<Control>, promises: &[DragPromise], dir: &Path, secs: u64) -> Result<Vec<Received>, String> {
    // An Objective-C exception must not unwind through Rust (it aborts the process): it becomes an error.
    objc2::exception::catch(std::panic::AssertUnwindSafe(|| receive_promises_inner(ctl, promises, dir, secs)))
        .map_err(|e| format!("AppKit raised an exception: {}", e.map(|e| format!("{e:?}")).unwrap_or_default()))?
}

fn receive_promises_inner(ctl: &Arc<Control>, promises: &[DragPromise], dir: &Path, secs: u64) -> Result<Vec<Received>, String> {
    let (provs, delegates) = providers(ctl, promises);
    let mut out = vec![];
    for (prov, delegate) in provs.iter().zip(&delegates) {
        // What a receiver sees on the pasteboard.
        let pb = NSPasteboard::pasteboardWithUniqueName();
        pb.clearContents();
        let writer: Retained<ProtocolObject<dyn NSPasteboardWriting>> = ProtocolObject::from_retained(prov.clone());
        if !pb.writeObjects(&NSArray::from_retained_slice(&[writer])) {
            return Err("the pasteboard did not take the promise".into());
        }
        let types: Vec<String> = pb.types().map(|t| t.to_vec().iter().map(|s| s.to_string()).collect()).unwrap_or_default();
        let url = pb.stringForType(&NSString::from_str(PUBLIC_URL)).map(|s| s.to_string());
        // The source's side of the receiver's ask.
        let file_type = prov.fileType();
        // SAFETY: the delegate's own methods, called as AppKit calls them.
        let name: Retained<NSString> = unsafe { msg_send![&**delegate, filePromiseProvider: &**prov as &NSFilePromiseProvider, fileNameForType: &*file_type] };
        let queue: Retained<NSOperationQueue> = unsafe { msg_send![&**delegate, operationQueueForFilePromiseProvider: &**prov as &NSFilePromiseProvider] };
        let path = dir.join(name.to_string());
        let target = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let (d2, p2) = (delegate.clone(), prov.clone());
        let ask = block2::RcBlock::new(move || {
            let tx = tx.clone();
            let done = block2::RcBlock::new(move |err: *mut NSError| {
                let _ = tx.send(err.is_null());
            });
            // SAFETY: as above, with a completion block that lives until it is called.
            unsafe { msg_send![&*d2, filePromiseProvider: &*p2 as &NSFilePromiseProvider, writePromiseToURL: &*target, completionHandler: &*done] }
        });
        // SAFETY: the block does not borrow anything, and outlives its run (it is copied by the queue).
        unsafe { queue.addOperationWithBlock(&ask) };
        if !rx.recv_timeout(std::time::Duration::from_secs(secs)).map_err(|_| "a promise was not written in time".to_string())? {
            return Err("a promise failed".into());
        }
        out.push(Received { path, types, url });
    }
    Ok(out)
}
