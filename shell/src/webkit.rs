//! WKWebView (macOS, iOS): whose navigation the window's rule is about.
//!
//! [`crate::page::may_navigate`] is about the window's own page only, as WebView2 asks it. WKWebView asks its delegate about
//! every frame and every new window too, and wry passes on nothing but the address: the players of link items would be refused,
//! and so would the links that open the browser (the question for the new window comes after this one).

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Imp, Sel};
use objc2::{msg_send, sel};
use std::ffi::c_void;
use std::sync::OnceLock;

type DecidePolicy = unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, *mut AnyObject, &DynBlock<dyn Fn(isize)>);

/// wry's own `webView:decidePolicyForNavigationAction:decisionHandler:`, which asks the shell's rule (`on_navigation`).
static WRY_DECIDES: OnceLock<DecidePolicy> = OnceLock::new();

/// From now on the shell's `on_navigation` is asked about the top frame alone.
///
/// # Safety
/// `webview` is the live `WKWebView*` that Tauri made (or null), and the caller is on the main thread.
pub unsafe fn rule_for_the_top_frame(webview: *mut c_void) {
    let v = webview.cast::<AnyObject>();
    if v.is_null() || WRY_DECIDES.get().is_some() {
        return;
    }
    // SAFETY: the live WKWebView on the main thread. Its delegate is wry's, whose method has the signature of `DecidePolicy`
    // (the protocol's: two objects, a block that takes an NSInteger); the replacement has the same one and calls it.
    unsafe {
        let delegate: Option<Retained<AnyObject>> = msg_send![&*v, navigationDelegate];
        let Some(delegate) = delegate else { return };
        let Some(m) = delegate.class().instance_method(sel!(webView:decidePolicyForNavigationAction:decisionHandler:)) else { return };
        let _ = WRY_DECIDES.set(std::mem::transmute::<Imp, DecidePolicy>(m.implementation()));
        m.set_implementation(std::mem::transmute::<DecidePolicy, Imp>(decide_policy));
    }
}

/// A frame inside the page goes where it goes (what may be framed is the CSP's `frame-src`, what a frame may do its `sandbox`), and
/// a new window is another question, which the shell answers. The top frame, and a download anywhere, are wry's.
unsafe extern "C-unwind" fn decide_policy(this: &AnyObject, cmd: Sel, view: *mut AnyObject, action: *mut AnyObject, done: &DynBlock<dyn Fn(isize)>) {
    /// `WKNavigationActionPolicyAllow`
    const ALLOW: isize = 1;
    // SAFETY: WebKit's `WKNavigationAction`, alive for this call; `targetFrame` is nil for a new window.
    let inner = unsafe {
        let download: Bool = msg_send![&*action, shouldPerformDownload];
        let frame: Option<Retained<AnyObject>> = msg_send![&*action, targetFrame];
        let top = frame.is_some_and(|f| {
            let main: Bool = msg_send![&*f, isMainFrame];
            main.as_bool()
        });
        !top && !download.as_bool()
    };
    match WRY_DECIDES.get() {
        // SAFETY: the implementation this one replaced, with its own arguments.
        Some(wry) if !inner => unsafe { wry(this, cmd, view, action, done) },
        _ => done.call((ALLOW,)),
    }
}
