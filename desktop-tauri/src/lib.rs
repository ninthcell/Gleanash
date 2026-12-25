//! The Tauri shell of the Gleanash desktop app (docs/DESKTOP_IPC.md §11).
//!
//! What is here, and where:
//! - [`Shell`] (this file): the dispatcher (`gleanash::control::Control`,
//!   owned mode) plus what the shell adds around it: the path grants (the
//!   page may only name files the person chose), the shell's own settings
//!   (start with Windows, window placement),
//!   and one entry point for every transport, [`Shell::call`].
//! - `proto`: the `gl://` protocol (decrypted previews and originals with
//!   ranges, the envelope over POST), its worker pool and cancellation: the
//!   crate `gleanash-shell` (`shell/`), which the mobile shell uses too.
//! - `app`: the Tauri side (commands, events, window, tray, single
//!   instance, exit), generic over the runtime so the mock runtime can test
//!   the commands.
//! - `mac`: macOS pieces (the app menu, the window's alpha); `instance`: the Mac's single instance
//!   (`flock` + a short Unix socket; the plugin does not work in the sandbox).
//! - `macdrag`: the Mac's drag out (`NSDraggingSession` + `NSFilePromiseProvider`: the receiver asks, the app writes the original there).
//! - `mac_drop`: the Mac's drop target on the webview (`NSDraggingDestination`).
//! - `win`: Windows pieces (Run entry, session end, drag out, process tree, the window's own drop target
//!   `win::drop_target`); `webdrop`: what a browser's drag carries and the stash of its bytes.
//!
//! The page never holds key material: it sends envelopes and gets answers,
//! events and decrypted bytes on `gl://`; secrets only go in.

pub mod app;
mod control_stdin;
#[cfg(target_os = "macos")]
pub mod instance;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "macos")]
pub mod macdrag;
#[cfg(target_os = "macos")]
pub mod mac_drop;
/// The `gl://` protocol and the page's origin (shared with the mobile shell).
pub mod proto {
    pub use gleanash_shell::page::{APP_HOST, APP_ORIGIN, APP_SCHEME, BASE};
    pub use gleanash_shell::proto::*;
}
pub mod runtime;
pub mod webdrop;
pub mod win;

use gleanash::control::{self, Control, Options};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Milliseconds since the Unix epoch (measurement marks).
pub fn epoch_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

/// The shell's settings, next to the library and sync settings in `config.json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// Start Gleanash with Windows. Off until enabled in settings or migrated.
    pub autostart: bool,
    /// The Run entry may follow `autostart` (a library was opened once, or
    /// the person chose).
    pub autostart_armed: bool,
    /// macOS: the person was asked once, after the first scrapbook, whether Gleanash may start at login (App Review
    /// 2.4.5(iii): never switched on without that agreement). Unused elsewhere.
    pub login_asked: bool,
    /// The window's last place (physical pixels), restored when it is made again.
    pub window: Option<Geometry>,
    pub on_top: bool,
    /// Always on top while the window shows a mood board: a choice of its own.
    pub board_on_top: bool,
    /// The one-time "still running in the tray" notice was shown.
    pub tray_hint_shown: bool,
    /// The newest release (its `seq`) the person was told about: by the tray notice while the window was
    /// hidden, or by the band of a visible window. One notice per release (docs/DESKTOP_UPDATE.md §4-3).
    pub update_notified_seq: u64,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { autostart: false, autostart_armed: false, login_asked: false, window: None, on_top: false, board_on_top: false, tray_hint_shown: false, update_notified_seq: 0 }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub maximized: bool,
}

/// The window shows a mood board. Never saved: a new window, a new page and the
/// next start are outside it, so click-through cannot outlast the board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardMode {
    pub on: bool,
    /// The window ignores the pointer (clicks go to what is under it).
    pub click_through: bool,
    /// The window's opacity, 0–255 (255 outside a board).
    pub alpha: u8,
}

impl Default for BoardMode {
    fn default() -> Self {
        BoardMode { on: false, click_through: false, alpha: 255 }
    }
}

// Keep the filename so existing Tauri users retain their preferences.
pub const PREFS_FILE: &str = "desktop-beta.json";

/// How the shell was started.
#[derive(Clone, Debug, Default)]
pub struct Args {
    /// `--background`: no window, tray only (start with Windows).
    pub background: bool,
    /// `--library DIR`: open (or, with `--create NAME`, make) this folder. It
    /// is granted (the person named it on the command line).
    pub library: Option<PathBuf>,
    pub password: Option<String>,
    pub create: Option<String>,
    pub join: Option<String>,
    pub relay: Option<String>,
    /// `--page app|dev`: the web app (default) or the diagnostic page
    /// (every API of the shell in use; kept for checks and measurements).
    pub page: String,
    /// `--no-sync`: do not start the sync engine (measurements).
    pub no_sync: bool,
    /// `--cdp PORT`: WebView2 remote debugging (test mode only).
    pub cdp: Option<u16>,
    /// `--pos X,Y,W,H`: window place for test runs (physical px), not focused.
    pub pos: Option<(i32, i32, u32, u32)>,
    /// `--quit`: ask the running copy to quit (second instance).
    pub quit: bool,
    /// `--demo`: open the demo library instead of the last one.
    pub demo: bool,
    /// `--after-update`: started by the update watcher right after the exe was swapped
    /// (docs/DESKTOP_UPDATE.md §3 B step 5). Nothing else changes; the program tells the watcher it is well.
    pub after_update: bool,
}

impl Args {
    pub fn parse(argv: impl IntoIterator<Item = String>) -> Args {
        let mut a = Args { page: "app".into(), ..Default::default() };
        let mut it = argv.into_iter();
        while let Some(x) = it.next() {
            match x.as_str() {
                "--background" => a.background = true,
                "--library" => a.library = it.next().map(PathBuf::from),
                "--password" => a.password = it.next(),
                "--create" => a.create = it.next(),
                "--join" => a.join = it.next(),
                "--relay" => a.relay = it.next(),
                "--page" => a.page = it.next().unwrap_or_else(|| "app".into()),
                "--no-sync" => a.no_sync = true,
                "--cdp" => a.cdp = it.next().and_then(|p| p.parse().ok()),
                "--pos" => {
                    a.pos = it.next().and_then(|s| {
                        let v: Vec<i64> = s.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                        (v.len() == 4).then(|| (v[0] as i32, v[1] as i32, v[2] as u32, v[3] as u32))
                    })
                }
                "--quit" => a.quit = true,
                "--demo" => a.demo = true,
                "--after-update" => a.after_update = true,
                _ => {}
            }
        }
        a
    }

    /// Test mode only: `GLEANASH_TEST_CDP` and `GLEANASH_TEST_POS` stand in for `--cdp` and `--pos` when the
    /// command line has none. A swapped-in exe is started by the update watcher with `--after-update` alone,
    /// and the environment is the only thing that reaches it from the test (the window path of
    /// desktop-tauri/tools/update-swap.mjs).
    pub fn test_defaults(&mut self) {
        if !test_mode() {
            return;
        }
        if self.cdp.is_none() {
            self.cdp = std::env::var("GLEANASH_TEST_CDP").ok().and_then(|p| p.trim().parse().ok());
        }
        if self.pos.is_none() {
            self.pos = std::env::var("GLEANASH_TEST_POS").ok().and_then(|s| {
                let v: Vec<i64> = s.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                (v.len() == 4).then(|| (v[0] as i32, v[1] as i32, v[2] as u32, v[3] as u32))
            });
        }
    }
}

/// Test mode: `GLEANASH_TEST_CONTROL=1` and a separate profile
/// (`GLEANASH_APPDATA`). Enables stdin control, the remote debugging port,
/// `test_drop`, `mem` and the measurement commands. Only in debug builds and
/// builds with the `test-hooks` feature ([`gleanash::TEST_HOOKS`]).
pub fn test_mode() -> bool {
    gleanash::test_mode()
}

/// The separate profile folder, if any (`GLEANASH_APPDATA`).
pub fn profile() -> Option<PathBuf> {
    std::env::var_os("GLEANASH_APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// After an answer went out, the transport does this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    Nothing,
    /// `quit`: exit the program cleanly.
    Quit,
    /// A library was opened: arm the Run entry, refresh the tray.
    Opened,
}

/// Paths the person chose (dropped on the window, picked in a dialog, named
/// on the command line). `add`, `upload`, `export`, `open`, `create`, `join`,
/// `disk_free`, `eagle_probe`, `eagle_import`, `set_backup`, `backup_probe`, `new_library_from_backup`, `move_to_new_library`,
/// `export_library`, `folder_probe`, `folder_import`, `archive_head`, `archive_probe`,
/// `archive_import`, `archive_open`, `plain_copy_keep` may only name
/// these or what is inside them (docs/DESKTOP_IPC.md §8).
#[derive(Default)]
pub struct Grants(Mutex<Vec<PathBuf>>);

/// The separator `norm` joins components with.
#[cfg(windows)]
const SEP: char = '\\';
#[cfg(not(windows))]
const SEP: char = '/';

/// A path as a comparable string. Windows: `/` is a separator too and case does not matter. Elsewhere `\` is an
/// ordinary file name character (never a separator, so `/a/b\c` is a sibling of `/a/b`, not inside it) and case
/// is kept: a case-sensitive volume must not let `/a/pics` pass for a grant of `/a/Pics`.
fn norm(p: &Path) -> String {
    #[cfg(windows)]
    let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    #[cfg(not(windows))]
    let s = p.to_string_lossy().into_owned();
    s.trim_end_matches(SEP).to_string()
}

impl Grants {
    pub fn grant(&self, p: &Path) {
        let mut g = lock(&self.0);
        if !g.iter().any(|x| norm(x) == norm(p)) {
            g.push(p.to_path_buf());
            if g.len() > 4096 {
                g.remove(0);
            }
        }
    }
    /// `p` is a granted path or inside one (no `..` tricks: components are compared).
    pub fn allows(&self, p: &Path) -> bool {
        if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return false;
        }
        let n = norm(p);
        lock(&self.0).iter().any(|g| {
            let gn = norm(g);
            n == gn || (n.starts_with(&gn) && n[gn.len()..].starts_with(SEP))
        })
    }
}

pub struct Shell {
    pub control: Arc<Control>,
    pub app_dir: PathBuf,
    pub prefs: Mutex<Prefs>,
    pub grants: Grants,
    pub board: Mutex<BoardMode>,
    /// The bytes of a browser's picture dropped on the window, held for the page to ask for by token (`shell web_drop`).
    pub web_drops: Arc<webdrop::Stash>,
    pub test: bool,
    pub args: Args,
    pub t0: Instant,
    /// Process start, ms since the epoch (marks are relative to it).
    pub t0_ms: f64,
    pub marks: Mutex<Vec<(String, f64, Value)>>,
    pub quitting: AtomicBool,
    /// Serializes the exit paths (window, tray, session end, second instance).
    shut: Mutex<bool>,
    /// Which of the two parts of "well" (library open, first screen or tray) have happened (`HEALTH_*`).
    health: Mutex<u8>,
    /// The number of the live `drag_watch` (0: none, `u64::MAX`: its system drag runs). Whoever swaps it for MAX (the watcher, the page's
    /// `now`) is the only one that starts the system drag for it (app.rs).
    pub drag_watch: AtomicU64,
    /// A system drag out of ours runs (between `started` and its end): the window's drop events are ours.
    pub drag_running: AtomicBool,
    /// macOS: the last scrapbook folder could not be found at the start (its bookmark does not resolve: the disk is
    /// out): `{dir, volume, name}`. `status` carries it while no library is open; the page shows the "cannot be
    /// found" screen. Never set elsewhere.
    pub missing: Mutex<Option<Value>>,
    /// macOS: "erase from this Mac" ran. The app data folder goes when the program ends ([`Shell::finish_erase`]), after
    /// the library's clean close; until then nothing writes the profile again ([`Shell::save_prefs`]).
    pub erased: AtomicBool,
}

/// The library was opened (or there was none to open, or it needs a password): the start reached the screen it should.
pub const HEALTH_LIB: u8 = 1;
/// The first screen was drawn, or the tray is there and no window is wanted.
pub const HEALTH_UI: u8 = 2;

impl Shell {
    /// The dispatcher in owned mode on the profile in `app_dir`.
    pub fn new(app_dir: PathBuf, args: Args, sync: bool, dpapi: bool) -> Arc<Shell> {
        let _ = std::fs::create_dir_all(&app_dir);
        let control = Control::owned(Options { app: app_dir.clone(), sync, dpapi, relay: args.relay.clone(), roles: false });
        let prefs = std::fs::read(app_dir.join(PREFS_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let s = Shell {
            control,
            app_dir,
            prefs: Mutex::new(prefs),
            grants: Grants::default(),
            board: Mutex::new(BoardMode::default()),
            web_drops: Arc::new(webdrop::Stash::default()),
            test: test_mode(),
            t0: Instant::now(),
            t0_ms: epoch_ms(),
            marks: Mutex::new(vec![]),
            quitting: AtomicBool::new(false),
            shut: Mutex::new(false),
            health: Mutex::new(0),
            drag_watch: AtomicU64::new(0),
            drag_running: AtomicBool::new(false),
            missing: Mutex::new(None),
            erased: AtomicBool::new(false),
            args,
        };
        if let Some(l) = &s.args.library {
            s.grants.grant(l);
        }
        Arc::new(s)
    }

    pub fn save_prefs(&self) {
        // (after "erase from this Mac" the profile stays gone)
        if self.erased.load(Ordering::SeqCst) {
            return;
        }
        let p = lock(&self.prefs);
        if let Ok(b) = serde_json::to_vec_pretty(&*p) {
            let _ = std::fs::write(self.app_dir.join(PREFS_FILE), b);
        }
    }

    /// A timing mark (ms since process start), kept for `shell marks` and printed.
    pub fn mark(&self, name: &str, data: Value) {
        let t = self.t0.elapsed().as_secs_f64() * 1000.0;
        if self.test {
            println!("@{}", json!({"mark": name, "t": t, "x": data}));
        }
        lock(&self.marks).push((name.to_string(), t, data));
    }

    /// The library folder of the last session (`config.json`), allowed for `open`.
    fn last_library(&self) -> String {
        std::fs::read(self.app_dir.join("config.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("last_library").and_then(|x| x.as_str()).map(String::from))
            .unwrap_or_default()
    }

    /// macOS: the scrapbook folder moved (a renamed folder or volume): `last_library` follows it. Only that key is
    /// written; the rest of `config.json` stays as it is.
    #[cfg(target_os = "macos")]
    pub fn set_last_library(&self, dir: &Path) {
        let p = self.app_dir.join("config.json");
        let mut v = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(|v| v.is_object()).unwrap_or_else(|| json!({}));
        v["last_library"] = json!(dir.display().to_string());
        if let Ok(b) = serde_json::to_vec_pretty(&v) {
            let _ = std::fs::write(p, b);
        }
    }

    fn not_chosen(p: &str) -> control::Error {
        control::Error::new("not_chosen", format!("not a file or folder the person chose (drop it on the window or pick it in a dialog): {p}"))
    }

    /// Check the paths of a request against the grants.
    fn check_paths(&self, v: &Value) -> Result<(), control::Error> {
        let cmd = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("");
        let one = |key: &str| -> Result<(), control::Error> {
            match v.get(key).and_then(|x| x.as_str()) {
                Some(p) if !p.trim().is_empty() => {
                    let path = Path::new(p.trim());
                    if self.grants.allows(path) {
                        Ok(())
                    } else {
                        Err(Shell::not_chosen(p))
                    }
                }
                _ => Ok(()),
            }
        };
        match cmd {
            "add" | "eagle_probe" | "eagle_import" => one("path"),
            // The folder an export goes into, the folder or archive imported.
            "folder_probe" | "folder_import" | "archive_head" | "archive_probe" | "archive_import" => one("path"),
            "archive_open" => one("path").and_then(|_| one("dir")),
            "export" | "export_library" => one("dir"),
            // The folder a file another app saved is moved into.
            "plain_copy_keep" => one("dir"),
            // The folder dragged-out files are kept in: picked in `pick_folder`, the default one, or the one saved already.
            "set_settings" => match v.get("drag_keep_dir").and_then(|x| x.as_str()).map(str::trim).filter(|p| !p.is_empty()) {
                Some(p) => {
                    let path = Path::new(p);
                    let is_default = gleanash::control::drag_keep_default().is_some_and(|d| norm(Path::new(&d)) == norm(path));
                    let saved = self.control.drag_keep_dir().is_some_and(|d| norm(Path::new(&d)) == norm(path));
                    if self.grants.allows(path) || is_default || saved {
                        Ok(())
                    } else {
                        Err(Shell::not_chosen(p))
                    }
                }
                None => Ok(()),
            },
            "create" | "join" => one("dir"),
            // The connect screen asks for the free space of the folder just chosen.
            "disk_free" => one("dir"),
            // Data safety: the backup folder and a restore's two folders.
            "set_backup" => one("dest"),
            "new_library_from_backup" => one("backup").and_then(|_| one("dir")),
            // The first step of the same screen: the backup folder is read before the new folder is chosen.
            "backup_probe" => one("backup"),
            "move_to_new_library" => one("dir"),
            "open" => match v.get("dir").and_then(|x| x.as_str()) {
                Some(d) if !d.trim().is_empty() && norm(Path::new(d.trim())) != norm(Path::new(&self.last_library())) => one("dir"),
                _ => Ok(()),
            },
            "upload" => {
                for p in v.get("paths").and_then(|x| x.as_array()).into_iter().flatten() {
                    let s = p.as_str().unwrap_or("");
                    if !self.grants.allows(Path::new(s)) {
                        return Err(Shell::not_chosen(s));
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Include the desktop's start-with-Windows setting.
    fn settings_view(&self, mut r: Value) -> Value {
        let p = lock(&self.prefs).clone();
        if let Some(o) = r.as_object_mut() {
            o.insert("autostart".into(), json!(self.autostart_on(p.autostart && p.autostart_armed)));
        }
        r
    }

    /// Whether Gleanash starts at sign-in. Windows: the setting (`saved`), applied to the Run entry. macOS: what the system says
    /// (`SMAppService.mainApp.status`), because the person can switch the login item off in System Settings at any time.
    pub fn autostart_on(&self, saved: bool) -> bool {
        #[cfg(target_os = "macos")]
        {
            let _ = saved;
            crate::mac::login_item_status() == crate::mac::LoginItem::On
        }
        #[cfg(not(target_os = "macos"))]
        saved
    }

    /// Turn start with Windows on or off (tray, `set_settings`).
    pub fn set_autostart(&self, on: bool) -> Result<(), String> {
        {
            let mut p = lock(&self.prefs);
            win::autostart_apply(on)?;
            p.autostart = on;
            p.autostart_armed = true;
        }
        self.save_prefs();
        Ok(())
    }

    /// Adopt an existing startup registration and consolidate the former
    /// release and beta entries before applying the saved preference.
    pub fn migrate_autostart(&self) -> Result<(), String> {
        if win::migrate_autostart()? {
            let changed = {
                let mut p = lock(&self.prefs);
                let changed = !p.autostart || !p.autostart_armed;
                p.autostart = true;
                p.autostart_armed = true;
                changed
            };
            if changed {
                self.save_prefs();
            }
        }
        Ok(())
    }

    /// Reconcile the Run entry after a choice or a first library open.
    pub fn autostart_follow(&self, library_opened: bool) {
        // macOS: a login item is never written by itself (2.4.5(iii)); the question after the first scrapbook asks first
        // (`app::ask_login_item_once`), and the settings switch follows `SMAppService`.
        #[cfg(target_os = "macos")]
        {
            let _ = library_opened;
            return;
        }
        #[cfg(not(target_os = "macos"))]
        self.autostart_follow_run_entry(library_opened);
    }

    #[cfg(not(target_os = "macos"))]
    fn autostart_follow_run_entry(&self, library_opened: bool) {
        let save = {
            let mut p = lock(&self.prefs);
            let arm = !p.autostart_armed && library_opened;
            if arm || p.autostart_armed {
                if let Err(e) = win::autostart_apply(p.autostart) {
                    eprintln!("start with Windows: {e}");
                }
            }
            p.autostart_armed |= arm;
            arm
        };
        if save {
            self.save_prefs();
        }
    }

    /// One envelope (JSON bytes) in, one answer (JSON bytes) out; every
    /// page transport (invoke, `gl://ipc`) comes here. Blocking: call off the UI thread.
    pub fn call(&self, body: &[u8]) -> (Vec<u8>, After) {
        let (v, after) = match serde_json::from_slice::<Value>(body) {
            Ok(v) => self.call_value(v),
            Err(e) => (control::answer(&Value::Null, Err(control::Error::new("bad_request", format!("not JSON: {e}")))), After::Nothing),
        };
        (serde_json::to_vec(&v).unwrap_or_default(), after)
    }

    pub fn call_value(&self, v: Value) -> (Value, After) {
        let id = v.get("id").cloned().unwrap_or(Value::Null);
        if let Err(e) = self.check_paths(&v) {
            return (control::answer(&id, Err(e)), After::Nothing);
        }
        self.dispatch(v)
    }

    /// The in-process transports for the page check path grants before this
    /// call. The isolated stdin harness is driven by a local parent process.
    fn dispatch(&self, mut v: Value) -> (Value, After) {
        let id = v.get("id").cloned().unwrap_or(Value::Null);
        let cmd = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("").to_string();
        match cmd.as_str() {
            // The program's exit: answered first, then the transport quits cleanly.
            "quit" => return (control::answer(&id, Ok(Value::Null)), After::Quit),
            // "Erase Gleanash from this PC": the backend deletes what it can and starts the
            // helper; the Run entry is this shell's, so it goes here; then the program ends (the helper waits for that).
            // macOS: no helper. The login item goes here, the program stays until the person ends it (the page shows
            // the end screen: "move Gleanash to the Trash"), and the app data goes as it ends (`finish_erase`).
            "erase" => {
                let r = self.control.handle_value(v);
                let Ok(mut r) = r else { return (control::answer(&id, r), After::Nothing) };
                #[cfg(target_os = "macos")]
                {
                    self.erased.store(true, Ordering::SeqCst);
                    if let Err(e) = mac::login_item_unregister() {
                        if let Some(l) = r.get_mut("left").and_then(|l| l.as_array_mut()) {
                            l.push(json!(format!("the login item: {e}")));
                        }
                    }
                    return (control::answer(&id, Ok(r)), After::Nothing);
                }
                #[cfg(not(target_os = "macos"))]
                {
                    if let Err(e) = win::autostart_remove_all() {
                        if let Some(l) = r.get_mut("left").and_then(|l| l.as_array_mut()) {
                            l.push(json!(format!("the Run entry (start with Windows): {e}")));
                        }
                    }
                    lock(&self.prefs).autostart = false;
                    return (control::answer(&id, Ok(r)), After::Quit);
                }
            }
            // The one answer the shell adds to: the scrapbook folder that could not be found (macOS start).
            "status" => {
                let r = self.control.handle_value(v).map(|mut r| {
                    if r["state"] == "closed" {
                        if let Some(m) = lock(&self.missing).clone() {
                            r["missing"] = m;
                        }
                    }
                    r
                });
                return (control::answer(&id, r), After::Nothing);
            }
            "settings" => {
                let r = self.control.handle_value(v).map(|r| self.settings_view(r));
                return (control::answer(&id, r), After::Nothing);
            }
            "set_settings" => {
                // The shell applies autostart; the backend handles the other settings.
                let auto = v.as_object_mut().and_then(|o| o.remove("autostart")).and_then(|a| a.as_bool());
                if let Some(on) = auto {
                    if let Err(e) = self.set_autostart(on) {
                        return (control::answer(&id, Err(control::Error::new("failed", e))), After::Nothing);
                    }
                }
                let r = self.control.handle_value(v).map(|r| self.settings_view(r));
                return (control::answer(&id, r), After::Nothing);
            }
            _ => {}
        }
        let r = self.control.handle_value(v);
        let after = if r.is_ok() && matches!(cmd.as_str(), "open" | "create" | "join") { After::Opened } else { After::Nothing };
        if after == After::Opened {
            *lock(&self.missing) = None;
        }
        (control::answer(&id, r), after)
    }

    /// The exit, whichever way it comes (window, tray, session end, second
    /// instance): the dispatcher closes the library and marks it closed
    /// cleanly. The first caller does the work; others wait for it.
    pub fn shutdown(&self) {
        self.quitting.store(true, Ordering::SeqCst);
        let mut done = lock(&self.shut);
        if *done {
            return;
        }
        self.control.shutdown();
        *done = true;
        self.finish_erase();
    }

    /// macOS, after "erase from this Mac": the last step, once the library is closed cleanly and nothing writes the profile
    /// any more: the app data folder (settings, device markers, sync state, logs, `bookmarks.json`, `instance.lock`) and the
    /// single-instance socket go, then nothing of the app is left in the container but the program. An open file is
    /// unlinked, so the lock and the logs need no helper. Safe to call twice; does nothing unless the erase ran.
    /// What could not go is printed (nobody is left to tell).
    pub fn finish_erase(&self) {
        if !self.erased.load(Ordering::SeqCst) {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::fs::remove_file(instance::socket_path(&self.app_dir, &std::env::temp_dir()));
            let plan = gleanash::erase::Plan { app_dir: self.app_dir.clone(), local_dir: None, temp_dirs: vec![], exe_files: vec![] };
            for left in gleanash::erase::run(&plan) {
                eprintln!("erase: left behind: {left}");
            }
        }
    }

    /// One part of "well" happened. When both have, an exe that was just swapped in tells the update
    /// watcher so (`Control::update_healthy`; nothing happens in any other start). Without it the
    /// watcher puts the old exe back after 90 seconds.
    pub fn part_ready(&self, part: u8) {
        let first_both = {
            let mut h = lock(&self.health);
            let before = *h;
            *h |= part;
            before != (HEALTH_LIB | HEALTH_UI) && *h == (HEALTH_LIB | HEALTH_UI)
        };
        if first_both {
            // A test can stop the signal, to see the watcher's time run out.
            // (`TEST_HOOKS` is a constant, so a release has no trace of the variable.)
            if gleanash::TEST_HOOKS && self.test && std::env::var("GLEANASH_TEST_NO_HEALTHY").as_deref() == Ok("1") {
                return;
            }
            self.mark("update_healthy", json!({"after_update": self.args.after_update}));
            self.control.update_healthy();
        }
    }

    pub fn is_shut(&self) -> bool {
        *lock(&self.shut)
    }
}

impl gleanash_shell::Host for Shell {
    fn control(&self) -> &Arc<Control> {
        &self.control
    }
    fn ipc(&self, body: &[u8]) -> Vec<u8> {
        let (out, after) = self.call(body);
        app::after_call(after);
        out
    }
    fn ipc_refused(&self, origin: Option<&str>) {
        if self.test {
            self.mark("ipc_refused", json!({"origin": origin}));
        }
    }
}
