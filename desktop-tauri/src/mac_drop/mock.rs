//! A drag of our own for the tests and for the shell's test command (`mac_drop::selftest`): a private `NSPasteboard` and a
//! stand-in for the `NSDraggingInfo` AppKit hands over. Debug builds and tests only.

use super::*;
use objc2::runtime::ClassBuilder;

pub(super) static MOCK_PB: AtomicUsize = AtomicUsize::new(0);
pub(super) static MOCK_SRC: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C-unwind" fn m_pb(_: *mut AnyObject, _: Sel) -> *mut AnyObject {
    MOCK_PB.load(Ordering::SeqCst) as *mut AnyObject
}
unsafe extern "C-unwind" fn m_src(_: *mut AnyObject, _: Sel) -> *mut AnyObject {
    MOCK_SRC.load(Ordering::SeqCst) as *mut AnyObject
}
unsafe extern "C-unwind" fn m_loc(_: *mut AnyObject, _: Sel) -> NSPoint {
    NSPoint { x: 10.0, y: 20.0 }
}

/// An object that answers what the target asks of an `NSDraggingInfo`.
pub(super) fn mock_info() -> Retained<AnyObject> {
    static CLS: OnceLock<usize> = OnceLock::new();
    let c = *CLS.get_or_init(|| unsafe {
        let mut b = ClassBuilder::new(c"GLMockDraggingInfo", class(c"NSObject").unwrap()).unwrap();
        b.add_method(sel!(draggingPasteboard), m_pb as unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject);
        b.add_method(sel!(draggingSource), m_src as unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject);
        b.add_method(sel!(draggingLocation), m_loc as unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> NSPoint);
        b.register() as *const AnyClass as usize
    });
    unsafe { msg_send![&*(c as *const AnyClass), new] }
}

pub(super) fn new_pasteboard() -> Retained<AnyObject> {
    unsafe {
        let pb: Retained<AnyObject> = msg_send![class(c"NSPasteboard").unwrap(), pasteboardWithUniqueName];
        let _: isize = msg_send![&*pb, clearContents];
        pb
    }
}

pub(super) fn set_string(pb: &AnyObject, ty: &str, v: &str) {
    unsafe {
        let (t, s) = (NSString::from_str(ty), NSString::from_str(v));
        let ok: bool = msg_send![pb, setString: &*s, forType: &*t];
        assert!(ok, "setString {ty}");
    }
}

pub(super) fn write_files(pb: &AnyObject, paths: &[&Path]) {
    unsafe {
        let arr: Retained<AnyObject> = msg_send![class(c"NSMutableArray").unwrap(), array];
        for p in paths {
            let u = file_url(p).unwrap();
            let _: () = msg_send![&*arr, addObject: &*u];
        }
        let ok: bool = msg_send![pb, writeObjects: &*arr];
        assert!(ok, "writeObjects");
    }
}

