//! The Tauri side: the start, commands, events, the window, and the app's life cycle as iOS tells it.
//!
//! What needs UIKit is Swift, in `ios/App/` ([`swift`]): the share sheet, the photo picker, the background time, the webview's
//! own settings. The two sides call each other through plain C functions (`ios/App/Bridge.h`); what takes Swift a while, or a
//! person, is answered later under a number ([`ask`]).
//!
//! Life cycle. iOS stops an app a moment after it left the screen and may end it later without telling it. So on the way out
//! the app asks for background time, lets the devices finish ([`Shell::rest`]) and gives the time back; on the way in it
//! looks for the devices again and takes in what was shared meanwhile. The files and the Keychain are first touched in
//! [`setup`], not before: iOS may start the process ahead of the person ("prewarming"), even before the phone was unlocked
//! once, and stops it short of `UIApplicationMain`.

use crate::{inbox, lock, Shell};
use gleanash::control::{DragTarget, Event};
use gleanash_shell::page::{self, may_navigate, FREEZE_PROTOTYPE};
use gleanash_shell::proto::Pool;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};

pub const MAIN: &str = "main";
/// Events of the dispatcher (`{"v":1,"ev":…}`, docs/DESKTOP_IPC.md §7).
pub const EV: &str = "gl:event";
/// Events of the shell: `{kind: "inbox", ids, left, errors}` (what was shared to the app is in the scrapbook; `left` things
/// could not be added, `errors` says why), before it `{kind: "inbox", adding: n}` when there is much.
pub const EV_SHELL: &str = "gl:shell";

/// How long the devices may go on once the app left the screen (iOS gives about 30 seconds).
const BACKGROUND: Duration = Duration::from_secs(20);

mod swift {
    use super::{c_char, c_void};
    extern "C" {
        /// Start telling the app's life cycle ([`super::gl_background`] and the others).
        pub fn gl_life_start();
        /// The background time `task` is not needed any more.
        pub fn gl_background_done(task: u64);
        /// The settings of the webview (a `WKWebView`) that Tauri has none for.
        pub fn gl_webview(webview: *mut c_void);
        /// The system's share sheet for the files `paths` (a JSON list). Answers whether they went somewhere.
        pub fn gl_share(paths: *const c_char, token: u64);
        /// The system's photo picker. Answers the names of what was picked (none: cancelled).
        pub fn gl_pick(token: u64);
        /// Number `at` of what the picking `pick` gave, as a file in the folder `dir`. Answers its path, or null.
        pub fn gl_picked(pick: u64, at: isize, dir: *const c_char, token: u64);
    }
}

/// What Swift was asked and has not answered yet.
static ASKED: Mutex<BTreeMap<u64, Sender<Value>>> = Mutex::new(BTreeMap::new());

/// Ask Swift for what it answers later: `f` passes on the number the answer comes under ([`gl_answer`]). Blocks until then.
fn ask(f: impl FnOnce(u64)) -> Value {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = channel();
    lock(&ASKED).insert(token, tx);
    f(token);
    rx.recv().unwrap_or(Value::Null)
}

/// Swift: the answer (JSON) to what was asked under `token`.
#[no_mangle]
extern "C" fn gl_answer(token: u64, json: *const c_char) {
    // SAFETY: Swift gives a C string that lives until this returns.
    let v = serde_json::from_slice(unsafe { CStr::from_ptr(json) }.to_bytes()).unwrap_or_default();
    if let Some(tx) = lock(&ASKED).remove(&token) {
        let _ = tx.send(v);
    }
}

// ------------------------------------------------------------------ the start

static APP: OnceLock<AppHandle> = OnceLock::new();

/// The app. Called by `ios/App/main.m`; does not return.
#[no_mangle]
pub extern "C" fn gleanash_main() {
    // A panic must not unwind into Objective-C.
    if std::panic::catch_unwind(run).is_err() {
        std::process::abort();
    }
}

fn run() {
    tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("gl", |ctx, req, responder| {
            let pool = ctx.app_handle().state::<Arc<Pool>>().inner().clone();
            pool.submit(req, Box::new(move |r| responder.respond(r)));
        })
        .invoke_handler(tauri::generate_handler![gl, shell, stage])
        .setup(|app| Ok(setup(app.handle())?))
        .build(tauri::generate_context!())
        .expect("the app starts")
        .run(|app, event| match event {
            // iOS took the window away while other apps were in front, to have its memory. The process lives on, though the last
            // window is gone: an iPhone app does not end itself, and tao panics when it is told to.
            RunEvent::WindowEvent { event: WindowEvent::Destroyed, .. } => READY.store(false, Ordering::SeqCst),
            RunEvent::ExitRequested { api, .. } => api.prevent_exit(),
            // The window is wanted again, and nobody but us makes the new one its page.
            RunEvent::SceneRequested { .. } if app.get_webview_window(MAIN).is_none() => {
                let _ = make_window(app);
            }
            _ => {}
        });
}

fn setup(app: &AppHandle) -> tauri::Result<()> {
    let app_dir = gleanash::dpapi::app_dir().expect("an app has a data folder");
    // The Keychain outlives the app's files: a key left by an earlier installation opens nothing here.
    if !app_dir.exists() {
        let _ = gleanash::dpapi::forget_all();
    }
    let _ = std::fs::create_dir_all(&app_dir);
    // A scrapbook that came back from a backup would be a copy of a device (docs/ARCHITECTURE.md §4.7).
    gleanash::apple::exclude_from_backup(&app_dir);
    let config = std::fs::read(app_dir.join("config.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or_default();
    gleanash::i18n::set_lang(gleanash::i18n::Lang::from_code(config["lang"].as_str().unwrap_or_default()).unwrap_or_else(gleanash::i18n::system_lang));

    let shell = Shell::new(app_dir, &std::env::temp_dir(), group_dir(), true, true);
    shell.control.plain_startup();
    app.manage(shell.clone());
    app.manage(Pool::start(shell.clone()));
    let _ = APP.set(app.clone());
    forward_events(app, &shell);
    // The scrapbook opens while the page loads.
    if shell.exists() {
        let s = shell.clone();
        std::thread::spawn(move || {
            let _ = s.open("");
        });
    }
    // SAFETY: `setup` runs on the main thread.
    unsafe { swift::gl_life_start() };
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    test_channel::start(app);
    make_window(app)
}

fn make_window(app: &AppHandle) -> tauri::Result<()> {
    let w = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .initialization_script(page::init_script())
        .initialization_script(FREEZE_PROTOTYPE)
        .on_page_load(|w, p| {
            if p.event() == PageLoadEvent::Started {
                READY.store(false, Ordering::SeqCst);
                w.state::<Arc<Shell>>().stage.page_gone();
            }
        })
        // Only the embedded pages; a link opens in the browser ([`gl_new_window`], `open_url`).
        .on_navigation(may_navigate)
        .build()?;
    // SAFETY: `with_webview` runs its closure on the main thread with the live WKWebView.
    w.with_webview(|w| unsafe {
        gleanash_shell::webkit::rule_for_the_top_frame(w.inner());
        swift::gl_webview(w.inner())
    })
}

/// Swift: a link asked for a new window (Tauri's `on_new_window` is never called on iOS).
#[no_mangle]
extern "C" fn gl_new_window(address: *const c_char) {
    // SAFETY: Swift gives a C string that lives until this returns.
    let address = unsafe { CStr::from_ptr(address) }.to_string_lossy();
    if let Some(u) = page::browser_address(&address) {
        gleanash::ios::open(u);
    }
}

// ------------------------------------------------------------------ commands

/// The envelope as raw bytes in, the answer as raw bytes out (as the desktop's `gl`).
#[tauri::command]
async fn gl(shell: State<'_, Arc<Shell>>, request: tauri::ipc::Request<'_>) -> Result<tauri::ipc::Response, String> {
    let body = match request.body() {
        tauri::ipc::InvokeBody::Raw(b) => b.clone(),
        tauri::ipc::InvokeBody::Json(v) => serde_json::to_vec(v).map_err(|e| e.to_string())?,
    };
    let shell = shell.inner().clone();
    tauri::async_runtime::spawn_blocking(move || shell.call(&body)).await.map(tauri::ipc::Response::new).map_err(|e| e.to_string())
}

/// The next bytes of a file the page adds: the headers name its token (`shell stage_begin`) and where they start.
#[tauri::command]
async fn stage(shell: State<'_, Arc<Shell>>, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(b) = request.body() else { return Err("bytes expected".into()) };
    let head = |k: &str| request.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let (token, at) = (head("gl-token"), head("gl-at").parse::<u64>().map_err(|e| e.to_string())?);
    let (shell, b) = (shell.inner().clone(), b.clone());
    tauri::async_runtime::spawn_blocking(move || shell.stage.append(&token, at, &b)).await.map_err(|e| e.to_string())?
}

/// The shell's own operations: `invoke("shell", {op, args})`.
#[tauri::command]
async fn shell(app: AppHandle, shell: State<'_, Arc<Shell>>, pool: State<'_, Arc<Pool>>, op: String, args: Option<Value>) -> Result<Value, String> {
    let a = args.unwrap_or(Value::Null);
    let shell = shell.inner().clone();
    let text = |k: &str| a[k].as_str().unwrap_or_default().to_string();
    let texts = |k: &str| a[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>();
    match op.as_str() {
        "info" => Ok(json!({"proto": page::BASE, "app": "gleanash-mobile", "version": gleanash::update::exe_version(), "test": gleanash::TEST_HOOKS, "shares": shell.group.is_some()})),
        "ready" => {
            READY.store(true, Ordering::SeqCst);
            import_inbox(&app);
            // (the page starts anew when its language was changed, and the extension speaks the same one)
            tauri::async_runtime::spawn_blocking(move || shell.publish());
            Ok(Value::Null)
        }
        "cancel" => {
            let tags = texts("tags");
            let n = pool.cancel(&tags);
            shell.control.release_ranges(Some(&tags));
            Ok(json!(n))
        }
        "stage_begin" => shell.stage.begin(&text("name")).map(|t| json!(t)),
        "stage_drop" => {
            shell.stage.drop_file(&text("token"));
            Ok(Value::Null)
        }
        "share" => {
            let ids = texts("ids");
            tauri::async_runtime::spawn_blocking(move || share(&shell, &ids)).await.map_err(|e| e.to_string())?
        }
        "pick" => tauri::async_runtime::spawn_blocking(pick).await.map_err(|e| e.to_string()),
        "picked" => {
            let (pick, at) = (a["pick"].as_u64().unwrap_or(0), a["at"].as_i64().unwrap_or(-1) as isize);
            tauri::async_runtime::spawn_blocking(move || picked(&shell, pick, at)).await.map_err(|e| e.to_string())?
        }
        _ => Err(format!("unknown operation: {op}")),
    }
}

// ------------------------------------------------------------------ the photo picker

/// The system's photo picker: `{pick, names}`, no names when it was cancelled. Blocks until it is closed.
fn pick() -> Value {
    let mut pick = 0;
    let names = ask(|n| {
        pick = n;
        // SAFETY: a plain call; Swift goes to its main thread itself.
        unsafe { swift::gl_pick(n) }
    });
    json!({"pick": pick, "names": names})
}

/// Number `at` of what was picked, as a file the page adds like its own: `{token}` ([`crate::stage`]). A photo that is only in
/// iCloud is downloaded meanwhile.
fn picked(shell: &Shell, pick: u64, at: isize) -> Result<Value, String> {
    let (token, dir) = shell.stage.folder()?;
    let to = CString::new(dir.to_string_lossy().as_bytes()).unwrap_or_default();
    // SAFETY: the text lives until the call returns; Swift copies it.
    let path = ask(|n| unsafe { swift::gl_picked(pick, at, to.as_ptr(), n) });
    if path.as_str().is_some_and(|p| shell.stage.adopt(&token, Path::new(p)).is_ok()) {
        return Ok(json!({"token": token}));
    }
    shell.stage.drop_file(&token);
    Err(gleanash::i18n::tr("사진 앱에서 받지 못했습니다. iCloud에만 있는 사진이면 인터넷 연결을 확인하세요").to_string())
}

// ------------------------------------------------------------------ the share sheet

/// The originals of `ids` in the system's share sheet (save to Photos or Files, AirDrop, another app). They are decrypted
/// into the app's temporary folder for it and go as soon as it is closed. Blocks until then; one at a time, or the end of one
/// would take away the files of the next.
fn share(shell: &Shell, ids: &[String]) -> Result<Value, String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = lock(&ONE);
    let files = shell.control.drag_files(ids);
    let done = |r| {
        shell.control.drag_done(ids, DragTarget::None);
        r
    };
    let files: Vec<PathBuf> = match files {
        Ok(f) if !f.is_empty() => f,
        Ok(_) => return done(Err(gleanash::i18n::tr("공유할 파일이 없습니다").to_string())),
        Err(e) => return done(Err(e.message)),
    };
    let list = CString::new(json!(files).to_string()).unwrap_or_default();
    // SAFETY: the text lives until the call returns; Swift copies it.
    let shared = ask(|n| unsafe { swift::gl_share(list.as_ptr(), n) });
    done(Ok(json!({"shared": shared == true})))
}

// ------------------------------------------------------------------ the life cycle

/// The system wants its background time back.
static HURRY: AtomicBool = AtomicBool::new(false);

fn with_shell(f: impl FnOnce(&AppHandle, Arc<Shell>) + Send + 'static) {
    let Some(app) = APP.get() else { return };
    let (app, shell) = (app.clone(), app.state::<Arc<Shell>>().inner().clone());
    std::thread::spawn(move || f(&app, shell));
}

/// Swift: the app left the screen; `task` is the background time it was given ([`swift::gl_background_done`] ends it).
#[no_mangle]
extern "C" fn gl_background(task: u64) {
    HURRY.store(false, Ordering::SeqCst);
    with_shell(move |_, s| {
        s.rest(BACKGROUND, &|| HURRY.load(Ordering::SeqCst));
        // SAFETY: a plain call; Swift goes to its main thread itself.
        unsafe { swift::gl_background_done(task) };
    });
}

/// Swift: the background time is over.
#[no_mangle]
extern "C" fn gl_hurry() {
    HURRY.store(true, Ordering::SeqCst);
}

/// Swift: the app comes back to the screen.
#[no_mangle]
extern "C" fn gl_foreground() {
    with_shell(|app, s| {
        s.wake();
        import_inbox(app);
    });
}

/// Swift: the app ends, and is told so.
#[no_mangle]
extern "C" fn gl_terminate() {
    if let Some(app) = APP.get() {
        app.state::<Arc<Shell>>().shutdown();
    }
}

// ------------------------------------------------------------------ what was shared to the app

/// The folder this app and its share extension have in common (`share/` in the App Group's container; the extension names it
/// the same way, `ios/Share/Inbox.swift`). None when the app was signed without an App Group.
fn group_dir() -> Option<PathBuf> {
    use objc2_foundation::{NSBundle, NSFileManager, NSString};
    let id = NSBundle::mainBundle().objectForInfoDictionaryKey(&NSString::from_str("GleanashAppGroup"))?.downcast::<NSString>().ok()?;
    let url = NSFileManager::defaultManager().containerURLForSecurityApplicationGroupIdentifier(&id)?;
    let dir = PathBuf::from(url.path()?.to_string()).join("share");
    let _ = std::fs::create_dir_all(&dir);
    gleanash::apple::exclude_from_backup(&dir);
    Some(dir)
}

/// The page has the scrapbook on screen and listens (`shell ready`). What was shared waits for it: it is the page that says
/// what came in, or why it could not.
static READY: AtomicBool = AtomicBool::new(false);

/// From this many things on, the page says that they are being added: it takes a moment.
const MANY: usize = 5;

/// Swift: the extension put something into the inbox just now, with the app running (shared from this app itself, or from
/// another one beside it on an iPad).
#[no_mangle]
extern "C" fn gl_shared() {
    if let Some(app) = APP.get() {
        import_inbox(app);
    }
}

/// Add what waits in the inbox, in a thread of its own, and tell the page. Fine to call at any time: with nothing there, no
/// scrapbook open, no page to tell, or a run under way it does nothing.
fn import_inbox(app: &AppHandle) {
    if !READY.load(Ordering::SeqCst) {
        return;
    }
    let (app, shell) = (app.clone(), app.state::<Arc<Shell>>().inner().clone());
    std::thread::spawn(move || {
        let n = shell.inbox().map_or(0, |i| inbox::count(&i));
        if n >= MANY && shell.control.session().is_some() {
            let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "inbox", "adding": n}));
        }
        if let Some(r) = shell.import_inbox() {
            let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "inbox", "ids": r.ids, "left": r.left, "errors": r.errors}));
        }
    });
}

// ------------------------------------------------------------------ events

/// The dispatcher's events → the page (`gl:event`). The share extension's list of folders and tags follows them.
fn forward_events(app: &AppHandle, shell: &Arc<Shell>) {
    let rx = shell.control.subscribe();
    let (app, shell) = (app.clone(), shell.clone());
    std::thread::Builder::new()
        .name("gl-events".into())
        .spawn(move || {
            // The names are written once the events have paused: a sync brings many.
            let mut stale = true;
            loop {
                let e = match rx.recv_timeout(if stale { Duration::from_millis(800) } else { Duration::from_secs(3600) }) {
                    Ok(e) => e,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if stale {
                            shell.publish();
                        }
                        stale = false;
                        continue;
                    }
                    Err(_) => return,
                };
                match &e {
                    Event::Opened { .. } => {
                        stale = true;
                        import_inbox(&app);
                    }
                    Event::Library { .. } | Event::Closed => stale = true,
                    _ => {}
                }
                let _ = app.emit_str_to(MAIN, EV, gleanash::control::event_json(&e).to_string());
            }
        })
        .expect("event thread");
}

// ------------------------------------------------------------------ tests

/// A way in for the tests in the simulator, which shares its Mac's network: a socket on 127.0.0.1 at the port in
/// `GLEANASH_TEST_PORT`, one JSON line in and one out. `{js}` runs in the page and answers its value, `{call}` is an
/// envelope, `{names}` asks what lies in the folder shared with the extension. Not in a release: neither the code nor the
/// variable's name.
#[cfg(any(debug_assertions, feature = "test-hooks"))]
mod test_channel {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    pub fn start(app: &AppHandle) {
        let Some(port) = std::env::var("GLEANASH_TEST_PORT").ok().and_then(|p| p.parse::<u16>().ok()) else { return };
        let Ok(l) = std::net::TcpListener::bind(("127.0.0.1", port)) else { return eprintln!("test channel: port {port} is taken") };
        let app = app.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let app = app.clone();
                std::thread::spawn(move || {
                    let Ok(mut out) = c.try_clone() else { return };
                    for line in BufReader::new(c).lines().map_while(Result::ok) {
                        let a = serde_json::from_str::<Value>(&line).map(|v| answer(&app, v)).unwrap_or_else(|e| json!({"error": e.to_string()}));
                        if writeln!(out, "{a}").is_err() {
                            return;
                        }
                    }
                });
            }
        });
    }

    fn answer(app: &AppHandle, v: Value) -> Value {
        if let Some(js) = v["js"].as_str() {
            let Some(w) = app.get_webview_window(MAIN) else { return json!({"error": "no window"}) };
            let (tx, rx) = channel();
            let r = w.eval_with_callback(js, move |s| {
                let _ = tx.send(s);
            });
            return match r.map_err(|e| e.to_string()).and_then(|_| rx.recv_timeout(Duration::from_secs(20)).map_err(|e| e.to_string())) {
                Ok(s) => json!({"value": serde_json::from_str::<Value>(&s).unwrap_or(Value::Null)}),
                Err(e) => json!({"error": e}),
            };
        }
        if v["call"].is_object() {
            return app.state::<Arc<Shell>>().call_value(v["call"].clone());
        }
        if let Some(way) = v["window"].as_str() {
            let back = way == "back";
            return json!({"error": app.run_on_main_thread(move || window(back)).err().map(|e| e.to_string())});
        }
        let group = app.state::<Arc<Shell>>().group.clone();
        let at = group.clone().unwrap_or_default();
        // `folders`: the half-written shares too.
        let folders = std::fs::read_dir(at.join(inbox::DIR)).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).count();
        json!({"group": group, "pid": std::process::id(), "names": std::fs::read_to_string(at.join(inbox::NAMES)).ok(), "waiting": inbox::waiting(&at.join(inbox::DIR)).len(), "folders": folders})
    }

    /// The calls iOS makes when it takes the window away and lets the app live, and when the app is wanted again (`back`).
    /// Nobody can ask the system for it.
    fn window(back: bool) {
        use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
        unsafe {
            let ui: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
            let scenes: *mut AnyObject = msg_send![ui, connectedScenes];
            let scene: *mut AnyObject = msg_send![scenes, anyObject];
            let delegate: *mut AnyObject = msg_send![scene, delegate];
            if back {
                let session: *mut AnyObject = msg_send![scene, session];
                let options: Retained<AnyObject> = msg_send![class!(UISceneConnectionOptions), new];
                let _: () = msg_send![delegate, scene: scene, willConnectToSession: session, options: &*options];
            } else {
                let _: () = msg_send![delegate, sceneDidDisconnect: scene];
            }
        }
    }
}
