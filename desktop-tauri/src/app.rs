//! The Tauri side: commands, events, the window and its lifecycle, the tray,
//! single instance, the exit. Generic over the runtime where the mock
//! runtime tests it (`tests/ipc.rs`).
//!
//! Lifecycle:
//! - closing the window (its × button, Alt+F4) with a library open and "keep
//!   running in the background" on **destroys** the window and its webview
//!   (WebView2 frees its processes); the dispatcher, sync and the tray keep
//!   running. Without a library or with the switch off it quits.
//! - the tray's "open", a second start of the program, or a click on the
//!   tray icon make the window again (size, place, maximized restored).
//! - every exit (tray quit, `quit` command, `--quit` from a second start,
//!   the Windows session ending, the last resort `RunEvent::Exit`) runs
//!   `Shell::shutdown` → `Control::shutdown`: the library is closed cleanly.

use crate::proto::{self, Pool};
use crate::{lock, win, After, Geometry, Shell};
use gleanash::control::{DragTarget, Event};
use gleanash::i18n::tr;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState};
use tauri::tray::{TrayIcon, TrayIconBuilder};
#[cfg(not(target_os = "macos"))]
use tauri::tray::TrayIconEvent;
use tauri::{AppHandle, Emitter, Manager, Runtime, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const MAIN: &str = "main";
/// Events of the dispatcher (`{"v":1,"ev":…}`, docs/DESKTOP_IPC.md §7).
pub const EV: &str = "gl:event";
/// Events of the shell: `{kind: "drag", on, paths, web}` (a drag the window takes is over it / gone; `web`: a browser's
/// picture or link, whose bytes come with the drop),
/// `{kind: "drop", paths, files, x, y}` (files: folders expanded) or `{kind: "drop", web: {token, count, names, url, src},
/// x, y}` (a browser's picture; the bytes stay in the shell, `shell web_drop` takes them),
/// `{kind: "window", maximized, minimized, focused, on_top, board, click_through, opacity}`.
pub const EV_SHELL: &str = "gl:shell";

/// What the shell keeps about its window and tray.
pub struct Ui<R: Runtime> {
    tray: Mutex<Option<TrayParts<R>>>,
    last_sync: Mutex<Option<Value>>,
    /// Windows made so far (the first one counts).
    pub windows_made: AtomicU64,
    /// The library is being opened at start (tray line "opening …").
    pub opening: AtomicBool,
    /// When the window was asked for (reopen measurement).
    asked: Mutex<Option<Instant>>,
    /// The tray icon's own window (Windows), for the one-time notice.
    tray_hwnd: AtomicIsize,
    /// The snap-layout sink over the maximize button (`win::snap_overlay`), 0 if none.
    snap: AtomicIsize,
    /// macOS: the Window menu's "always on top" check, kept in step with the window (`mac::app_menu`).
    #[cfg(target_os = "macos")]
    menu_on_top: Mutex<Option<CheckMenuItem<R>>>,
}

struct TrayParts<R: Runtime> {
    icon: TrayIcon<R>,
    status: MenuItem<R>,
    auto: CheckMenuItem<R>,
    bg: CheckMenuItem<R>,
    /// "Turn click-through off": enabled only while the window ignores the pointer.
    click_off: MenuItem<R>,
}

impl<R: Runtime> Default for Ui<R> {
    fn default() -> Self {
        Ui { tray: Mutex::new(None), last_sync: Mutex::new(None), windows_made: AtomicU64::new(0), opening: AtomicBool::new(false), asked: Mutex::new(None), tray_hwnd: AtomicIsize::new(0), snap: AtomicIsize::new(0), #[cfg(target_os = "macos")] menu_on_top: Mutex::new(None) }
    }
}

/// What a transport does after an answer (`quit`, a library opened). Set at
/// start; the protocol's `POST /ipc` reaches it without an `AppHandle`.
static AFTER: OnceLock<Box<dyn Fn(After) + Send + Sync>> = OnceLock::new();

pub fn after_call(a: After) {
    if a == After::Nothing {
        return;
    }
    if let Some(f) = AFTER.get() {
        f(a);
    }
}

fn set_after<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    let _ = AFTER.set(Box::new(move |a| match a {
        After::Quit => exit_clean(&app),
        After::Opened => {
            if let Some(s) = app.try_state::<Arc<Shell>>() {
                s.autostart_follow(true);
            }
            refresh_tray(&app);
        }
        After::Nothing => {}
    }));
}

// ------------------------------------------------------------------ commands

/// The envelope as raw bytes (`invoke("gl", bytes)`; a JSON object works
/// too) → the answer as raw bytes (an `ArrayBuffer` on the page:
/// `JSON.parse(new TextDecoder().decode(buf))`). The fast path for large
/// answers (see docs/DESKTOP_IPC.md §11 for the measurements).
#[tauri::command]
pub async fn gl(shell: State<'_, Arc<Shell>>, request: tauri::ipc::Request<'_>) -> Result<tauri::ipc::Response, String> {
    let body = match request.body() {
        tauri::ipc::InvokeBody::Raw(b) => b.clone(),
        tauri::ipc::InvokeBody::Json(v) => serde_json::to_vec(v).map_err(|e| e.to_string())?,
    };
    let shell = shell.inner().clone();
    let (out, after) = tauri::async_runtime::spawn_blocking(move || shell.call(&body)).await.map_err(|e| e.to_string())?;
    after_call(after);
    Ok(tauri::ipc::Response::new(out))
}

/// The same through Tauri's JSON path: `invoke("gl_json", {req: envelope})` → the answer object.
#[tauri::command]
pub async fn gl_json(shell: State<'_, Arc<Shell>>, req: Value) -> Result<Value, String> {
    let shell = shell.inner().clone();
    let (out, after) = tauri::async_runtime::spawn_blocking(move || shell.call_value(req)).await.map_err(|e| e.to_string())?;
    after_call(after);
    Ok(out)
}

fn arg_str(a: &Value, k: &str) -> String {
    a.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn arg_ids(a: &Value) -> Vec<String> {
    a.get("ids").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// The shell's own operations: `invoke("shell", {op, args})`.
#[tauri::command]
pub async fn shell<R: Runtime>(app: AppHandle<R>, shell: State<'_, Arc<Shell>>, pool: State<'_, Arc<Pool>>, op: String, args: Option<Value>) -> Result<Value, String> {
    let a = args.unwrap_or(Value::Null);
    let shell = shell.inner().clone();
    let win = app.get_webview_window(MAIN);
    let w = || win.clone().ok_or_else(|| "no window".to_string());
    match op.as_str() {
        "info" => {
            let ui = app.state::<Ui<R>>();
            Ok(json!({"proto": proto::BASE, "app": "gleanash-desktop", "version": gleanash::update::exe_version(), "test": shell.test,
                      "page": shell.args.page, "windows_made": ui.windows_made.load(Ordering::Relaxed), "t0_ms": shell.t0_ms,
                      "invoke": "gl", "events": [crate::app::EV, crate::app::EV_SHELL]}))
        }
        // The page drew its first frame (after two animation frames).
        "ready" => {
            // A page that has just drawn shows no board (it was loaded again): the window leaves board mode.
            if lock(&shell.board).on {
                set_board_mode(&app, false)?;
            }
            let ui = app.state::<Ui<R>>();
            let since = lock(&ui.asked).take().map(|t| t.elapsed().as_secs_f64() * 1000.0);
            shell.mark("first_paint", json!({"since_asked_ms": since, "window": ui.windows_made.load(Ordering::Relaxed)}));
            shell.part_ready(crate::HEALTH_UI);
            Ok(json!({"since_asked_ms": since}))
        }
        "mark" => {
            shell.mark(&arg_str(&a, "name"), a.get("data").cloned().unwrap_or(Value::Null));
            Ok(Value::Null)
        }
        "marks" => Ok(json!(lock(&shell.marks).iter().map(|(n, t, x)| json!({"name": n, "t": t, "x": x})).collect::<Vec<_>>())),
        "minimize" => w()?.minimize().map(|_| Value::Null).map_err(|e| e.to_string()),
        "toggle_maximize" => {
            let w = w()?;
            if w.is_maximized().unwrap_or(false) {
                w.unmaximize().map_err(|e| e.to_string())?;
            } else {
                w.maximize().map_err(|e| e.to_string())?;
            }
            Ok(window_state(&shell, &w))
        }
        // The page's caption area was pressed: the system's move loop (Aero
        // Snap to edges and corners, double-click handled by the page).
        "drag" => w()?.start_dragging().map(|_| Value::Null).map_err(|e| e.to_string()),
        // To the tray (or quit): `plain_left` = decrypted copies another app has open, removed when it lets go
        // (null when the app quits instead).
        "close" => Ok(json!({"plain_left": close_requested(&app)})),
        // The library's choice and the board's are remembered apart.
        "on_top" => {
            set_on_top(&app, &shell, a.get("on").and_then(|x| x.as_bool()).unwrap_or(false))?;
            Ok(window_state(&shell, &w()?))
        }
        // The page opened (`on`) or closed a mood board.
        "board_mode" => {
            set_board_mode(&app, a.get("on").and_then(|x| x.as_bool()).unwrap_or(false))?;
            Ok(window_state(&shell, &w()?))
        }
        // Clicks go through the window (only while a board is open).
        "click_through" => {
            set_click_through(&app, a.get("on").and_then(|x| x.as_bool()).unwrap_or(false))?;
            Ok(window_state(&shell, &w()?))
        }
        // The window's opacity, 0.2–1 (only while a board is open; 1 always works).
        "opacity" => {
            let v = a.get("value").and_then(|x| x.as_f64()).ok_or("opacity: value")?;
            set_opacity(&app, v)?;
            Ok(window_state(&shell, &w()?))
        }
        "window" => Ok(window_state(&shell, &w()?)),
        // macOS, the "scrapbook folder cannot be found" screen: [다시 시도] resolves the bookmark again (the disk may be
        // connected now) and, when it does, opens the library as at the start; the page then waits for it as at the start.
        "library_retry" => {
            *lock(&shell.missing) = None;
            if shell.control.session().is_none() {
                open_at_start(&app, &shell);
            }
            Ok(json!({"missing": lock(&shell.missing).is_some()}))
        }
        // [다른 스크랩북 열기]: the person leaves that folder alone.
        "library_missing_clear" => {
            *lock(&shell.missing) = None;
            Ok(Value::Null)
        }
        "cancel" => {
            let tags: Vec<String> = a.get("tags").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            let n = pool.cancel(&tags);
            // The viewer of these playbacks closed: what they fetched ahead goes.
            shell.control.release_ranges(Some(&tags));
            Ok(json!(n))
        }
        // Decrypt the originals to the temp folder ahead of a drag (pointer down). When no `drag_out` follows
        // within 30 seconds the copies go.
        "prepare_drag" => {
            let ids = arg_ids(&a);
            // macOS: file promises (`macdrag`): the receiver asks for each file, so nothing is decrypted ahead.
            #[cfg(target_os = "macos")]
            {
                let s = shell.clone();
                let n = tauri::async_runtime::spawn_blocking(move || s.control.drag_promises(&ids)).await.map_err(|e| e.to_string())?;
                win::drag_trace(format_args!("prepare_drag: nothing to decrypt ahead (file promises)"));
                return Ok(json!(n.map_err(|e| e.message)?.len()));
            }
            #[cfg(not(target_os = "macos"))]
            let s = shell.clone();
            #[cfg(not(target_os = "macos"))]
            {
                let (count, t0) = (ids.len(), std::time::Instant::now());
                let r = tauri::async_runtime::spawn_blocking(move || s.control.prepare_drag(&ids)).await.map_err(|e| e.to_string())?;
                win::drag_trace(format_args!("prepare_drag: {count} items, {} after {} ms", if r.is_ok() { "ready" } else { "failed" }, t0.elapsed().as_millis()));
                Ok(json!(r.map_err(|e| e.message)?))
            }
        }
        // Drag items out of the window (pointer moved with the button down). A drag that ends nowhere ("none") or
        // fails removes its copies at once; one that was dropped leaves them to the 15-minute rule, or keeps them in
        // the keep folder when dropped on an app with the setting on.
        "drag_out" => {
            // A watcher of an earlier drag stands down (a drag it started goes on).
            swap_unless_started(&shell.drag_watch, 0);
            Ok(json!(run_drag_out(&app, &shell, arg_ids(&a)).await?.result))
        }
        // The page drags `ids` (its own drag, inside the window): watch the real pointer and, when it leaves the
        // window with the primary button down, start the system drag of their originals. The page does not have
        // to see the pointer leave (WebView2 may not tell it). `now`: the page saw it
        // leave, start at once (if the watcher did not already). The watcher ends when the button is released;
        // a later `drag_watch` or `drag_out` replaces it. Events: `gl:shell {kind: "drag_out", state: "started"}`
        // when the system drag begins (the page ends its own drag), then `{state: "end", result | error, n, x?, y?}`.
        "drag_watch" => {
            let ids = arg_ids(&a);
            let now = a.get("now").and_then(|x| x.as_bool()).unwrap_or(false);
            if now {
                // The watcher of this drag may have started it already: then nothing more. Without a live watch (it
                // ended early) the page's word is enough.
                let g = shell.drag_watch.load(Ordering::SeqCst);
                if g != DRAG_STARTED && shell.drag_watch.compare_exchange(g, DRAG_STARTED, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                    win::drag_trace(format_args!("drag_watch: the page saw the pointer leave"));
                    let (app, sh) = (app.clone(), shell.clone());
                    tauri::async_runtime::spawn(async move { drag_out_from_watch(&app, &sh, ids).await });
                }
                return Ok(Value::Null);
            }
            // The live watch's number (0: none); whoever swaps it for DRAG_STARTED starts the drag. A drag that
            // runs is not replaced.
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let g = NEXT.fetch_add(1, Ordering::SeqCst) + 1;
            if !swap_unless_started(&shell.drag_watch, g) {
                return Ok(Value::Null);
            }
            win::drag_trace(format_args!("drag_watch: {} items, watching", ids.len()));
            let pointer = watch_pointer(&app, &w()?).await?;
            let (app, sh) = (app.clone(), shell.clone());
            std::thread::Builder::new()
                .name("drag-watch".into())
                .spawn(move || {
                    let t0 = Instant::now();
                    loop {
                        if sh.drag_watch.load(Ordering::SeqCst) != g {
                            return;
                        }
                        if !pointer.down() {
                            win::drag_trace(format_args!("drag_watch: button up inside the window after {} ms", t0.elapsed().as_millis()));
                            let _ = sh.drag_watch.compare_exchange(g, 0, Ordering::SeqCst, Ordering::SeqCst);
                            return;
                        }
                        if pointer.outside() == Some(true) {
                            if sh.drag_watch.compare_exchange(g, DRAG_STARTED, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                                win::drag_trace(format_args!("drag_watch: the pointer left the window after {} ms", t0.elapsed().as_millis()));
                                tauri::async_runtime::block_on(drag_out_from_watch(&app, &sh, ids));
                            }
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(15));
                    }
                })
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        // A line from the page for the drag trace (`GLEANASH_DRAG_TRACE`): its own steps, no names.
        "drag_trace" => {
            let line: String = arg_str(&a, "line").chars().filter(|c| !c.is_control()).take(120).collect();
            win::drag_trace(format_args!("page: {line}"));
            Ok(Value::Null)
        }
        "pick_folder" | "pick_files" => {
            let title = arg_str(&a, "title");
            // Optional: one filter of file name extensions ({name, exts: ["gleanash"]}).
            let filter: Option<(String, Vec<String>)> = a.get("filter").and_then(|f| {
                let exts: Vec<String> = f.get("exts")?.as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect();
                (!exts.is_empty()).then(|| (f.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), exts))
            });
            let w = w()?;
            let folder = op == "pick_folder";
            let picked = tauri::async_runtime::spawn_blocking(move || {
                let mut d = rfd::FileDialog::new().set_parent(&w);
                if !title.is_empty() {
                    d = d.set_title(title);
                }
                if let Some((name, exts)) = &filter {
                    d = d.add_filter(name, exts);
                }
                if folder {
                    d.pick_folder().map(|p| vec![p])
                } else {
                    d.pick_files()
                }
            })
            .await
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
            for p in &picked {
                shell.grants.grant(p);
            }
            Ok(json!(picked))
        }
        // An export's result in Explorer: only inside a folder the person chose.
        "reveal_path" => {
            let p = std::path::PathBuf::from(arg_str(&a, "path"));
            if !shell.grants.allows(&p) || !p.exists() {
                return Err("not_chosen".into());
            }
            gleanash::backend::show_in_folder(&p);
            Ok(Value::Null)
        }
        // Tests only: what a drop of these paths on the window does.
        "test_drop" if shell.test => {
            let paths: Vec<std::path::PathBuf> = a.get("paths").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(Into::into)).collect()).unwrap_or_default();
            dropped(&app, &shell, &paths, 0.0, 0.0);
            Ok(Value::Null)
        }
        // A browser's picture dropped on the window (`{kind: "drop", web: {token, …}}`): the shell still holds its bytes,
        // the page asks for them to be added (DESKTOP_IPC.md §11.5). The answer is an
        // envelope's (`{ok, result: {message, ids?}}` or `{ok: false, code, error}`), like a `gl` call's.
        "web_drop" => {
            let token = arg_str(&a, "token");
            let folder = a.get("folder").and_then(|x| x.as_str()).filter(|f| !f.is_empty()).map(String::from);
            let Some(d) = shell.web_drops.take(&token, Instant::now()) else {
                return Ok(gleanash::control::answer(&Value::Null, Err(gleanash::control::Error::new("not_found", "this dropped picture is not held any more (it is kept for 60 seconds, and once)"))));
            };
            let s = shell.clone();
            let r = tauri::async_runtime::spawn_blocking(move || s.control.web_drop(d.files, d.url, d.src, folder)).await.map_err(|e| e.to_string())?;
            Ok(gleanash::control::answer(&Value::Null, r))
        }
        // Tests only: what a drop of a browser's picture on the window does, without the OS drag: the same event and
        // token as the real one. `{name, bytes_b64, url?, src?, x?, y?}` → the page's view `{token, count, names, url, src}`.
        "test_web_drop" if shell.test => {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD.decode(arg_str(&a, "bytes_b64")).map_err(|e| format!("bytes_b64: {e}"))?;
            let opt = |k: &str| a.get(k).and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(String::from);
            let files = if bytes.is_empty() { vec![] } else { vec![(arg_str(&a, "name"), bytes)] };
            let num = |k: &str| a.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
            let d = crate::webdrop::WebDrop { files, url: opt("url"), src: opt("src") };
            // (a real drop writes its line to `drop.log` too)
            log_drop(&shell, &[("test_web_drop".into(), Some(d.files.iter().map(|f| f.1.len() as u64).sum()))], &web_outcome(&d, 0));
            Ok(web_dropped(&app, &shell, d, num("x"), num("y")))
        }
        // Tests only: how many windows of the webview have our drop target.
        #[cfg(windows)]
        "test_drop_targets" if shell.test => Ok(json!(win::drop_target::registered())),
        #[cfg(target_os = "macos")]
        "test_drop_targets" if shell.test => Ok(json!(crate::mac_drop::registered())),
        // Tests only: a drag out of the window of `ids` that was dropped in a folder, without the OS drag (it needs a
        // mouse): the copies `prepare_drag` made become the drag's, and count.
        //
        // macOS: there are no copies. The same file promises a drag hands over are put on a private pasteboard and asked
        // for their files the way AppKit asks the source (`macdrag::receive_promises`), into `dir` (a new folder
        // when none is given): `{dir, files: [{path, types, url}…]}`, the files written under their promised names.
        "test_drag_drop" if shell.test => {
            let ids = arg_ids(&a);
            #[cfg(target_os = "macos")]
            {
                let dir = a.get("dir").and_then(|x| x.as_str()).filter(|d| !d.is_empty()).map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("gl-promise-{}", gleanash_store::new_id())));
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let (s, d2) = (shell.clone(), dir.clone());
                let files = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<crate::macdrag::Received>, String> {
                    let ps = s.control.drag_promises(&ids).map_err(|e| e.message)?;
                    crate::macdrag::receive_promises(&s.control, &ps, &d2, 30)
                })
                .await
                .map_err(|e| e.to_string())??;
                let files: Vec<Value> = files.iter().map(|f| json!({"path": f.path, "types": f.types, "url": f.url})).collect();
                Ok(json!({"dir": dir, "files": files}))
            }
            #[cfg(not(target_os = "macos"))]
            {
                shell.control.drag_files(&ids).map_err(|e| e.message)?;
                shell.control.drag_done(&ids, DragTarget::Shell);
                Ok(Value::Null)
            }
        }
        // Tests only: these paths as if picked in a dialog (`pick_folder` needs a person).
        "test_grant" if shell.test => {
            for p in a.get("paths").and_then(|x| x.as_array()).into_iter().flatten().filter_map(|x| x.as_str()) {
                shell.grants.grant(std::path::Path::new(p));
            }
            Ok(Value::Null)
        }
        // Tests only: what files dragged over the window (on) or away (off) send the page.
        "test_drag" if shell.test => {
            let on = a.get("on").and_then(|x| x.as_bool()).unwrap_or(false);
            let paths = a.get("paths").cloned().unwrap_or(json!([]));
            let web = a.get("web").and_then(|x| x.as_bool()).unwrap_or(false);
            let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "drag", "on": on, "paths": paths, "web": web}));
            Ok(Value::Null)
        }
        // Tests only: the store's virtual disk: from now on at most
        // `bytes` more may be written under `dir` (a write that does not fit fails as a full
        // drive does); `bytes: null` lifts it ("the person freed space").
        "test_space" if shell.test => {
            let dir = arg_str(&a, "dir");
            if dir.is_empty() {
                return Err("test_space: dir".into());
            }
            let bytes = a.get("bytes").and_then(|x| x.as_u64()).unwrap_or(u64::MAX);
            gleanash_store::space::limit(std::path::Path::new(&dir), bytes);
            Ok(Value::Null)
        }
        // Tests only: the one-time tray notice as closing to the tray shows it (whether Windows took it).
        "test_tray_notice" if shell.test => {
            let hwnd = app.state::<Ui<R>>().tray_hwnd.load(Ordering::Relaxed);
            Ok(json!({"hwnd": hwnd != 0, "shown": hwnd != 0 && win::tray_balloon(hwnd, "Gleanash (test)", "tray notice test")}))
        }
        // The update's download page (docs/DESKTOP_UPDATE.md §4-3): an https address in the default browser. A test run
        // only records it (a mark), so no browser opens on the machine.
        "open_url" => {
            let url = arg_str(&a, "url");
            win::check_url(&url)?;
            if shell.test {
                shell.mark("open_url", json!({"url": url}));
                return Ok(Value::Null);
            }
            win::open_url(&url).map(|_| Value::Null)
        }
        // Tests only: Windows' message for a click on a tray notification.
        "test_balloon_click" if shell.test => {
            let hwnd = app.state::<Ui<R>>().tray_hwnd.load(Ordering::Relaxed);
            Ok(json!({"hwnd": hwnd != 0, "posted": hwnd != 0 && win::test_balloon_click(hwnd)}))
        }
        // Tests only: the tray menu's item `id` as if chosen, and what the tray shows of click-through.
        "test_tray_menu" if shell.test => {
            let id = arg_str(&a, "id");
            let app2 = app.clone();
            if !id.is_empty() {
                app.run_on_main_thread(move || tray_menu(&app2, &id)).map_err(|e| e.to_string())?;
            }
            let item = lock(&app.state::<Ui<R>>().tray).as_ref().map(|t| t.click_off.clone());
            Ok(json!({"click_off_enabled": item.and_then(|i| i.is_enabled().ok())}))
        }
        // Tests only: the window's Win32 handle, for what a test reads from outside (styles, hit test, focus).
        "test_hwnd" if shell.test => Ok(json!(hwnd_of(&w()?)?)),
        "mem" if shell.test => Ok(win::memory()),
        // Tests: the Rust side of one envelope alone (no transport), median of `n` runs, ms.
        "time_call" if shell.test => {
            let env = serde_json::to_vec(a.get("env").unwrap_or(&Value::Null)).map_err(|e| e.to_string())?;
            let n = a.get("n").and_then(|x| x.as_u64()).unwrap_or(5).max(1);
            let s = shell.clone();
            let ms = tauri::async_runtime::spawn_blocking(move || {
                let mut v: Vec<f64> = (0..n).map(|_| { let t = Instant::now(); let r = s.call(&env); std::hint::black_box(r); t.elapsed().as_secs_f64() * 1000.0 }).collect();
                v.sort_by(|a, b| a.total_cmp(b));
                v[v.len() / 2]
            })
            .await
            .map_err(|e| e.to_string())?;
            Ok(json!(ms))
        }
        "stats" => Ok(json!({"served": pool.served.load(Ordering::Relaxed), "cancelled": pool.cancelled.load(Ordering::Relaxed), "queued": pool.queued(), "original_cache": shell.control.cached_bytes()})),
        "quit" => {
            exit_clean(&app);
            Ok(Value::Null)
        }
        _ => Err(format!("unknown shell op: {op}")),
    }
}

/// `Shell::drag_watch` while a watched drag runs (no new watch or second start until it ends).
const DRAG_STARTED: u64 = u64::MAX;

/// Set `w` to `to` unless a watched drag runs; false when it does.
fn swap_unless_started(w: &AtomicU64, to: u64) -> bool {
    let mut g = w.load(Ordering::SeqCst);
    while g != DRAG_STARTED {
        match w.compare_exchange(g, to, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(x) => g = x,
        }
    }
    false
}

/// How a drag out ended: "copy" (dropped in another program), "inside" (dropped on this window itself: not an
/// export; `at` is where, in CSS pixels of the page), "none" or "released" (docs/DESKTOP_IPC.md, `drag_out`).
/// `target` and `kept` are what the page hears at the end (`DragTarget::None`, 0 when nothing was dropped
/// outside, and on macOS where nothing is written to a copy folder).
struct DragEnd {
    result: &'static str,
    at: Option<(f64, f64)>,
    target: DragTarget,
    kept: usize,
}

/// Windows: what `win::drag_out` and `pointer_in_window` made of the drag on the main thread.
#[cfg(not(target_os = "macos"))]
struct OsDragEnd {
    result: &'static str,
    at: Option<(i32, i32)>,
    target: DragTarget,
}

/// Make the drag copies of `ids` and their picture, run the system drag, and end it (`drag_done`; a drop on this
/// window removes the copies at once, as one that went nowhere).
#[cfg(not(target_os = "macos"))]
async fn run_drag_out<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>, ids: Vec<String>) -> Result<DragEnd, String> {
    let s = shell.clone();
    let ids2 = ids.clone();
    let t0 = std::time::Instant::now();
    win::drag_trace(format_args!("drag_out asked: {} items", ids.len()));
    // The drag picture is the item's own preview, so the shell does not make one from the copy.
    let made = tauri::async_runtime::spawn_blocking(move || s.control.drag_files(&ids2).map(|f| (f, gleanash::dragimage::for_items(&s.control, &ids2)))).await.map_err(|e| e.to_string())?;
    win::drag_trace(format_args!("drag_out: files {} after {} ms", if made.is_ok() { "ready" } else { "failed" }, t0.elapsed().as_millis()));
    let (files, image) = match made {
        Ok(x) => x,
        Err(e) => {
            let s = shell.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || s.control.drag_done(&ids, DragTarget::None)).await;
            return Err(e.message);
        }
    };
    let w = app.get_webview_window(MAIN).ok_or("no window")?;
    let scale = w.scale_factor().unwrap_or(1.0);
    let r = drag_out_on_main(app, w, files, image).await;
    let (target, kept) = match &r {
        Ok(Ok(end)) => {
            let (s, ids2, target) = (shell.clone(), ids.clone(), end.target);
            let d = tauri::async_runtime::spawn_blocking(move || s.control.drag_done(&ids2, target)).await.map_err(|e| e.to_string())?;
            (target, d.kept)
        }
        _ => {
            let (s, ids2) = (shell.clone(), ids.clone());
            let _ = tauri::async_runtime::spawn_blocking(move || s.control.drag_done(&ids2, DragTarget::None)).await;
            (DragTarget::None, 0)
        }
    };
    let end = r??;
    win::drag_trace(format_args!("drag_out: {}", end.result));
    Ok(DragEnd { result: end.result, at: end.at.map(|(x, y)| (x as f64 / scale, y as f64 / scale)), target, kept })
}

/// macOS: hand `ids` over as file promises and run the system drag (`macdrag`). No copy is made:
/// the receiver asks for each file and the app writes it there. The picture is each item's own preview.
#[cfg(target_os = "macos")]
async fn run_drag_out<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>, ids: Vec<String>) -> Result<DragEnd, String> {
    let s = shell.clone();
    let t0 = std::time::Instant::now();
    win::drag_trace(format_args!("drag_out asked: {} items", ids.len()));
    let w = app.get_webview_window(MAIN).ok_or("no window")?;
    let scale = w.scale_factor().unwrap_or(1.0);
    let side = (crate::macdrag::PICTURE_POINTS as f64 * scale).round() as u32;
    let made = tauri::async_runtime::spawn_blocking(move || {
        let promises = s.control.drag_promises(&ids)?;
        let ids: Vec<String> = promises.iter().map(|p| p.id.clone()).collect();
        let pictures = gleanash::dragimage::scaled_pngs_for_items(&s.control, &ids, side, 3);
        Ok::<_, gleanash::control::Error>((promises, pictures))
    })
    .await
    .map_err(|e| e.to_string())?;
    let (promises, pictures) = made.map_err(|e| e.message)?;
    win::drag_trace(format_args!("drag_out: {} promises after {} ms", promises.len(), t0.elapsed().as_millis()));
    let r = drag_out_on_main(app, w, shell.control.clone(), promises, pictures).await;
    let (result, at) = r??;
    win::drag_trace(format_args!("drag_out: {result}"));
    Ok(DragEnd { result, at: at.map(|(x, y)| (x as f64 / scale, y as f64 / scale)), target: DragTarget::None, kept: 0 })
}

/// A watched drag (or the page's word that it should go): run it and tell the page, `gl:shell {kind: "drag_out"}`
/// with `state: "started"` when the system drag begins and `state: "end"` with the result, the drop target
/// (`"shell"` | `"app"` | `null`) and how many files were kept in the keep folder.
async fn drag_out_from_watch<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>, ids: Vec<String>) {
    struct Ended<'a>(&'a Shell);
    impl Drop for Ended<'_> {
        fn drop(&mut self) {
            let _ = self.0.drag_watch.compare_exchange(DRAG_STARTED, 0, Ordering::SeqCst, Ordering::SeqCst);
        }
    }
    let _ended = Ended(shell);
    let n = ids.len();
    let r = run_drag_out(app, shell, ids).await;
    let v = match r {
        Ok(DragEnd { result, at: Some((x, y)), target, kept }) => json!({"kind": "drag_out", "state": "end", "result": result, "n": n, "x": x, "y": y, "target": target.as_str(), "kept": kept}),
        Ok(DragEnd { result, at: None, target, kept }) => json!({"kind": "drag_out", "state": "end", "result": result, "n": n, "target": target.as_str(), "kept": kept}),
        Err(e) => json!({"kind": "drag_out", "state": "end", "error": e, "n": n, "target": Value::Null, "kept": 0}),
    };
    let _ = app.emit_to(MAIN, EV_SHELL, v);
}

/// "Always on top" on or off for the window's current mode (the library's choice and the board's are remembered apart).
fn set_on_top<R: Runtime>(app: &AppHandle<R>, shell: &Shell, on: bool) -> Result<(), String> {
    app.get_webview_window(MAIN).ok_or("no window")?.set_always_on_top(on).map_err(|e| e.to_string())?;
    let board = lock(&shell.board).on;
    {
        let mut p = lock(&shell.prefs);
        if board {
            p.board_on_top = on;
        } else {
            p.on_top = on;
        }
    }
    shell.save_prefs();
    #[cfg(target_os = "macos")]
    sync_mac_menu(app);
    Ok(())
}

/// The window's native handle as an integer (a Win32 HWND). Off Windows there is none (the mac window-handle
/// features come later), so the callers that need it fail or skip as they do under the mock runtime.
fn hwnd_of<R: Runtime>(w: &WebviewWindow<R>) -> Result<isize, String> {
    #[cfg(windows)]
    {
        w.hwnd().map(|h| h.0 as isize).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = w;
        Err("no window handle on this system".into())
    }
}

/// `win::drag_out` on the window's own thread (OLE needs it); the OS drag runs until the button is released. Says
/// `started` to the page as the system drag begins; a drop on this window itself comes back as "inside", with
/// where (the window's client pixels).
#[cfg(not(target_os = "macos"))]
async fn drag_out_on_main<R: Runtime>(app: &AppHandle<R>, w: WebviewWindow<R>, files: Vec<std::path::PathBuf>, image: Option<gleanash::dragimage::DragImage>) -> Result<Result<OsDragEnd, String>, String> {
    let hwnd = hwnd_of(&w)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let app2 = app.clone();
    app.run_on_main_thread(move || {
        let sh = app2.state::<Arc<Shell>>().inner().clone();
        let started = || {
            sh.drag_running.store(true, Ordering::SeqCst);
            let _ = app2.emit_to(MAIN, EV_SHELL, json!({"kind": "drag_out", "state": "started"}));
        };
        let r = win::drag_out(hwnd, &files, image.as_ref(), &started);
        sh.drag_running.store(false, Ordering::SeqCst);
        let r = r.map(|(res, target)| match (res, win::pointer_in_window(hwnd)) {
            ("copy", Some(at)) => OsDragEnd { result: "inside", at: Some(at), target: DragTarget::None },
            (res, _) => OsDragEnd { result: res, at: None, target },
        });
        let _ = tx.send(r);
    })
    .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string())).await.map_err(|e| e.to_string())?
}

/// macOS: start the `NSDraggingSession` on the main thread (`macdrag::begin`), which returns at once; AppKit runs the
/// drag and `macdrag::End` arrives when it is over. Says `started` to the page as it begins and `own_drag` while the
/// pointer is over this window; a drop on this window itself comes back as "inside", with where (page pixels).
#[cfg(target_os = "macos")]
#[allow(clippy::type_complexity)]
async fn drag_out_on_main<R: Runtime>(
    app: &AppHandle<R>,
    w: WebviewWindow<R>,
    ctl: Arc<gleanash::control::Control>,
    promises: Vec<gleanash::control::DragPromise>,
    pictures: Vec<Option<gleanash::dragimage::ScaledPng>>,
) -> Result<Result<(&'static str, Option<(i32, i32)>), String>, String> {
    use crate::macdrag::{self, Begin, End, Hooks};
    let ns_window = w.ns_window().map_err(|e| e.to_string())? as usize;
    let (tx, rx) = std::sync::mpsc::channel();
    let app2 = app.clone();
    app.run_on_main_thread(move || {
        let sh = app2.state::<Arc<Shell>>().inner().clone();
        let (a1, sh1) = (app2.clone(), sh.clone());
        let started = Box::new(move || {
            sh1.drag_running.store(true, Ordering::SeqCst);
            let _ = a1.emit_to(MAIN, EV_SHELL, json!({"kind": "drag_out", "state": "started"}));
        });
        let a2 = app2.clone();
        let over = std::cell::Cell::new(false);
        let moved = Box::new(move |at: Option<(f64, f64)>| {
            // Over the page: where. Away from it: said once.
            match at {
                Some((x, y)) => {
                    over.set(true);
                    let _ = a2.emit_to(MAIN, EV_SHELL, json!({"kind": "own_drag", "x": x, "y": y}));
                }
                None if over.replace(false) => {
                    let _ = a2.emit_to(MAIN, EV_SHELL, json!({"kind": "own_drag", "x": null, "y": null}));
                }
                None => {}
            }
        });
        let (tx2, sh2) = (tx.clone(), sh.clone());
        let ended = Box::new(move |e: End| {
            sh2.drag_running.store(false, Ordering::SeqCst);
            let _ = tx2.send(Ok((e.result, e.at.map(|(x, y)| (x.round() as i32, y.round() as i32)))));
        });
        match macdrag::begin(ns_window as *mut std::ffi::c_void, ctl, &promises, &pictures, Hooks { started, moved, ended }) {
            Ok(()) => {}
            Err(Begin::Released) => {
                let _ = tx.send(Ok(("released", None)));
            }
            Err(Begin::Failed(e)) => {
                let _ = tx.send(Err(e));
            }
        }
    })
    .map_err(|e| e.to_string())?;
    // The drag ends by the user's hand (or Esc): no time limit.
    tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string())).await.map_err(|e| e.to_string())?
}

/// What the drag watch reads about the pointer: the primary button, and whether it is outside the window.
#[cfg(not(target_os = "macos"))]
struct Pointer(isize);
#[cfg(not(target_os = "macos"))]
impl Pointer {
    fn down(&self) -> bool {
        win::primary_down()
    }
    fn outside(&self) -> Option<bool> {
        win::pointer_outside(self.0)
    }
}
#[cfg(not(target_os = "macos"))]
async fn watch_pointer<R: Runtime>(_app: &AppHandle<R>, w: &WebviewWindow<R>) -> Result<Pointer, String> {
    Ok(Pointer(hwnd_of(w)?))
}

#[cfg(target_os = "macos")]
struct Pointer(crate::macdrag::Frame);
#[cfg(target_os = "macos")]
impl Pointer {
    fn down(&self) -> bool {
        crate::macdrag::primary_down()
    }
    fn outside(&self) -> Option<bool> {
        Some(crate::macdrag::pointer_outside(&self.0))
    }
}
/// The window's frame, read on the main thread once (the window does not move while an item is dragged out of it).
#[cfg(target_os = "macos")]
async fn watch_pointer<R: Runtime>(app: &AppHandle<R>, w: &WebviewWindow<R>) -> Result<Pointer, String> {
    let ns_window = w.ns_window().map_err(|e| e.to_string())? as usize;
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(crate::macdrag::window_frame(ns_window as *mut std::ffi::c_void));
    })
    .map_err(|e| e.to_string())?;
    let frame = tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string())).await.map_err(|e| e.to_string())??;
    frame.map(Pointer).ok_or_else(|| "no window".to_string())
}

fn window_state<R: Runtime>(shell: &Shell, w: &WebviewWindow<R>) -> Value {
    let b = *lock(&shell.board);
    json!({"maximized": w.is_maximized().unwrap_or(false), "minimized": w.is_minimized().unwrap_or(false), "focused": w.is_focused().unwrap_or(false), "on_top": w.is_always_on_top().unwrap_or(false), "board": b.on, "click_through": b.click_through, "opacity": opacity_of(b.alpha)})
}

/// Tell the page the window's state (the `window` shell event).
fn emit_window<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    sync_mac_menu(app);
    if let Some(w) = app.get_webview_window(MAIN) {
        let mut v = window_state(&app.state::<Arc<Shell>>(), &w);
        v["kind"] = json!("window");
        let _ = app.emit_to(MAIN, EV_SHELL, v);
    }
}

// ------------------------------------------------------------------ the mood board's window

/// Into or out of board mode: the window takes that mode's own "always on top"; leaving ends click-through and makes
/// the window opaque.
fn set_board_mode<R: Runtime>(app: &AppHandle<R>, on: bool) -> Result<(), String> {
    let shell = app.state::<Arc<Shell>>().inner().clone();
    let w = app.get_webview_window(MAIN).ok_or("no window")?;
    if !on && lock(&shell.board).click_through {
        set_click_through(app, false)?;
    }
    if !on && lock(&shell.board).alpha < 255 {
        set_opacity(app, 1.0)?;
    }
    lock(&shell.board).on = on;
    let top = {
        let p = lock(&shell.prefs);
        if on {
            p.board_on_top
        } else {
            p.on_top
        }
    };
    w.set_always_on_top(top).map_err(|e| e.to_string())?;
    shell.mark("board_mode", json!({"on": on, "on_top": top}));
    emit_window(app);
    Ok(())
}

/// The window ignores the pointer, or takes it again. On Windows this is `WS_EX_TRANSPARENT | WS_EX_LAYERED`
/// (hit tests pass through); it changes nothing about the keyboard. Never called under a lock: the window's own
/// thread does the work.
fn set_click_through<R: Runtime>(app: &AppHandle<R>, on: bool) -> Result<(), String> {
    let shell = app.state::<Arc<Shell>>().inner().clone();
    if on && !lock(&shell.board).on {
        return Err("click_through: no board is open".into());
    }
    let w = app.get_webview_window(MAIN).ok_or("no window")?;
    w.set_ignore_cursor_events(on).map_err(|e| e.to_string())?;
    lock(&shell.board).click_through = on;
    shell.mark("click_through", json!({"on": on}));
    refresh_tray(app);
    emit_window(app);
    Ok(())
}

/// The lowest opacity the board's slider gives: below it the window is hard to find again.
pub const MIN_OPACITY: f64 = 0.2;

fn opacity_of(alpha: u8) -> f64 {
    (alpha as f64 / 255.0 * 100.0).round() / 100.0
}

/// The window drawn with `value` (`MIN_OPACITY`..1; 1 = opaque) on its own thread (Win32 layered alpha,
/// `win::set_opacity`; macOS `NSWindow.alphaValue`). Less than 1 only while a board is open.
fn set_opacity<R: Runtime>(app: &AppHandle<R>, value: f64) -> Result<(), String> {
    let shell = app.state::<Arc<Shell>>().inner().clone();
    if !value.is_finite() {
        return Err("opacity: not a number".into());
    }
    let alpha = (value.clamp(MIN_OPACITY, 1.0) * 255.0).round() as u8;
    if alpha < 255 && !lock(&shell.board).on {
        return Err("opacity: no board is open".into());
    }
    let w = app.get_webview_window(MAIN).ok_or("no window")?;
    // macOS: `NSWindow.alphaValue` of the ordinary opaque window (no transparent window), on the main thread.
    // (only the real runtime: the mock's window handle is not an NSView, and `ns_window` would read it)
    #[cfg(target_os = "macos")]
    if std::any::TypeId::of::<R>() == std::any::TypeId::of::<tauri::Wry>() {
        let ns = w.ns_window().map_err(|e| e.to_string())?;
        let ns = ns as usize;
        app.run_on_main_thread(move || {
            if !crate::mac::set_window_alpha(ns as *mut std::ffi::c_void, alpha as f64 / 255.0) {
                eprintln!("opacity: no window");
            }
        })
        .map_err(|e| e.to_string())?;
    }
    // (the mock runtime of the tests has no Win32 window: the state alone)
    if let Ok(hwnd) = hwnd_of(&w) {
        app.run_on_main_thread(move || {
            if !win::set_opacity(hwnd, alpha) {
                eprintln!("opacity: Windows refused it");
            }
        })
        .map_err(|e| e.to_string())?;
    }
    lock(&shell.board).alpha = alpha;
    shell.mark("opacity", json!({"alpha": alpha}));
    Ok(())
}

/// The window is gone (or a new one is made): no board, no click-through.
fn forget_board<R: Runtime>(app: &AppHandle<R>) {
    let was = std::mem::take(&mut *lock(&app.state::<Arc<Shell>>().board));
    if was.click_through {
        refresh_tray(app);
    }
}

/// A browser's picture (or link, or virtual files) was dropped: the shell keeps the bytes under a token and the page
/// gets the token with the names and addresses, never a byte. Returns what the page got.
fn web_dropped<R: Runtime>(app: &AppHandle<R>, shell: &Shell, d: crate::webdrop::WebDrop, x: f64, y: f64) -> Value {
    let (_, view) = shell.web_drops.put(d);
    let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "drop", "web": view, "x": x, "y": y}));
    view
}

/// What the window's drop target says.
#[cfg(windows)]
fn on_drop_event<R: Runtime>(app: &AppHandle<R>, e: win::drop_target::Event) {
    use win::drop_target::Event;
    let shell = app.state::<Arc<Shell>>().inner().clone();
    match e {
        Event::Enter { paths, web } => {
            let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "drag", "on": true, "paths": paths, "web": web}));
        }
        // Our own drag out over the window (a drop target of its own: the sidebar's folders and the trash).
        // Only then: a browser's or Explorer's drag has no `own_drag`.
        Event::Over { x, y } => {
            if shell.drag_running.load(Ordering::SeqCst) {
                let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "own_drag", "x": x, "y": y}));
            }
        }
        Event::Leave => {
            if shell.drag_running.load(Ordering::SeqCst) {
                let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "own_drag", "x": null, "y": null}));
            }
            let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "drag", "on": false}));
        }
        Event::Drop(d) => {
            let outcome = match (&d.web, d.paths.is_empty()) {
                (Some(w), _) => web_outcome(w, d.skipped),
                (None, false) => format!("paths n={}", d.paths.len()),
                (None, true) => format!("ignored skipped={}", d.skipped),
            };
            log_drop(&shell, &d.formats, &outcome);
            match d.web {
                Some(w) => {
                    web_dropped(app, &shell, w, d.x, d.y);
                }
                None if !d.paths.is_empty() => dropped(app, &shell, &d.paths, d.x, d.y),
                None => {}
            }
        }
    }
}

/// What the Mac's drop target says (`mac_drop`): the same events and the same page
/// messages as the Windows one's `on_drop_event`.
#[cfg(target_os = "macos")]
fn on_mac_drop_event<R: Runtime>(app: &AppHandle<R>, e: crate::mac_drop::Event) {
    use crate::mac_drop::Event;
    let shell = app.state::<Arc<Shell>>().inner().clone();
    match e {
        Event::Enter { paths, web } => {
            let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "drag", "on": true, "paths": paths, "web": web}));
        }
        Event::Leave => {
            let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "drag", "on": false}));
        }
        Event::Drop(d) => {
            let outcome = match (&d.web, d.paths.is_empty()) {
                (Some(w), _) => web_outcome(w, d.skipped),
                (None, false) => format!("paths n={} skipped={}", d.paths.len(), d.skipped),
                (None, true) => format!("ignored skipped={}", d.skipped),
            };
            log_drop(&shell, &d.formats, &outcome);
            match d.web {
                Some(w) => {
                    web_dropped(app, &shell, w, d.x, d.y);
                }
                None if !d.paths.is_empty() => dropped(app, &shell, &d.paths, d.x, d.y),
                None => {
                    // (a drop that gave nothing usable: the hint goes)
                    let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "drag", "on": false}));
                }
            }
        }
    }
}

/// The drops of the window on its `WKWebView` (`mac_drop::attach`; wry's own handler is off). The real runtime only:
/// the mock's webview is no `WKWebView`.
#[cfg(target_os = "macos")]
fn attach_mac_drop_target<R: Runtime>(app: &AppHandle<R>, w: &WebviewWindow<R>) {
    if std::any::TypeId::of::<R>() != std::any::TypeId::of::<tauri::Wry>() {
        return;
    }
    let app = app.clone();
    let r = w.with_webview(move |wv| {
        let a = app.clone();
        let on = crate::mac_drop::attach(wv.inner(), move |e| on_mac_drop_event(&a, e));
        app.state::<Arc<Shell>>().mark("drop_targets", json!({"windows": usize::from(on)}));
    });
    if let Err(e) = r {
        eprintln!("drop target: {e}");
    }
}

/// What became of a browser's drop, for the log: counts and yes/no, never a name or an address.
fn web_outcome(w: &crate::webdrop::WebDrop, skipped: usize) -> String {
    let yn = |b: bool| if b { "y" } else { "n" };
    format!("web files={} bytes={} skipped={skipped} url={} src={}", w.files.len(), w.files.iter().map(|f| f.1.len()).sum::<usize>(), yn(w.url.is_some()), yn(w.src.is_some()))
}

/// The line of a drop in `drop.log` (the formats that came, their sizes, what became of them: no bytes, names or
/// addresses) and, in a test run, a `drop_log` mark.
fn log_drop(shell: &Shell, formats: &[(String, Option<u64>)], outcome: &str) {
    let line = crate::webdrop::log_line(&chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f").to_string(), formats, outcome);
    crate::webdrop::append_log(&shell.app_dir, &line);
    shell.mark("drop_log", json!({"line": line}));
}

/// The webview's own drop target off, ours on its windows (`win::drop_target`); on the window's thread.
#[cfg(windows)]
fn attach_drop_target<R: Runtime>(app: &AppHandle<R>, w: &WebviewWindow<R>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller4;
    use windows_core::Interface;
    let app = app.clone();
    let r = w.with_webview(move |wv| unsafe {
        let controller = wv.controller();
        // What wry does when it has a handler: WebView2 gives up its own drop target so ours is the one.
        let _ = controller.cast::<ICoreWebView2Controller4>().and_then(|c| c.SetAllowExternalDrop(false));
        let mut container = windows::Win32::Foundation::HWND::default();
        if controller.ParentWindow(&mut container).is_err() {
            eprintln!("drop target: the webview has no container window");
            return;
        }
        let a = app.clone();
        // Our own drag out of kept files comes back from the keep folder: its files are own drag files while it runs.
        let sh = app.state::<Arc<Shell>>().inner().clone();
        let n = win::drop_target::attach(
            container.0 as isize,
            move || sh.drag_running.load(Ordering::SeqCst).then(|| sh.control.drag_keep_dir()).flatten().map(std::path::PathBuf::from),
            move |e| on_drop_event(&a, e),
        );
        app.state::<Arc<Shell>>().mark("drop_targets", json!({"windows": n}));
    });
    if let Err(e) = r {
        eprintln!("drop target: {e}");
    }
}

fn dropped<R: Runtime>(app: &AppHandle<R>, shell: &Shell, paths: &[std::path::PathBuf], x: f64, y: f64) {
    for p in paths {
        shell.grants.grant(p);
    }
    // Folders are added by their files (as a copied folder is pasted).
    let files = gleanash::clip::files_of(paths);
    let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "drop", "paths": paths, "files": files, "x": x, "y": y}));
}

// ------------------------------------------------------------------ events

/// The dispatcher's events → the page (`gl:event`), the tray, the Run entry.
pub fn forward_events<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>) {
    let rx = shell.control.subscribe();
    let (app, shell) = (app.clone(), shell.clone());
    std::thread::Builder::new()
        .name("gl-events".into())
        .spawn(move || {
            for e in rx {
                let tray = match &e {
                    Event::Sync { status } => {
                        *lock(&app.state::<Ui<R>>().last_sync) = Some(status.clone());
                        true
                    }
                    Event::Opened { .. } => {
                        app.state::<Ui<R>>().opening.store(false, Ordering::Relaxed);
                        // The demo library does not count as "a library was opened here".
                        let demo = shell.control.handle_value(json!({"cmd": "status"})).ok().is_some_and(|s| s["demo"] == true);
                        shell.autostart_follow(!demo);
                        #[cfg(target_os = "macos")]
                        if !demo {
                            ask_login_item_once(&app, &shell);
                        }
                        true
                    }
                    Event::Closed => {
                        *lock(&app.state::<Ui<R>>().last_sync) = None;
                        true
                    }
                    Event::Library { .. } => false,
                    Event::Update { status } => {
                        // (the Mac build never updates itself, so there is no "new version" notice)
                        #[cfg(not(target_os = "macos"))]
                        update_notice(&app, &shell, status);
                        #[cfg(target_os = "macos")]
                        let _ = status;
                        false
                    }
                    _ => false,
                };
                if tray {
                    refresh_tray(&app);
                }
                if app.get_webview_window(MAIN).is_some() {
                    let v = gleanash::control::event_json(&e);
                    let _ = app.emit_str_to(MAIN, EV, v.to_string());
                }
            }
        })
        .expect("event thread");
}

// ------------------------------------------------------------------ macOS login item question

/// macOS, once, after the first scrapbook was opened or made: "Start Gleanash in the menu bar when you log in? [Turn on] [Not now]".
/// App Review 2.4.5(iii): nothing that stays running after log-in is switched on without the person's agreement.
/// The answer is "asked" for good (`Prefs::login_asked`): "Not now" is not asked again, the switch in
/// settings and the menu bar menu stay. Asked when a window shows and a scrapbook is open, a moment after (the page is up); if
/// either is missing now, the next open or window tries again.
#[cfg(target_os = "macos")]
pub fn ask_login_item_once<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>) {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if lock(&shell.prefs).login_asked || !crate::mac::in_bundle() && !shell.test || ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let (app, shell) = (app.clone(), shell.clone());
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        ask_login_item_now(&app, &shell, false);
        ASKING.store(false, Ordering::SeqCst);
    });
}

/// The question itself (blocks until it is answered). `forced`: a test asks it again and writes nothing.
#[cfg(target_os = "macos")]
fn ask_login_item_now<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>, forced: bool) {
    use crate::mac::{self, LoginItem};
    let open = shell.control.handle_value(json!({"cmd": "status"})).ok().is_some_and(|s| s["state"] == "open" && s["demo"] != true);
    let window = app.get_webview_window(MAIN).filter(|w| w.is_visible().unwrap_or(false));
    if !forced && (!open || window.is_none() || lock(&shell.prefs).login_asked) {
        return;
    }
    if !forced {
        let status = mac::login_item_status();
        // A bundle only (nothing to register otherwise). Already a login item (the person did it in System Settings): nothing to ask.
        if status == LoginItem::Unavailable && !shell.test {
            return;
        }
        lock(&shell.prefs).login_asked = true;
        shell.save_prefs();
        if matches!(status, LoginItem::On | LoginItem::NeedsApproval) {
            return;
        }
        // A test run records the question and shows nothing (`GLEANASH_TEST_REAL_LOGIN_PROMPT=1` shows it).
        if gleanash::TEST_HOOKS && shell.test && std::env::var("GLEANASH_TEST_REAL_LOGIN_PROMPT").as_deref() != Ok("1") {
            shell.mark("login_prompt", json!({"shown": false, "test": true}));
            return;
        }
    }
    shell.mark("login_prompt", json!({"shown": true}));
    let (turn_on, later) = (tr("켜기"), tr("나중에"));
    let mut d = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Info)
        .set_title(tr("로그인할 때 Gleanash를 메뉴 막대에서 시작할까요?"))
        .set_description(tr("휴대폰과 계속 동기화됩니다. 설정에서 언제든 바꿀 수 있습니다."))
        .set_buttons(rfd::MessageButtons::OkCancelCustom(turn_on.into(), later.into()));
    if let Some(w) = &window {
        d = d.set_parent(w);
    }
    let answer = d.show();
    let on = matches!(&answer, rfd::MessageDialogResult::Custom(l) if l == turn_on) || answer == rfd::MessageDialogResult::Ok;
    shell.mark("login_prompt_answer", json!({"on": on}));
    if on && !forced {
        if let Err(e) = shell.set_autostart(true) {
            eprintln!("login item: {e}");
        }
        refresh_tray(app);
    }
}

// ------------------------------------------------------------------ tray

/// The tray's status line,
/// from the dispatcher's status and its last `sync` event.
pub fn status_line(status: &Value, sync: Option<&Value>, opening: bool) -> String {
    match status["state"].as_str().unwrap_or("closed") {
        "open" => {
            let Some(p) = sync else { return tr("연결된 기기 없음").into() };
            if !p["running"].as_bool().unwrap_or(false) {
                return tr("오프라인 · 릴레이가 설정되지 않음").into();
            }
            if p["diverged"].as_bool().unwrap_or(false) {
                return tr("다른 기기와 기록이 어긋남 · 다시 비교가 필요합니다").into();
            }
            let peers = p["peers"].as_array().map(|a| a.len()).unwrap_or(0);
            let mut parts = vec![if peers == 0 {
                tr("연결된 기기 없음").to_string()
            } else if p["syncing"].as_bool().unwrap_or(false) {
                if peers == 1 { tr("기기 1대와 동기화 중").to_string() } else { gleanash::trf!("기기 {0}대와 동기화 중", peers) }
            } else {
                if peers == 1 { tr("기기 1대와 연결됨").to_string() } else { gleanash::trf!("기기 {0}대와 연결됨", peers) }
            }];
            let incoming = p["transfers"].as_array().map(|a| a.iter().filter(|t| !t["out"].as_bool().unwrap_or(false)).count()).unwrap_or(0);
            if incoming > 0 {
                parts.push(gleanash::trf!("받는 중 {0}개", incoming));
            }
            // No "only on this device" count: on an archive it would also count records it rewrote itself (the
            // back-fills) that another archive has not seen yet. That warning is the web app's (best-effort storage).
            if p["sole_archive"].as_bool().unwrap_or(false) {
                parts.push(tr("원본은 이 컴퓨터에만 보관됨").into());
            }
            parts.join(" · ")
        }
        "locked" => tr("잠김 · 비밀번호를 입력해 주세요").into(),
        _ if opening => tr("여는 중…").into(),
        // Another process has the library open.
        _ => match status["error"].as_str() {
            Some(e) if !e.is_empty() => e.to_string(),
            _ => tr("열린 스크랩북 없음").into(),
        },
    }
}

fn keep_running(shell: &Shell) -> bool {
    shell.control.handle_value(json!({"cmd": "settings"})).ok().and_then(|v| v["keep_running"].as_bool()).unwrap_or(true)
}

fn make_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", tr("열기"), true, None::<&str>)?;
    let status = MenuItem::with_id(app, "status", "", false, None::<&str>)?;
    let auto = CheckMenuItem::with_id(app, "autostart", if cfg!(target_os = "macos") { tr("로그인할 때 시작") } else { tr("Windows 시작 시 실행") }, true, false, None::<&str>)?;
    let bg = CheckMenuItem::with_id(app, "background", tr("백그라운드에서 계속 실행"), true, true, None::<&str>)?;
    let click_off = MenuItem::with_id(app, "click_off", tr("클릭 통과 끄기"), false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", tr("끝내기"), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &status, &click_off, &PredefinedMenuItem::separator(app)?, &auto, &bg, &PredefinedMenuItem::separator(app)?, &quit])?;
    // Windows: a left click opens the window, a right click the menu. macOS: the menu bar's way, a click opens the menu (its first item is "열기").
    let mut b = TrayIconBuilder::with_id("main").tooltip("Gleanash").menu(&menu).show_menu_on_left_click(cfg!(target_os = "macos"));
    #[cfg(target_os = "macos")]
    {
        // A black-on-transparent image the system colours itself (light and dark menu bar, highlighted); the coloured app icon would not.
        b = match tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png")) {
            Ok(i) => b.icon_templated(i),
            Err(e) => {
                eprintln!("tray icon: {e}");
                b
            }
        };
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(i) = app.default_window_icon() {
        b = b.icon(i.clone());
    }
    let icon = b
        .on_menu_event(|app, e| tray_menu(app, e.id.as_ref()))
        .on_tray_icon_event(|t, e| {
            #[cfg(not(target_os = "macos"))]
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_window(t.app_handle());
            }
            #[cfg(target_os = "macos")]
            let _ = (t, e);
        })
        .build(app)?;
    #[cfg(windows)]
    if let Ok(h) = icon.with_inner_tray_icon(|t| t.window_handle() as isize) {
        app.state::<Ui<R>>().tray_hwnd.store(h, Ordering::Relaxed);
    }
    // A click on a tray notification (the update's "new version") opens the window.
    #[cfg(windows)]
    {
        let h = app.state::<Ui<R>>().tray_hwnd.load(Ordering::Relaxed);
        let a = app.clone();
        if h != 0 && !win::on_balloon_click(h, move || show_window(&a)) {
            eprintln!("tray: the notification click is not hooked");
        }
    }
    *lock(&app.state::<Ui<R>>().tray) = Some(TrayParts { icon, status, auto, bg, click_off });
    refresh_tray(app);
    Ok(())
}

/// A choice in the tray's menu.
fn tray_menu<R: Runtime>(app: &AppHandle<R>, id: &str) {
    match id {
        "open" => show_window(app),
        "quit" => exit_clean(app),
        "click_off" => {
            if let Err(e) = set_click_through(app, false) {
                eprintln!("click-through: {e}");
            }
        }
        "autostart" => {
            let s = app.state::<Arc<Shell>>().inner().clone();
            let on = {
                let p = lock(&s.prefs);
                !s.autostart_on(p.autostart && p.autostart_armed)
            };
            if let Err(e) = s.set_autostart(on) {
                eprintln!("start with Windows: {e}");
            }
            refresh_tray(app);
        }
        "background" => {
            let s = app.state::<Arc<Shell>>().inner().clone();
            let on = !keep_running(&s);
            let _ = s.control.handle_value(json!({"cmd": "set_settings", "keep_running": on}));
            // No icon any more: the window must not stay out of reach.
            if !on {
                show_window(app);
            }
            refresh_tray(app);
        }
        _ => {}
    }
}

/// Bring the tray in line with the state (status line, switches, shown only
/// while "keep running in the background" is on).
pub fn refresh_tray<R: Runtime>(app: &AppHandle<R>) {
    let (Some(shell), Some(ui)) = (app.try_state::<Arc<Shell>>(), app.try_state::<Ui<R>>()) else { return };
    let status = shell.control.handle_value(json!({"cmd": "status"})).unwrap_or_default();
    let line = status_line(&status, lock(&ui.last_sync).as_ref(), ui.opening.load(Ordering::Relaxed));
    let bg = keep_running(&shell);
    // (macOS: what the system says about the login item, not the saved setting)
    #[cfg(target_os = "macos")]
    let auto = crate::mac::login_item_status_cached() == crate::mac::LoginItem::On;
    #[cfg(not(target_os = "macos"))]
    let auto = {
        let p = lock(&shell.prefs);
        p.autostart && p.autostart_armed
    };
    let through = lock(&shell.board).click_through;
    // (a copy of the handles: the menu calls go to the window's thread, and no lock may wait for that)
    let tray = lock(&ui.tray).as_ref().map(|t| (t.icon.clone(), t.status.clone(), t.auto.clone(), t.bg.clone(), t.click_off.clone()));
    if let Some((icon, status_item, auto_item, bg_item, click_off)) = tray {
        let _ = status_item.set_text(&line);
        let _ = auto_item.set_checked(auto);
        let _ = bg_item.set_checked(bg);
        let _ = click_off.set_enabled(through);
        let tip: String = format!("Gleanash · {line}").chars().take(120).collect();
        let _ = icon.set_tooltip(Some(tip));
        // While clicks pass through, the icon is a way out: shown even with the background switch off.
        let _ = icon.set_visible(bg || through);
    }
}

// ------------------------------------------------------------------ window

/// The window again (tray, second start): the existing one to the front, or a new one.
pub fn show_window<R: Runtime>(app: &AppHandle<R>) {
    // A window shown again checks for a new version when the last check is old (docs/DESKTOP_UPDATE.md §4-1). Not on the Mac.
    #[cfg(not(target_os = "macos"))]
    if let Some(s) = app.try_state::<Arc<Shell>>() {
        s.control.update_window_shown();
    }
    // macOS: the Dock icon comes back with the window (it went when the window closed to the menu bar).
    #[cfg(target_os = "macos")]
    mac_policy(app, false);
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        #[cfg(target_os = "macos")]
        mac_activate(app);
        return;
    }
    if let Err(e) = make_window(app) {
        window_failed(&e);
    }
    #[cfg(target_os = "macos")]
    mac_activate(app);
}

/// macOS: Dock icon and menu bar of the app (`Regular`), or the menu bar icon alone (`Accessory`: no Dock icon, no app menu).
/// The window closing to the menu bar sets `Accessory`, every way back to a window sets `Regular` (`show_window`).
#[cfg(target_os = "macos")]
fn mac_policy<R: Runtime>(app: &AppHandle<R>, accessory: bool) {
    let policy = if accessory { tauri::ActivationPolicy::Accessory } else { tauri::ActivationPolicy::Regular };
    if let Err(e) = app.set_activation_policy(policy) {
        eprintln!("activation policy: {e}");
    }
    if let Some(s) = app.try_state::<Arc<Shell>>() {
        s.mark("activation_policy", json!({"policy": if accessory { "accessory" } else { "regular" }}));
    }
}

/// macOS: the app in front. An app that was `Accessory` is not active when the window comes back; the window alone would open behind.
/// A test's window (`--pos`) leaves the front to whoever has it.
#[cfg(target_os = "macos")]
fn mac_activate<R: Runtime>(app: &AppHandle<R>) {
    if app.try_state::<Arc<Shell>>().is_some_and(|s| s.args.pos.is_some()) {
        return;
    }
    let _ = app.run_on_main_thread(|| {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            #[allow(deprecated)] // `activate()` is macOS 14; the app runs from 13
            objc2_app_kit::NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        }
    });
}

/// The window could not be made. Without the WebView2 Runtime (a start in the background on a PC without it, then
/// the tray's "open"), the person is told and offered the download; the tray and sync go on.
fn window_failed(e: &str) {
    eprintln!("window: {e}");
    if crate::runtime::webview2_version().is_none() {
        crate::runtime::tell_missing();
    }
}

fn webview_data_dir(shell: &Shell) -> std::path::PathBuf {
    match crate::profile() {
        Some(p) => p.join("webview2"),
        None => std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(|| shell.app_dir.clone()).join("Gleanash").join("WebView2-beta"),
    }
}

/// Where the app window may navigate: the origin of the embedded pages
/// ([`proto::APP_ORIGIN`]), scheme, host and port exactly. Tauri's own check of
/// who may call a command (`is_local_url`, 2.13) compares scheme and domain
/// only: a page at `http://tauri.localhost:<port>` is trusted like the app's.
/// Today the embedded pages answer there too (wry serves every `http://tauri.*`
/// URL itself), not a server on this computer; this check does not rest on that.
/// (macOS: `tauri://localhost`, no port.)
pub fn may_navigate(u: &tauri::Url) -> bool {
    // Scheme, host and port (none: the default one is dropped by the parser). Not `Url::origin`: a non-`http` scheme
    // (`tauri://` on macOS) has an opaque one, and a `blob:` URL has the origin of the URL inside it.
    u.scheme() == proto::APP_SCHEME && u.host_str() == Some(proto::APP_HOST) && u.port().is_none()
}

/// The address of a new-window request that may go to the default browser: `https://`, and what a record's address
/// must be (`backend::check_web`).
pub fn browser_address(url: &str) -> Option<&str> {
    (url.starts_with("https://") && gleanash::backend::check_web(url).is_ok()).then_some(url)
}

/// A new-window request. The app's page makes none (it opens addresses through `open_url`); a link item's embedded
/// player does ("watch on the site", a reply, the video of an X post with photos).
/// The webview never opens a window. A test run only records the address.
fn new_window(shell: &Shell, url: &str) {
    let Some(url) = browser_address(url) else { return };
    if shell.test {
        shell.mark("open_url", json!({"url": url}));
    } else {
        let _ = gleanash::backend::open_web(url);
    }
}

/// Tauri's `freezePrototype` for the app's own page only. WebView2 runs initialization scripts in every frame, and a
/// frozen `Object.prototype` breaks the other sites' players of link items (a black YouTube player, an X post that
/// never says its height), so the setting is off in tauri.conf.json and the top frame freezes here.
const FREEZE_PROTOTYPE: &str = "if (window === window.top) Object.freeze(Object.prototype);";

/// The platform the page is told it runs on (`window.__GL_PLATFORM__`; web/js/1g-tauri.js `GL_PLATFORM`): the page lays out
/// its window frame and writes its shortcuts by it.
pub const PLATFORM: &str = if cfg!(target_os = "macos") {
    "mac"
} else if cfg!(windows) {
    "win"
} else {
    "other"
};

/// What the shell tells the page before its own scripts run: where the protocol is (`http://gl.localhost` on Windows,
/// `gl://localhost` on macOS; web/js/1g-tauri.js `GL_BASE`) and which platform it is (`mac`, `win`). Run before [`FREEZE_PROTOTYPE`].
pub fn init_script() -> String {
    format!(
        "if (window === window.top) {{ window.__GL_BASE__ = {}; window.__GL_PLATFORM__ = {}; }}",
        serde_json::to_string(proto::BASE).unwrap(),
        serde_json::to_string(PLATFORM).unwrap()
    )
}

/// Where the traffic lights sit in the window (logical points from its top left): inside the sidebar's top strip, level with
/// the toolbar's buttons. The page keeps the same room free (web/style.css `html.mac`: `--side-top`, the toolbar's inset).
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS: (f64, f64) = (16.0, 34.0);

/// The macOS window frame: no title bar, the traffic lights over the page, no title text. Public AppKit API only (no
/// transparent window, no `macOSPrivateApi`). The sidebar and the page's own drag areas move the window.
#[cfg(target_os = "macos")]
fn mac_frame<'a, R: Runtime, M: Manager<R>>(b: WebviewWindowBuilder<'a, R, M>) -> WebviewWindowBuilder<'a, R, M> {
    b.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true).traffic_light_position(tauri::LogicalPosition::new(TRAFFIC_LIGHTS.0, TRAFFIC_LIGHTS.1))
}

/// The app menu (macOS): installed once; its "always on top" check follows the window.
#[cfg(target_os = "macos")]
fn install_mac_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let (menu, on_top) = crate::mac::app_menu(app)?;
    *lock(&app.state::<Ui<R>>().menu_on_top) = Some(on_top);
    app.set_menu(menu)?;
    app.on_menu_event(|app, e| mac_menu_event(app, e.id.as_ref()));
    sync_mac_menu(app);
    Ok(())
}

/// The check of "always on top" shows the window's own state (or, with no window, the remembered choice).
#[cfg(target_os = "macos")]
fn sync_mac_menu<R: Runtime>(app: &AppHandle<R>) {
    let (Some(ui), Some(shell)) = (app.try_state::<Ui<R>>(), app.try_state::<Arc<Shell>>()) else { return };
    let on = match app.get_webview_window(MAIN) {
        Some(w) => w.is_always_on_top().unwrap_or(false),
        None => {
            let board = lock(&shell.board).on;
            let p = lock(&shell.prefs);
            if board {
                p.board_on_top
            } else {
                p.on_top
            }
        }
    };
    let item = lock(&ui.menu_on_top).clone();
    if let Some(i) = item {
        let _ = i.set_checked(on);
    }
}

/// A choice in the app menu that the shell answers itself (the predefined items go straight to AppKit). Settings, the sidebar and
/// the info panel are the page's: it hears `gl:shell {kind: "menu", id}`; with the window gone (in the menu bar only) the window
/// comes back first and the choice is dropped.
#[cfg(target_os = "macos")]
fn mac_menu_event<R: Runtime>(app: &AppHandle<R>, id: &str) {
    use crate::mac::{M_INSPECTOR, M_ON_TOP, M_QUIT, M_SETTINGS, M_SIDEBAR};
    let shell = app.state::<Arc<Shell>>().inner().clone();
    match id {
        M_QUIT => exit_clean(app),
        M_ON_TOP => {
            let on = app.get_webview_window(MAIN).and_then(|w| w.is_always_on_top().ok()).unwrap_or(false);
            if let Err(e) = set_on_top(app, &shell, !on) {
                eprintln!("always on top: {e}");
            }
            emit_window(app);
        }
        M_SETTINGS | M_SIDEBAR | M_INSPECTOR => {
            if app.get_webview_window(MAIN).is_none() {
                show_window(app);
                return;
            }
            let name = match id {
                M_SETTINGS => "settings",
                M_SIDEBAR => "sidebar",
                _ => "inspector",
            };
            let _ = app.emit_to(MAIN, EV_SHELL, json!({"kind": "menu", "id": name}));
        }
        _ => {}
    }
}

/// Make the window and its webview (first start, or out of the tray).
pub fn make_window<R: Runtime>(app: &AppHandle<R>) -> Result<WebviewWindow<R>, String> {
    let shell = app.state::<Arc<Shell>>().inner().clone();
    let ui = app.state::<Ui<R>>();
    let n = ui.windows_made.fetch_add(1, Ordering::Relaxed) + 1;
    let t = Instant::now();
    lock(&ui.asked).get_or_insert(t);
    let url = if shell.args.page == "dev" { "dev/index.html" } else { "index.html" };
    // Tauri's defaults on Windows, plus the debugging port in test mode only.
    let mut browser_args = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".to_string();
    if let (true, Some(p)) = (shell.test, shell.args.cdp) {
        browser_args.push_str(&format!(" --remote-debugging-port={p}"));
    }
    let prefs = lock(&shell.prefs).clone();
    let mut b = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App(url.into()))
        .title("Gleanash")
        // Windows draws its own caption buttons in the page. macOS keeps the system's traffic lights over the page
        // (Overlay: the title bar is gone, the buttons stay), see `mac_frame`.
        .decorations(cfg!(target_os = "macos"))
        .shadow(true)
        .resizable(true)
        .min_inner_size(760.0, 480.0)
        .inner_size(1280.0, 800.0)
        .background_color(tauri::webview::Color(0xee, 0xf0, 0xf2, 0xff))
        .always_on_top(prefs.on_top)
        // Our own drop target (win::drop_target) instead of wry's, which takes file paths only. (The window is
        // made here, not in tauri.conf.json, so `dragDropEnabled: false` has no window to sit on.)
        .disable_drag_drop_handler()
        .data_directory(webview_data_dir(&shell))
        .additional_browser_args(&browser_args)
        .initialization_script(init_script())
        .initialization_script(FREEZE_PROTOTYPE)
        // Only the embedded pages; links never navigate the app window. (Frames are not asked here; macOS: `mac::rule_for_the_top_frame`.)
        .on_navigation(may_navigate)
        .on_new_window({
            let shell = shell.clone();
            move |url, _| {
                new_window(&shell, url.as_str());
                tauri::webview::NewWindowResponse::Deny
            }
        });
    #[cfg(target_os = "macos")]
    {
        b = mac_frame(b);
    }
    if let Some((x, y, w, h)) = shell.args.pos {
        // Test runs: a fixed place, not focused.
        b = b.position(x as f64, y as f64).inner_size(w as f64, h as f64).focused(false);
    } else if let Some(g) = prefs.window.filter(|g| on_screen(app, g)) {
        b = b.position(g.x as f64, g.y as f64).inner_size(g.w as f64, g.h as f64).maximized(g.maximized);
    } else {
        b = b.center();
    }
    forget_board(app);
    let w = b.build().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    crate::mac::rule_for_the_top_frame(&w);
    #[cfg(all(target_os = "macos", debug_assertions))]
    if shell.test && shell.args.pos.is_some() {
        crate::mac::page_test::keep_drawing(&w);
    }
    shell.mark("window_built", json!({"ms": t.elapsed().as_secs_f64() * 1000.0, "window": n}));
    if let Ok(hwnd) = hwnd_of(&w) {
        win::set_window_icons(hwnd);
    }
    #[cfg(windows)]
    attach_drop_target(app, &w);
    #[cfg(target_os = "macos")]
    attach_mac_drop_target(app, &w);
    // Windows 11 snap layouts on the page's maximize button: an experiment, off unless asked
    // (GLEANASH_SNAP_SINK=1). The sink gets the pointer, but Windows shows no flyout for it
    // (DESKTOP_IPC.md §11.3); without it the page's own button works as before.
    if std::env::var("GLEANASH_SNAP_SINK").as_deref() == Ok("1") {
        if let Ok(parent) = hwnd_of(&w) {
            let app3 = app.clone();
            let _ = app.run_on_main_thread(move || {
                let app4 = app3.clone();
                let s = win::snap_overlay(parent, move |on| {
                    let _ = app4.emit_to(MAIN, EV_SHELL, json!({"kind": "caption", "hover": on}));
                });
                app3.state::<Ui<R>>().snap.store(s, Ordering::Relaxed);
            });
        }
    }
    let app2 = app.clone();
    w.on_window_event(move |e| match e {
        tauri::WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            close_requested(&app2);
        }
        // (drops and drags over the window come from `win::drop_target` / `mac_drop`, not from Tauri's handler: `on_drop_event`)
        tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) | tauri::WindowEvent::ScaleFactorChanged { .. } => {
            if let (Some(w), s) = (app2.get_webview_window(MAIN), app2.state::<Ui<R>>().snap.load(Ordering::Relaxed)) {
                if let Ok(hwnd) = hwnd_of(&w) {
                    win::snap_place(s, hwnd);
                    if let tauri::WindowEvent::ScaleFactorChanged { .. } = e {
                        win::set_window_icons(hwnd);
                    }
                }
            }
            remember_geometry(&app2);
            emit_window(&app2);
        }
        tauri::WindowEvent::Destroyed => {
            app2.state::<Ui<R>>().snap.store(0, Ordering::Relaxed);
            forget_board(&app2);
            let s = app2.state::<Arc<Shell>>().inner().clone();
            s.save_prefs();
            let n = app2.state::<Arc<Pool>>().drop_all();
            s.control.release_ranges(None);
            s.mark("window_destroyed", json!({"dropped_requests": n}));
            reap_webview(&app2);
        }
        _ => {}
    });
    // macOS: a window and an open scrapbook may be the first time together (the window came after the scrapbook opened).
    #[cfg(target_os = "macos")]
    ask_login_item_once(app, &shell);
    Ok(w)
}

/// The saved place still lies on a monitor (screens change).
fn on_screen<R: Runtime>(app: &AppHandle<R>, g: &Geometry) -> bool {
    let (cx, cy) = (g.x as f64 + g.w as f64 / 2.0, g.y as f64 + g.h as f64 / 2.0);
    app.available_monitors().unwrap_or_default().iter().any(|m| {
        let s = m.scale_factor();
        let (p, z) = (m.position().to_logical::<f64>(s), m.size().to_logical::<f64>(s));
        cx >= p.x && cy >= p.y && cx < p.x + z.width && cy < p.y + z.height
    })
}

/// Keep the window's normal place (logical px) and whether it is maximized.
fn remember_geometry<R: Runtime>(app: &AppHandle<R>) {
    let Some(w) = app.get_webview_window(MAIN) else { return };
    let shell = app.state::<Arc<Shell>>();
    if shell.args.pos.is_some() || w.is_minimized().unwrap_or(false) {
        return;
    }
    let max = w.is_maximized().unwrap_or(false);
    let mut p = lock(&shell.prefs);
    if max {
        if let Some(g) = p.window.as_mut() {
            g.maximized = true;
        }
        return;
    }
    let s = w.scale_factor().unwrap_or(1.0);
    if let (Ok(pos), Ok(size)) = (w.outer_position(), w.inner_size()) {
        let (pos, size) = (pos.to_logical::<f64>(s), size.to_logical::<f64>(s));
        p.window = Some(Geometry { x: pos.x.round() as i32, y: pos.y.round() as i32, w: size.width.round() as u32, h: size.height.round() as u32, maximized: false });
    }
}

/// The × button or Alt+F4: to the tray if the app keeps running, else quit. `Some(n)`: gone to the tray,
/// `n` decrypted copies another app still has open; `None`: the app quits (every copy goes with it).
pub fn close_requested<R: Runtime>(app: &AppHandle<R>) -> Option<usize> {
    let shell = app.state::<Arc<Shell>>().inner().clone();
    if keep_running(&shell) && shell.control.session().is_some() {
        Some(close_to_tray(app))
    } else {
        exit_clean(app);
        None
    }
}

/// Destroy the window and its webview; the backend keeps running. Closing the window means the person is done
/// with what was decrypted for it: every decrypted temp copy goes. Returns how
/// many another app still has open (they go when it lets go; the `plain_copies` event tells).
pub fn close_to_tray<R: Runtime>(app: &AppHandle<R>) -> usize {
    remember_geometry(app);
    let shell = app.state::<Arc<Shell>>().inner().clone();
    shell.mark("close_to_tray", json!({}));
    let left = shell.control.window_closed().deferred;
    if let Some(w) = app.get_webview_window(MAIN) {
        forget_board(app);
        let _ = w.destroy();
    }
    // macOS: no window, so no Dock icon either; the menu bar icon is what is left.
    #[cfg(target_os = "macos")]
    mac_policy(app, true);
    tray_notice_once(app, &shell);
    left
}

/// The first time the window goes to the tray: a Windows notification from
/// the tray icon that the app keeps running there.
/// Tauri's tray has no balloon; the shell asks Windows directly for the icon
/// Tauri made (`win::tray_balloon`). Nothing the page can call.
#[cfg(target_os = "macos")]
fn tray_notice_once<R: Runtime>(app: &AppHandle<R>, shell: &Shell) {
    let _ = shell;
    let shell = app.state::<Arc<Shell>>().inner().clone();
    if lock(&shell.prefs).tray_hint_shown {
        return;
    }
    // A test run records the notice and never raises the system's permission dialog (`GLEANASH_TEST_REAL_NOTICE=1` does).
    if gleanash::TEST_HOOKS && shell.test && std::env::var("GLEANASH_TEST_REAL_NOTICE").as_deref() != Ok("1") {
        shell.mark("tray_notice", json!({"shown": false, "test": true}));
        return;
    }
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let (a2, s2) = (a.clone(), shell.clone());
        crate::mac::notify(
            tr("Gleanash가 계속 실행 중입니다"),
            tr("휴대폰과 계속 동기화하려고 메뉴 막대에서 실행됩니다. 아이콘을 눌러 다시 열거나 끝낼 수 있습니다."),
            "tray-hint",
            move || show_window(&a2),
            move |n| {
                s2.mark("tray_notice", json!({"shown": n == crate::mac::Notice::Posted, "outcome": format!("{n:?}")}));
                // Said, or refused by the person: once. An error of the system: the next close tries again.
                if n != crate::mac::Notice::Failed {
                    lock(&s2.prefs).tray_hint_shown = true;
                    s2.save_prefs();
                }
            },
        );
    });
}

#[cfg(not(target_os = "macos"))]
fn tray_notice_once<R: Runtime>(app: &AppHandle<R>, shell: &Shell) {
    if lock(&shell.prefs).tray_hint_shown {
        return;
    }
    let hwnd = app.state::<Ui<R>>().tray_hwnd.load(Ordering::Relaxed);
    let shown = hwnd != 0
        && win::tray_balloon(
            hwnd,
            tr("Gleanash가 계속 실행 중입니다"),
            tr("휴대폰과 계속 동기화하려고 알림 영역에서 실행됩니다. 아이콘을 클릭하면 다시 열리고, 오른쪽 클릭으로 끝낼 수 있습니다."),
        );
    shell.mark("tray_notice", json!({"shown": shown}));
    if shown {
        lock(&shell.prefs).tray_hint_shown = true;
        shell.save_prefs();
    }
}

/// A release was downloaded and checked (`ready`) while no window shows it: one Windows notification "new version"
/// per release (docs/DESKTOP_UPDATE.md §4-3; clicking it opens the window, `win::on_balloon_click`). A visible window
/// shows the band instead, which counts as told. The release number is kept in the prefs: a restart or a later check
/// that finds the same release says nothing again, and an older one never says anything after a newer.
#[cfg(not(target_os = "macos"))]
fn update_notice<R: Runtime>(app: &AppHandle<R>, shell: &Shell, status: &Value) {
    if status["state"] != "ready" {
        return;
    }
    let Some(seq) = status["new"]["seq"].as_u64() else { return };
    if lock(&shell.prefs).update_notified_seq >= seq {
        return;
    }
    let hidden = app.get_webview_window(MAIN).is_none_or(|w| !w.is_visible().unwrap_or(true));
    let mut shown = false;
    if hidden {
        let hwnd = app.state::<Ui<R>>().tray_hwnd.load(Ordering::Relaxed);
        // A test run records the notice and puts nothing on the screen (`test_tray_notice` tries Windows' own call).
        shown = hwnd != 0 && (shell.test || win::tray_balloon(hwnd, tr("새 버전이 있습니다"), &update_notice_body(status)));
        shell.mark("update_notice", json!({"seq": seq, "shown": shown}));
    }
    if shown || !hidden {
        lock(&shell.prefs).update_notified_seq = seq;
        shell.save_prefs();
    }
}

#[cfg(not(target_os = "macos"))]
fn update_notice_body(status: &Value) -> String {
    let v = status["new"]["version"].as_str().unwrap_or("");
    gleanash::trf!("Gleanash {0}을(를) 받아 두었습니다. 이 알림을 누르면 창이 열리고 업데이트할 수 있습니다.", v)
}

/// WebView2 ends its processes after the webview is gone, usually within
/// 2 s; once one stayed 20 s holding 1.6 GB. If they are still
/// there after 10 s and no new window was made, end them.
fn reap_webview<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    let before = app.state::<Ui<R>>().windows_made.load(Ordering::Relaxed);
    std::thread::spawn(move || {
        let t = Instant::now();
        let shell = app.state::<Arc<Shell>>().inner().clone();
        while t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
            if win::webview_children().is_empty() {
                shell.mark("webview_gone", json!({"ms": t.elapsed().as_secs_f64() * 1000.0}));
                return;
            }
        }
        if app.state::<Ui<R>>().windows_made.load(Ordering::Relaxed) != before || app.get_webview_window(MAIN).is_some() {
            return;
        }
        // Children of an ended browser process may be listed late: look again a few times.
        let mut n = 0;
        for _ in 0..5 {
            let left = win::webview_children();
            if left.is_empty() {
                break;
            }
            n += left.iter().filter(|p| win::terminate(**p)).count();
            std::thread::sleep(Duration::from_millis(200));
        }
        shell.mark("webview_reaped", json!({"processes": n, "left": win::webview_children().len()}));
    });
}

/// Quit for real: the window goes, the library is closed cleanly, then the process ends.
pub fn exit_clean<R: Runtime>(app: &AppHandle<R>) {
    let shell = app.state::<Arc<Shell>>().inner().clone();
    if shell.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    remember_geometry(app);
    shell.save_prefs();
    shell.mark("quit", json!({}));
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.destroy();
    }
    let app = app.clone();
    std::thread::spawn(move || {
        // macOS, after "erase from this Mac": the window is gone, now its website data (before the app data folder, which
        // `shutdown` deletes at its end). The loop is held for it (main.rs), which has to run the removal on the main thread.
        #[cfg(target_os = "macos")]
        if shell.erased.load(Ordering::SeqCst) {
            match crate::mac::clear_web_data(&app, Duration::from_secs(20)) {
                Ok(()) => shell.mark("erase_web_data", json!({"ok": true})),
                Err(e) => {
                    eprintln!("erase: {e}");
                    shell.mark("erase_web_data", json!({"ok": false, "error": e}));
                }
            }
        }
        shell.shutdown();
        shell.mark("shut", json!({}));
        app.state::<Arc<Pool>>().stop();
        app.exit(0);
    });
}

// ------------------------------------------------------------------ start

/// The app's builder on `base` (`tauri::Builder::default()`; the tests: `tauri::test::mock_builder()`).
pub fn builder<R: Runtime>(base: tauri::Builder<R>, the_shell: Arc<Shell>, the_pool: Arc<Pool>) -> tauri::Builder<R> {
    // macOS: the app comes to the front as it starts, but not when it starts without a window (the login item, `--background`):
    // the person goes on where they are. Nor does a test's window (`--pos`).
    #[cfg(target_os = "macos")]
    let base = base.activate_ignoring_other_apps(!the_shell.args.background && the_shell.args.pos.is_none());
    base
        .manage(the_shell)
        .manage(the_pool)
        .manage(Ui::<R>::default())
        .register_asynchronous_uri_scheme_protocol("gl", |ctx, req, responder| {
            let pool = ctx.app_handle().state::<Arc<Pool>>().inner().clone();
            pool.submit(req, Box::new(move |r| responder.respond(r)));
        })
        .invoke_handler(tauri::generate_handler![gl, gl_json, shell])
}

/// After the app is built: tray, session end, Run entry, window, library.
pub fn setup<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let shell = app.state::<Arc<Shell>>().inner().clone();
    if shell.args.quit {
        // `--quit` reached no running copy: nothing to do.
        shell.quitting.store(true, Ordering::SeqCst);
        app.exit(0);
        return Ok(());
    }
    set_after(app);
    forward_events(app, &shell);
    #[cfg(target_os = "macos")]
    if let Err(e) = install_mac_menu(app) {
        eprintln!("app menu: {e}");
    }
    // What the last run left decrypted in the temp folder goes. Here, in the process that
    // stays: a second start has built its dispatcher too, and ends before this point.
    shell.control.plain_startup();
    make_tray(app)?;
    // macOS, a start without a window (the login item's, or `--background`): the menu bar icon alone, no Dock icon.
    #[cfg(target_os = "macos")]
    if shell.args.background && keep_running(&shell) {
        mac_policy(app, true);
    }
    // The update: whether the window is hidden (the swapped-in exe then starts in the tray too), and the exit
    // once the exe is swapped (the library is closed cleanly on the way, like any other exit).
    #[cfg(not(target_os = "macos"))]
    {
        let (a, b) = (app.clone(), app.clone());
        shell.control.set_update_shell(move || a.get_webview_window(MAIN).is_none_or(|w| !w.is_visible().unwrap_or(true)), move || exit_clean(&b));
    }
    {
        let s = shell.clone();
        win::watch_session_end(move || {
            s.mark("session_end", json!({}));
            s.shutdown();
        });
    }
    // The clipboard changed to something that is not ours: the copied originals go a minute later.
    {
        let s = shell.clone();
        win::watch_clipboard(move || s.control.clipboard_updated());
    }
    match shell.migrate_autostart() {
        Ok(()) => shell.autostart_follow(false),
        Err(e) => eprintln!("start with Windows migration: {e}"),
    }
    let stdin_events = shell.test.then(|| shell.control.subscribe());
    // Key derivation (~1.2 s) runs while the window and its webview are made (~0.6 s).
    open_at_start(app, &shell);
    if let Some(events) = stdin_events {
        let a = app.clone();
        crate::control_stdin::start(shell.clone(), events, move |cmd, req| match cmd {
            "test_balloon_click" => {
                let hwnd = a.state::<Ui<R>>().tray_hwnd.load(Ordering::Relaxed);
                Some(json!({"hwnd": hwnd != 0, "posted": hwnd != 0 && win::test_balloon_click(hwnd)}))
            }
            // macOS tests: the window's close button / the menu bar's "open", and the first-scrapbook question, called
            // by hand (a tray-only run has no page to ask the shell with).
            #[cfg(target_os = "macos")]
            "test_close_window" | "test_show_window" | "test_login_prompt" => {
                let (a2, cmd) = (a.clone(), cmd.to_string());
                let _ = a.run_on_main_thread(move || match cmd.as_str() {
                    "test_close_window" => {
                        let _ = close_requested(&a2);
                    }
                    "test_show_window" => show_window(&a2),
                    _ => {
                        let (a3, s3) = (a2.clone(), a2.state::<Arc<Shell>>().inner().clone());
                        std::thread::spawn(move || ask_login_item_now(&a3, &s3, true));
                    }
                });
                Some(json!({"ok": true}))
            }
            // macOS tests: a drag of ours through the real webview's drop methods (`mac_drop::selftest`).
            #[cfg(all(target_os = "macos", debug_assertions))]
            "test_mac_drag_web" | "test_mac_drag_text" | "test_mac_drag_own" | "test_mac_drag_files" => {
                let kind = cmd.trim_start_matches("test_mac_drag_").to_string();
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = a.run_on_main_thread(move || {
                    let _ = tx.send(crate::mac_drop::selftest(&kind));
                });
                Some(rx.recv_timeout(Duration::from_secs(20)).unwrap_or(json!({"ok": false, "error": "timeout"})))
            }
            // macOS tests: `js` in the page, or the page as a picture file at `path` (`mac::page_test`; WKWebView has no debugging port).
            #[cfg(all(target_os = "macos", debug_assertions))]
            "test_eval" | "test_shot" => Some(match a.get_webview_window(MAIN) {
                None => json!({"error": "no window"}),
                Some(w) if cmd == "test_eval" => crate::mac::page_test::eval(&w, arg_str(req, "js")),
                Some(w) => crate::mac::page_test::shot(&w, arg_str(req, "path").into()),
            }),
            _ => {
                let _ = req; // (only the Mac's debug builds read the request)
                None
            }
        });
    }
    if !(shell.args.background && keep_running(&shell)) {
        if let Err(e) = make_window(app) {
            window_failed(&e);
        }
    } else {
        // No window is wanted: the tray is the screen.
        shell.part_ready(crate::HEALTH_UI);
    }
    Ok(())
}

/// macOS: what the bookmark of `last_library` says at the start.
#[cfg(target_os = "macos")]
enum Last {
    /// No bookmark (or the path did not change): open the folder named in `config.json`.
    AsIs,
    /// The folder moved: open it here (`config.json` already follows).
    At(String),
    /// The disk is out or the folder is gone.
    Missing,
}

/// macOS: open the last scrapbook folder through its security-scoped bookmark. The access is
/// held until the library is closed (`Control::close`).
#[cfg(target_os = "macos")]
fn reopen_last(shell: &Shell) -> Last {
    use gleanash::macbookmark::{describe, reopen_library, Reopened};
    let saved = shell.last_library();
    let saved = std::path::Path::new(saved.trim());
    match reopen_library(&shell.app_dir, saved) {
        Reopened::NoBookmark => Last::AsIs,
        Reopened::Opened { relocated: false, .. } => {
            *lock(&shell.missing) = None;
            Last::AsIs
        }
        Reopened::Opened { path, relocated: true } => {
            *lock(&shell.missing) = None;
            shell.set_last_library(&path);
            shell.grants.grant(&path);
            Last::At(path.display().to_string())
        }
        Reopened::NotFound => {
            let (volume, name) = describe(saved);
            *lock(&shell.missing) = Some(json!({"dir": saved.display().to_string(), "volume": volume, "name": name}));
            Last::Missing
        }
    }
}

/// The library named on the command line, or the last one with the key
/// remembered for this Windows account (else it waits, locked, for the page).
fn open_at_start<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>) {
    let password = shell.args.password.as_deref().unwrap_or_default();
    let req = match &shell.args.library {
        _ if shell.args.demo => json!({"cmd": "demo"}),
        Some(dir) if shell.args.create.is_some() => json!({"cmd": "create", "dir": dir, "password": password, "name": shell.args.create}),
        Some(dir) if shell.args.join.is_some() => json!({"cmd": "join", "dir": dir, "password": password, "code": shell.args.join}),
        Some(dir) if dir.join("library.json").exists() => json!({"cmd": "open", "dir": dir, "password": password}),
        Some(_) => return shell.part_ready(crate::HEALTH_LIB), // a new folder: the page creates it
        #[cfg(target_os = "macos")]
        None if !shell.last_library().trim().is_empty() => match reopen_last(shell) {
            Last::AsIs => json!({"cmd": "open", "password": password}),
            Last::At(dir) => json!({"cmd": "open", "dir": dir, "password": password}),
            // The "cannot be found" screen instead of the first one (`status` carries `missing`).
            Last::Missing => return shell.part_ready(crate::HEALTH_LIB),
        },
        #[cfg(not(target_os = "macos"))]
        None if !shell.last_library().trim().is_empty() => json!({"cmd": "open", "password": password}),
        None => return shell.part_ready(crate::HEALTH_LIB),
    };
    app.state::<Ui<R>>().opening.store(true, Ordering::Relaxed);
    refresh_tray(app);
    let (app, shell) = (app.clone(), shell.clone());
    std::thread::spawn(move || {
        let t = Instant::now();
        let (r, _) = shell.call_value(req);
        app.state::<Ui<R>>().opening.store(false, Ordering::Relaxed);
        shell.mark("library_open", json!({"ok": r["ok"], "code": r["code"], "ms": t.elapsed().as_secs_f64() * 1000.0}));
        // Opened, or refused (a password is needed, the folder is gone): either way the start got where it should.
        shell.part_ready(crate::HEALTH_LIB);
        // The Opened event already updates the tray and startup setting.
        refresh_tray(&app);
    });
}

#[cfg(test)]
mod tests {
    use super::{init_script, may_navigate};

    #[test]
    fn the_page_is_told_where_the_protocol_is() {
        let s = init_script();
        assert!(s.contains(&format!("window.__GL_BASE__ = \"{}\";", crate::proto::BASE)), "{s}");
        assert!(s.contains(&format!("window.__GL_PLATFORM__ = \"{}\";", super::PLATFORM)), "{s}");
        assert_eq!(super::PLATFORM, if cfg!(target_os = "macos") { "mac" } else { "win" });
        // The two values the page and the origin check rest on (Windows: unchanged).
        #[cfg(windows)]
        assert_eq!((crate::proto::APP_ORIGIN, crate::proto::BASE), ("http://tauri.localhost", "http://gl.localhost"));
        #[cfg(not(windows))]
        assert_eq!((crate::proto::APP_ORIGIN, crate::proto::BASE), ("tauri://localhost", "gl://localhost"));
    }

    #[test]
    fn the_window_navigates_only_within_the_app_origin() {
        let may = |u: &str| may_navigate(&u.parse().unwrap());
        #[cfg(windows)]
        for u in ["http://tauri.localhost/", "http://tauri.localhost/index.html", "http://tauri.localhost/dev/index.html?x=1#y", "http://tauri.localhost:80/", "HTTP://TAURI.LOCALHOST/"] {
            assert!(may(u), "{u}");
        }
        // WKWebView serves the page from `tauri://localhost`.
        #[cfg(not(windows))]
        for u in ["tauri://localhost/", "tauri://localhost/index.html", "tauri://localhost/dev/index.html?x=1#y"] {
            assert!(may(u), "{u}");
        }
        // The other platform's origin is no origin of this one.
        assert!(!may(if cfg!(windows) { "tauri://localhost/" } else { "http://tauri.localhost/" }));
        for u in [
            // Another port or scheme of the same host.
            "http://tauri.localhost:8080/",
            "http://tauri.localhost:443/",
            "https://tauri.localhost/",
            "ws://tauri.localhost/",
            "ftp://tauri.localhost/",
            "tauri://tauri.localhost/",
            // Other hosts, the protocol's own origin among them.
            "http://gl.localhost/o/x",
            "gl://localhost/o/x",
            "http://ipc.localhost/",
            "http://localhost/",
            "http://tauri.localhost./",
            "http://tauri.localhost.example.com/",
            "http://tauri.localhost@example.com/",
            "tauri://localhost:8080/",
            "tauri://localhost.example.com/",
            "tauri://localhost@example.com/",
            "tauri+x://localhost/",
            "https://example.com/",
            // No origin of their own.
            "blob:http://tauri.localhost/4b0c",
            "blob:tauri://localhost/4b0c",
            "data:text/html,x",
            "about:blank",
            "file:///C:/x.html",
        ] {
            assert!(!may(u), "{u}");
        }
    }
}
