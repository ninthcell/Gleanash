//! macOS pieces of the shell: the app menu, the window's alpha, the login item, the
//! first-close notice, and the window's website data that "erase from this Mac" removes.
//!
//! Public AppKit API only. No transparent window and no `macOSPrivateApi` (App Review 2.5.1, §7): the board's
//! opacity is `NSWindow.alphaValue` of an ordinary opaque window.

use block2::{DynBlock, RcBlock};
use gleanash::i18n::tr;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions, UNNotificationRequest,
    UNNotificationResponse, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::sync::{Arc, OnceLock};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Runtime, WebviewWindow};

/// Ids of the items that the shell itself answers (`app::mac_menu_event`). Prefixed: the tray's menu has an own `quit`.
pub const M_QUIT: &str = "m_quit";
pub const M_SETTINGS: &str = "m_settings";
pub const M_SIDEBAR: &str = "m_sidebar";
pub const M_INSPECTOR: &str = "m_inspector";
pub const M_ON_TOP: &str = "m_on_top";

/// The window drawn with `alpha` (0.2–1) by AppKit: `NSWindow.alphaValue`. On the main thread. The window stays opaque
/// as far as the system is concerned (no transparent window), so the content dims as a whole, as on Windows.
pub fn set_window_alpha(ns_window: *mut std::ffi::c_void, alpha: f64) -> bool {
    if ns_window.is_null() {
        return false;
    }
    // SAFETY: `ns_window` is the `NSWindow*` that Tauri gave for a live window, and the caller is on the main thread.
    let w = unsafe { &*ns_window.cast::<objc2_app_kit::NSWindow>() };
    w.setAlphaValue(alpha.clamp(0.0, 1.0));
    true
}

/// The app menu: Gleanash, Edit, View, Window. The Edit menu matters: without it WKWebView's text fields get no ⌘C/⌘V/⌘X/⌘A/⌘Z
/// (the system's key equivalents come from the menu). Returns the menu and the "always on top" item, which the shell keeps
/// in step with the window.
pub fn app_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<(Menu<R>, CheckMenuItem<R>)> {
    let name = Submenu::with_items(
        app,
        "Gleanash",
        true,
        &[
            &PredefinedMenuItem::about(app, Some(tr("Gleanash 정보")), None)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, M_SETTINGS, tr("설정…"), true, Some("CmdOrCtrl+,"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, Some(tr("Gleanash 숨기기")))?,
            &PredefinedMenuItem::hide_others(app, Some(tr("다른 앱 숨기기")))?,
            &PredefinedMenuItem::show_all(app, Some(tr("모두 보기")))?,
            &PredefinedMenuItem::separator(app)?,
            // (not the predefined one: that ends the process without the library's clean close)
            &MenuItem::with_id(app, M_QUIT, tr("Gleanash 끝내기"), true, Some("CmdOrCtrl+Q"))?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        tr("편집"),
        true,
        &[
            &PredefinedMenuItem::undo(app, Some(tr("실행 취소")))?,
            &PredefinedMenuItem::redo(app, Some(tr("다시 실행")))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, Some(tr("자르기")))?,
            &PredefinedMenuItem::copy(app, Some(tr("복사")))?,
            &PredefinedMenuItem::paste(app, Some(tr("붙여넣기")))?,
            &PredefinedMenuItem::select_all(app, Some(tr("모두 선택")))?,
        ],
    )?;
    // The page takes ⌘B and ⌘I itself first (WKWebView hands the key to the page, and what it handles never reaches the
    // menu); the menu's items are for the mouse, and for the keys when the page is not listening (a locked screen).
    let view = Submenu::with_items(
        app,
        tr("보기"),
        true,
        &[
            &MenuItem::with_id(app, M_SIDEBAR, tr("사이드바"), true, Some("CmdOrCtrl+B"))?,
            &MenuItem::with_id(app, M_INSPECTOR, tr("정보 패널"), true, Some("CmdOrCtrl+I"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::fullscreen(app, Some(tr("전체 화면")))?,
        ],
    )?;
    let on_top = CheckMenuItem::with_id(app, M_ON_TOP, tr("항상 위에"), true, false, None::<&str>)?;
    let window = Submenu::with_items(
        app,
        tr("윈도우"),
        true,
        &[
            &PredefinedMenuItem::minimize(app, Some(tr("최소화")))?,
            &PredefinedMenuItem::maximize(app, Some(tr("확대/축소")))?,
            &on_top,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, Some(tr("닫기")))?,
        ],
    )?;
    let menu = Menu::with_items(app, &[&name, &edit, &view, &window])?;
    // The system lists the open windows under it.
    let _ = window.set_as_windows_menu_for_nsapp();
    Ok((menu, on_top))
}

/// "Erase from this Mac": remove every record of the window's website data store (local storage, caches, cookies, IndexedDB,
/// service workers, …: `WKWebsiteDataStore.allWebsiteDataTypes`, since the epoch) and wait until WebKit says it is done, or
/// `wait` is over. The default data store is the one Tauri's window uses (no `data_store_identifier` is set). Call it from
/// a thread that is not the main one: the removal is started on the main thread, whose loop must run meanwhile.
pub fn clear_web_data<R: Runtime>(app: &AppHandle<R>, wait: std::time::Duration) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    app.run_on_main_thread(move || {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            let _ = tx.send(Err("not on the main thread".into()));
            return;
        };
        let done = tx.clone();
        let handler = block2::RcBlock::new(move || {
            let _ = done.send(Ok(()));
        });
        // SAFETY: on the main thread (`mtm`); the arguments are the framework's own set of data types and a date, and the
        // handler is a block with no arguments, as `removeDataOfTypes:modifiedSince:completionHandler:` calls it.
        unsafe {
            let store = objc2_web_kit::WKWebsiteDataStore::defaultDataStore(mtm);
            let types = objc2_web_kit::WKWebsiteDataStore::allWebsiteDataTypes(mtm);
            let since = objc2_foundation::NSDate::dateWithTimeIntervalSince1970(0.0);
            store.removeDataOfTypes_modifiedSince_completionHandler(&types, &since, &handler);
        }
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(wait).map_err(|_| "the window's website data was not removed in time".to_string())?
}

// ---- whose navigation the window's rule is about

type DecidePolicy = unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, *mut AnyObject, &DynBlock<dyn Fn(isize)>);

/// wry's own `webView:decidePolicyForNavigationAction:decisionHandler:`, which asks `app::may_navigate`.
static WRY_DECIDES: OnceLock<DecidePolicy> = OnceLock::new();

/// Ask `app::may_navigate` about the window's own page only, as WebView2 does. WKWebView asks its delegate about every frame and
/// every new window too, and wry passes on nothing but the address: the players of link items would be refused, and so would the
/// links in them that open the browser (`on_new_window` comes after this question). Call it once the window is made.
pub fn rule_for_the_top_frame<R: Runtime>(w: &WebviewWindow<R>) {
    let _ = w.with_webview(|v| {
        let v = v.inner().cast::<AnyObject>();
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
    });
}

/// A frame inside the page goes where it goes (what may be framed is the CSP's `frame-src`, what a frame may do its `sandbox`), and
/// a new window is `on_new_window`'s to answer. The top frame, and a download anywhere, are wry's.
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

// ---- the process runs from an `.app`?

/// Whether this process runs from an `.app` bundle (`…/X.app/Contents/MacOS/<exe>`). `SMAppService.mainApp` means nothing
/// outside one, and `UNUserNotificationCenter.currentNotificationCenter` raises an exception there; a `cargo run` build
/// and the tests are not in a bundle.
pub fn in_bundle() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let macos = exe.parent();
    macos.and_then(|m| m.file_name()).is_some_and(|n| n == "MacOS")
        && macos.and_then(|m| m.parent()).and_then(|c| c.parent()).is_some_and(|a| a.extension().is_some_and(|e| e == "app"))
}

// ---- the login item (§4.5: App Review 2.4.5(iii), the person agrees first)

// `SMAppService` lives in ServiceManagement; no crate for it, three messages are all that is used.
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// What `SMAppService.mainApp.status` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItem {
    /// Not a login item (never registered, or the person removed it in System Settings > Login Items).
    Off,
    /// A login item, allowed.
    On,
    /// Registered, but switched off in System Settings > General > Login Items: it does not start until the person allows it.
    NeedsApproval,
    /// Not in a bundle (a development run, the tests): there is no login item to have.
    Unavailable,
}

/// The status as the numbers of `SMAppServiceStatus`: 0 notRegistered, 1 enabled, 2 requiresApproval, 3 notFound.
fn login_item_of(status: isize) -> LoginItem {
    match status {
        1 => LoginItem::On,
        2 => LoginItem::NeedsApproval,
        _ => LoginItem::Off,
    }
}

fn main_app_service() -> Option<Retained<AnyObject>> {
    if !in_bundle() {
        return None;
    }
    let cls = AnyClass::get(c"SMAppService")?;
    // SAFETY: `+[SMAppService mainAppService]` takes no argument and returns the service object (or nil).
    unsafe { msg_send![cls, mainAppService] }
}

/// The login item's state now (asked of the system each time: the person may change it in System Settings at any moment).
pub fn login_item_status() -> LoginItem {
    let Some(svc) = main_app_service() else { return LoginItem::Unavailable };
    // SAFETY: `-[SMAppService status]` returns an NSInteger.
    let st: isize = unsafe { msg_send![&*svc, status] };
    login_item_of(st)
}

/// Register or unregister the app as a login item. Registering with an allowed or fresh item gives `On`; if the person had
/// switched it off in System Settings the call succeeds but the status stays `NeedsApproval`, and that is an error to the
/// caller (the switch must not claim "on").
pub fn login_item_set(on: bool) -> Result<LoginItem, String> {
    let Some(svc) = main_app_service() else { return Err("the login item needs the app bundle".into()) };
    let cur = login_item_status();
    if on && cur != LoginItem::On {
        // SAFETY: `registerAndReturnError:` returns BOOL and fills an NSError out-parameter (objc2's `_` form).
        let r: Result<(), Retained<NSError>> = unsafe { msg_send![&*svc, registerAndReturnError: _] };
        r.map_err(|e| e.localizedDescription().to_string())?;
    } else if !on && matches!(cur, LoginItem::On | LoginItem::NeedsApproval) {
        // SAFETY: as above.
        let r: Result<(), Retained<NSError>> = unsafe { msg_send![&*svc, unregisterAndReturnError: _] };
        r.map_err(|e| e.localizedDescription().to_string())?;
    }
    let now = login_item_status();
    if on && now == LoginItem::NeedsApproval {
        return Err("Gleanash is switched off in System Settings > General > Login Items".into());
    }
    Ok(now)
}

/// "Erase from this Mac": take Gleanash out of the login items (System Settings > General > Login Items). It is the call
/// ([`login_item_set`]`(false)`), nothing of its own; a program that does not run from an app bundle (`cargo run`, tests) never
/// registered one.
pub fn login_item_unregister() -> Result<(), String> {
    if !in_bundle() {
        return Ok(());
    }
    login_item_set(false).map(|_| ())
}

/// `login_item_status` for the tray, which refreshes on every sync event: asked of the system at most every 5 seconds.
pub fn login_item_status_cached() -> LoginItem {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, LoginItem)>> = std::sync::Mutex::new(None);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = *g {
        if at.elapsed() < std::time::Duration::from_secs(5) {
            return v;
        }
    }
    let v = login_item_status();
    *g = Some((std::time::Instant::now(), v));
    v
}

// ---- was this start the login item's?
//
// `SMAppService.mainApp` starts the app with no `--background`, and a start from the Dock or Finder
// looks the same to the process (launchd's child, no arguments). The Apple event that carried the launch (`keyAELaunchedAsLogInItem`)
// is not reliable for `SMAppService` items and could not be tried without a real log-out and log-in. What can be read and tried here: the
// time the person logged in to this GUI session (the `console` line of utmpx, the same that `who` prints). A start that comes within
// `LOGIN_WINDOW` of it, with the login item switched on, is taken as the login item's. The wrong guess is cheap either way: no
// window when the person started it by hand in that minute (the menu bar icon is there, and a second start of the app shows the
// window), a window when the login item was slow (the old safe behaviour).

/// How long after the log-in a start still counts as the login item's.
const LOGIN_WINDOW_SECS: i64 = 90;

/// When the person logged in to this Mac's GUI session: the newest `console` entry of utmpx for this user, seconds since the epoch.
pub fn console_login_time() -> Option<i64> {
    // SAFETY: the utmpx database functions are not thread-safe; this runs once at start, before the app has threads that use them.
    unsafe {
        let me = libc::getpwuid(libc::getuid());
        if me.is_null() {
            return None;
        }
        let me = std::ffi::CStr::from_ptr((*me).pw_name).to_bytes().to_vec();
        let mut best: Option<i64> = None;
        libc::setutxent();
        loop {
            let e = libc::getutxent();
            if e.is_null() {
                break;
            }
            let e = &*e;
            let field = |f: &[libc::c_char]| f.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect::<Vec<u8>>();
            if e.ut_type == libc::USER_PROCESS && field(&e.ut_line) == b"console" && field(&e.ut_user) == me {
                best = best.max(Some(e.ut_tv.tv_sec as i64));
            }
        }
        libc::endutxent();
        best
    }
}

/// `now` is within the window after `login` (both seconds since the epoch).
fn within_login_window(now: i64, login: Option<i64>) -> bool {
    login.is_some_and(|l| now >= l && now - l <= LOGIN_WINDOW_SECS)
}

/// This start is taken as the login item's: it is switched on and the log-in was a moment ago. A test run does not read utmpx
/// (the machine's real log-in says nothing about the test); it takes the log-in time from `GLEANASH_TEST_LOGIN_TIME` (epoch
/// seconds) and without it never counts as a login start.
pub fn started_at_login() -> bool {
    if login_item_status() != LoginItem::On {
        return false;
    }
    let login = if gleanash::test_mode() { std::env::var("GLEANASH_TEST_LOGIN_TIME").ok().and_then(|v| v.trim().parse().ok()) } else { console_login_time() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    within_login_window(now, login)
}

// ---- the first-close notice (UNUserNotificationCenter)

/// How a notice ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The system took it (it may still be held back by the person's Focus or notification settings).
    Posted,
    /// The person said no to notifications (now or before): nothing is shown, and asking again would not change it.
    Declined,
    /// The system gave an error: try again another time.
    Failed,
}

static CLICKED: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
struct Keep(#[allow(dead_code)] Retained<NoticeDelegate>);
// SAFETY: the delegate has no state and is only retained here so the center's weak reference stays valid.
unsafe impl Send for Keep {}
unsafe impl Sync for Keep {}
static DELEGATE: OnceLock<Keep> = OnceLock::new();

define_class!(
    // The center holds its delegate weakly; `DELEGATE` keeps it. It answers two things: a notice shown even while the app
    // counts as active (the menu bar app is "frontmost" for a moment after its window closed, and the system would
    // otherwise file the notice away silently), and a click on it (the window comes back).
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GleanashNoticeDelegate"]
    #[ivars = ()]
    struct NoticeDelegate;

    unsafe impl NSObjectProtocol for NoticeDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NoticeDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _center: &UNUserNotificationCenter, _n: &UNNotification, done: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _center: &UNUserNotificationCenter, _r: &UNNotificationResponse, done: &block2::DynBlock<dyn Fn()>) {
            if let Some(f) = CLICKED.get() {
                f();
            }
            done.call(());
        }
    }
);

/// Post `title` / `body` as a local notification, asking for permission first if the person was never asked (the system's own
/// dialog; "first use"). `done` hears how it ended, on a system queue. `on_click` runs when the
/// person clicks the notice. Not in a bundle: `Failed` at once (the center would raise). Call on the main thread.
pub fn notify(title: &str, body: &str, id: &str, on_click: impl Fn() + Send + Sync + 'static, done: impl Fn(Notice) + Send + Sync + 'static) {
    if !in_bundle() {
        done(Notice::Failed);
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let _ = CLICKED.set(Box::new(on_click));
    if DELEGATE.get().is_none() {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            let this = mtm.alloc::<NoticeDelegate>().set_ivars(());
            // SAFETY: `init` of NSObject on a freshly allocated, ivar-initialised instance.
            let d: Retained<NoticeDelegate> = unsafe { msg_send![super(this), init] };
            center.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*d)));
            let _ = DELEGATE.set(Keep(d));
        }
    }
    let (title, body, id) = (title.to_string(), body.to_string(), id.to_string());
    let done = Arc::new(done);
    let center2 = center.clone();
    let answered = RcBlock::new(move |granted: Bool, err: *mut NSError| {
        if !err.is_null() {
            return done(Notice::Failed);
        }
        if !granted.as_bool() {
            return done(Notice::Declined);
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&title));
        content.setBody(&NSString::from_str(&body));
        let req = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&id), &content, None);
        let done = done.clone();
        let added = RcBlock::new(move |err: *mut NSError| done(if err.is_null() { Notice::Posted } else { Notice::Failed }));
        center2.addNotificationRequest_withCompletionHandler(&req, Some(&added));
    });
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &answered);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_right_after_the_login_is_the_login_items() {
        assert!(within_login_window(1000 + 10, Some(1000)));
        assert!(within_login_window(1000 + LOGIN_WINDOW_SECS, Some(1000)));
        assert!(!within_login_window(1000 + LOGIN_WINDOW_SECS + 1, Some(1000)));
        // a clock set back, or no login line (a sandbox that cannot read utmpx): a normal start, with the window
        assert!(!within_login_window(900, Some(1000)));
        assert!(!within_login_window(1000, None));
    }

    #[test]
    fn the_login_time_is_in_the_past_when_it_can_be_read() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        if let Some(t) = console_login_time() {
            assert!(t <= now && t > 1_000_000_000, "{t}");
        }
    }

    #[test]
    fn the_login_item_states() {
        assert_eq!(login_item_of(0), LoginItem::Off);
        assert_eq!(login_item_of(1), LoginItem::On);
        assert_eq!(login_item_of(2), LoginItem::NeedsApproval);
        assert_eq!(login_item_of(3), LoginItem::Off);
    }

    /// The tests run from `target/…`, never in a bundle: no login item, no notification center (it would raise).
    #[test]
    fn outside_a_bundle_nothing_is_touched() {
        assert!(!in_bundle());
        assert_eq!(login_item_status(), LoginItem::Unavailable);
        assert!(login_item_set(true).is_err());
        let got = Arc::new(std::sync::Mutex::new(None));
        let g = got.clone();
        notify("t", "b", "i", || {}, move |n| *g.lock().unwrap() = Some(n));
        assert_eq!(*got.lock().unwrap(), Some(Notice::Failed));
    }
}

/// Tests only, never in a release build: the page of the running app. WKWebView has no debugging port, so a test asks for a
/// value or a picture of the page over the control channel.
#[cfg(debug_assertions)]
pub mod page_test {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::time::Duration;
    use tauri::WebviewWindow;

    /// How long a test waits for the page's answer.
    const LIMIT: Duration = Duration::from_secs(30);

    /// The page draws and counts as visible although its window is off the screen or behind others, so a test needs no
    /// window in the person's way (`_setWindowOcclusionDetectionEnabled:`, what WebKit's own tests use).
    pub fn keep_drawing<R: Runtime>(w: &WebviewWindow<R>) {
        let _ = w.with_webview(|v| {
            let v = v.inner().cast::<AnyObject>();
            if v.is_null() {
                return;
            }
            // SAFETY: the live WKWebView, on the main thread; asked whether it has the method.
            unsafe {
                let has: Bool = msg_send![&*v, respondsToSelector: objc2::sel!(_setWindowOcclusionDetectionEnabled:)];
                if !has.as_bool() {
                    return;
                }
                let _: () = msg_send![&*v, _setWindowOcclusionDetectionEnabled: Bool::NO];
                // WebKit looks again when the window's occlusion changes; it does not change here, so it is told so.
                let window: *mut AnyObject = msg_send![&*v, window];
                if let Some(center) = AnyClass::get(c"NSNotificationCenter").filter(|_| !window.is_null()) {
                    let center: Retained<AnyObject> = msg_send![center, defaultCenter];
                    let name = NSString::from_str("NSWindowDidChangeOcclusionStateNotification");
                    let _: () = msg_send![&*center, postNotificationName: &*name, object: window];
                }
            }
        });
    }

    /// The value of `js` in the page's main frame, `{value}`; null for what is not JSON, a promise and an exception.
    pub fn eval<R: Runtime>(w: &WebviewWindow<R>, js: String) -> Value {
        let (tx, rx) = channel();
        let asked = w.eval_with_callback(js, move |v| {
            let _ = tx.send(v);
        });
        match asked {
            Err(e) => json!({"error": e.to_string()}),
            Ok(()) => match rx.recv_timeout(LIMIT) {
                Ok(v) => json!({"value": serde_json::from_str::<Value>(&v).unwrap_or(Value::Null)}),
                // wry keeps a script given before the page has loaded for later, and drops who asked.
                Err(RecvTimeoutError::Disconnected) => json!({"error": "no page yet"}),
                Err(RecvTimeoutError::Timeout) => json!({"error": "timeout"}),
            },
        }
    }

    /// What the page shows, frames included, as a TIFF file at `path`: `{ok}` or `{error}`.
    pub fn shot<R: Runtime>(w: &WebviewWindow<R>, path: std::path::PathBuf) -> Value {
        let (tx, rx) = channel::<Result<(), String>>();
        let asked = w.with_webview(move |v| {
            let v = v.inner().cast::<AnyObject>();
            let done = RcBlock::new(move |image: *mut AnyObject, error: *mut NSError| {
                // SAFETY: an `NSImage` or an `NSError` that lives for this call.
                let r = unsafe {
                    if image.is_null() {
                        Err(error.as_ref().map_or("no picture".to_string(), |e| e.localizedDescription().to_string()))
                    } else {
                        let tiff: Option<Retained<objc2_foundation::NSData>> = msg_send![&*image, TIFFRepresentation];
                        tiff.ok_or("no bitmap".to_string()).and_then(|t| std::fs::write(&path, t.to_vec()).map_err(|e| e.to_string()))
                    }
                };
                let _ = tx.send(r);
            });
            // SAFETY: the live WKWebView, on the main thread.
            unsafe {
                let _: () = msg_send![&*v, takeSnapshotWithConfiguration: std::ptr::null::<AnyObject>(), completionHandler: &*done];
            }
        });
        match asked.map_err(|e| e.to_string()).and_then(|()| rx.recv_timeout(LIMIT).map_err(|_| "timeout".to_string())) {
            Ok(Ok(())) => json!({"ok": true}),
            Ok(Err(e)) | Err(e) => json!({"error": e}),
        }
    }
}
