//! iOS: a web address opened outside the app, and what this device is called.

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_foundation::{NSDictionary, NSString, NSURL};
use objc2_ui_kit::UIApplication;

/// Open a web address with the app the person uses for it (`UIApplication.open`). Callable from any thread: UIKit gets it
/// on the main one, and nothing waits for the answer.
pub fn open(address: &str) {
    if !crate::embedlink::web_url(address) {
        return;
    }
    let address = address.to_string();
    DispatchQueue::main().exec_async(move || {
        let (Some(mtm), Some(url)) = (MainThreadMarker::new(), NSURL::URLWithString(&NSString::from_str(&address))) else { return };
        // SAFETY: no options are passed, so none is of a wrong type.
        unsafe { UIApplication::sharedApplication(mtm).openURL_options_completionHandler(&url, &NSDictionary::new(), None) };
    });
}

/// What kind of device this is ("iPhone", "iPad"): its first name in the device list. The name the person gave it is told
/// only to apps with an entitlement for it.
pub fn device_name() -> String {
    // The simulator says its Mac's processor and the model it plays in a variable.
    let model = std::env::var("SIMULATOR_MODEL_IDENTIFIER").ok().or_else(machine).unwrap_or_default();
    kind_of(&model).to_string()
}

/// "iPhone17,3" is an iPhone.
fn kind_of(model: &str) -> &str {
    let name = model.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("");
    if name.starts_with('i') { name } else { "iPhone" }
}

/// The model identifier (`uname`'s machine).
fn machine() -> Option<String> {
    // SAFETY: `uname` fills the whole structure, with NUL-terminated texts, when it returns 0.
    unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        (libc::uname(&mut u) == 0).then(|| std::ffi::CStr::from_ptr(u.machine.as_ptr()).to_string_lossy().into_owned())
    }
}
