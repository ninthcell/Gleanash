//! The Tauri shell of Gleanash for iPhone and iPad (README.md; the envelope in docs/DESKTOP_IPC.md).
//!
//! What is here, and where:
//! - [`Shell`] (this file): the dispatcher (`gleanash::control::Control`, owned mode) on a device that has one scrapbook,
//!   in a place the person never sees: which commands the page may use ([`COMMANDS`]), the folder it does not name, the
//!   files it adds by token, and the app going to the background and coming back ([`Shell::rest`], [`Shell::wake`]).
//! - [`stage`]: files on their way from the page into the scrapbook.
//! - [`inbox`]: what the share extension left for the app.
//! - `app` (iOS only): the Tauri side: commands, events, the window, the app's life cycle; `ios/` holds the Xcode project
//!   and the Swift parts (the share sheet, the background time, the share extension).
//!
//! Everything but `app` builds, and is tested, on any computer.

#[cfg(target_os = "ios")]
pub mod app;
pub mod inbox;
pub mod stage;

use gleanash::control::{self, Answer, Control, Error, Options};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The scrapbook's folder, inside the app's data folder.
const LIBRARY: &str = "scrapbook";

/// What the page may ask the dispatcher on this device. The rest of its commands name folders and files of a computer
/// (imports, exports, backups, the Eagle library), or belong to a desktop program (its update, the clipboard, the default
/// application, "erase from this PC").
pub const COMMANDS: &[&str] = &[
    // the scrapbook's lifecycle; `forget` is this shell's
    "hello", "status", "open", "create", "join", "close", "demo", "forget",
    // reading
    "counts", "list", "date_hist", "item", "folders", "info", "refresh", "blob_info", "fetch_original", "focus_original", "set_preview", "video_track", "original_of", "clips_of", "boards_using",
    "board_get", "board_thumb", "board_thumb_put",
    // adding and editing
    "upload", "address", "import_url", "refind_pdf", "add_clip", "add_frame", "edit", "batch", "folder", "update_folder", "delete_folder", "empty_trash", "rename_library", "tidy", "board_new", "board_edit",
    // locked folders and the password
    "lock", "unlock", "relock", "remove_lock", "old_key", "password",
    // devices, sync, settings
    "devices", "rename_device", "set_role", "compare_again", "disk_free", "sync_status", "settings", "set_settings", "pair_needs", "pair_offer", "pair_cancel", "open_url",
    "members", "member_state", "removal_targets", "disconnect_members", "repair", "keep_branch", "contest_answer", "wipe",
    // data safety (`backup` answers the archives not seen for a while; nothing is backed up from here)
    "space", "cache_usage", "cache_clear", "recently_deleted", "restore_deleted", "forget_deleted", "missing_originals", "backup",
];

/// The settings the page may change; the others are a desktop program's.
const SETTINGS: &[&str] = &["lang", "remember_key", "relay", "web_origin", "tunnel_mb", "direct", "pair_build_relay", "open_copy"];

pub struct Shell {
    pub control: Arc<Control>,
    pub app_dir: PathBuf,
    /// The one scrapbook of this device. The page never names it, and it never learns it: the app's folder moves with every
    /// update of the app.
    library: PathBuf,
    /// The folder this app and its share extension have in common ([`inbox`]). None when the app was signed without an App Group.
    pub group: Option<PathBuf>,
    pub stage: stage::Stage,
    /// The start opens the scrapbook while the page still loads, and the page asks for it too: the second one waits.
    opening: Mutex<()>,
    /// One of [`Shell::rest`] and [`Shell::wake`] at a time, the last one asked for last.
    life: Mutex<()>,
    /// Counts the changes between front and background: a [`Shell::rest`] stops when the app came back meanwhile.
    turn: AtomicU64,
    importing: Mutex<Importing>,
    /// Adds of the page's files under way.
    adding: AtomicUsize,
    /// The app is going to the background and out of time: the import stops at its next item.
    leaving: AtomicBool,
}

/// The inbox is being taken in ([`Shell::import_inbox`]).
#[derive(Default)]
struct Importing {
    on: bool,
    /// Asked for once more meanwhile: something came after the run had looked.
    again: bool,
}

/// Counts what goes on until it is dropped.
struct Doing<'a>(&'a AtomicUsize);

impl<'a> Doing<'a> {
    fn one(n: &'a AtomicUsize) -> Doing<'a> {
        n.fetch_add(1, Ordering::SeqCst);
        Doing(n)
    }
}

impl Drop for Doing<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Shell {
    /// The dispatcher in owned mode on the profile in `app_dir`. `vault`: the scrapbook's key may be kept in the Keychain.
    pub fn new(app_dir: PathBuf, tmp: &Path, group: Option<PathBuf>, sync: bool, vault: bool) -> Arc<Shell> {
        let _ = std::fs::create_dir_all(&app_dir);
        let control = Control::owned(Options { app: app_dir.clone(), sync, dpapi: vault, relay: None, roles: true });
        Arc::new(Shell {
            control,
            library: app_dir.join(LIBRARY),
            app_dir,
            group,
            stage: stage::Stage::new(tmp.join("gleanash-stage")),
            opening: Mutex::new(()),
            life: Mutex::new(()),
            turn: AtomicU64::new(0),
            importing: Mutex::default(),
            adding: AtomicUsize::new(0),
            leaving: AtomicBool::new(false),
        })
    }

    /// A scrapbook was made or connected on this device.
    pub fn exists(&self) -> bool {
        self.library.join("library.json").exists()
    }

    /// One envelope (JSON bytes) in, one answer (JSON bytes) out. Blocking: call off the main thread.
    pub fn call(&self, body: &[u8]) -> Vec<u8> {
        let v = match serde_json::from_slice::<Value>(body) {
            Ok(v) => self.call_value(v),
            Err(e) => control::answer(&Value::Null, Err(Error::new("bad_request", format!("not JSON: {e}")))),
        };
        serde_json::to_vec(&v).unwrap_or_default()
    }

    pub fn call_value(&self, v: Value) -> Value {
        let id = v.get("id").cloned().unwrap_or(Value::Null);
        control::answer(&id, self.dispatch(v))
    }

    fn dispatch(&self, mut v: Value) -> Answer {
        let cmd = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("").to_string();
        if !v.is_object() || !COMMANDS.contains(&cmd.as_str()) {
            return Err(Error::new("unknown_command", format!("unknown command: {cmd}")));
        }
        match cmd.as_str() {
            "status" => {
                let mut r = self.control.handle_value(v)?;
                r["exists"] = json!(self.exists());
                Ok(r)
            }
            "open" => self.open(v["password"].as_str().unwrap_or_default()),
            "create" | "join" => {
                let _one = lock(&self.opening);
                // What a creation that did not get to its end left (no scrapbook yet, or the check would refuse it).
                if self.control.session().is_none() && self.library.exists() && !self.exists() {
                    let _ = std::fs::remove_dir_all(&self.library);
                }
                v["dir"] = json!(self.library);
                self.control.handle_value(v)
            }
            "disk_free" => {
                v["dir"] = json!(self.library);
                self.control.handle_value(v)
            }
            "forget" => self.forget(),
            // (refused unless the others disconnected this device)
            "wipe" => {
                let _one = lock(&self.opening);
                self.control.handle_value(v)?;
                self.leave_nothing()
            }
            "upload" => self.upload(v),
            "add_frame" => {
                let _adding = Doing::one(&self.adding);
                self.control.handle_value(v)
            }
            "set_settings" => {
                v.as_object_mut().expect("an object").retain(|k, _| matches!(k.as_str(), "v" | "id" | "cmd") || SETTINGS.contains(&k.as_str()));
                self.control.handle_value(v)
            }
            _ => self.control.handle_value(v),
        }
    }

    /// Open this device's scrapbook; with no `password`, by the key in the Keychain. Fine when it is open already: the
    /// app opens it as it starts, and the page asks for it when it is ready.
    pub fn open(&self, password: &str) -> Answer {
        let _one = lock(&self.opening);
        if self.control.session().is_some() {
            return Ok(Value::Null);
        }
        if !self.exists() {
            return Err(Error::new("no_library", "no scrapbook on this device"));
        }
        self.control.handle_value(json!({"cmd": "open", "dir": self.library, "password": password})).map_err(|e| match e.code {
            // Nobody typed one: the Keychain has no key, or gives it only after the first unlock since the phone started.
            "wrong_password" if password.is_empty() => Error::new("password_needed", e.message),
            _ => e,
        })
    }

    /// `upload`: the page's `files` are tokens of [`stage::Stage`]; their files go once the answer is there.
    fn upload(&self, mut v: Value) -> Answer {
        let _adding = Doing::one(&self.adding);
        let tokens: Vec<String> = v["files"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(String::from)).collect();
        let paths = tokens.iter().map(|t| self.stage.take(t).ok_or_else(|| Error::new("not_chosen", format!("no such file: {t}")))).collect::<Result<Vec<_>, _>>();
        let r = paths.and_then(|p| {
            v["paths"] = json!(p);
            self.control.handle_value(v)
        });
        for t in &tokens {
            self.stage.drop_file(t);
        }
        r
    }

    /// Take the scrapbook off this device: what is only here is lost (the page has said so). The other devices still list
    /// this one until someone disconnects it there. Unlike `wipe`, which is for a device the others disconnected.
    fn forget(&self) -> Answer {
        let _one = lock(&self.opening);
        let s = self.control.session();
        self.control.handle_value(json!({"cmd": "close"}))?;
        if let Some(s) = s {
            s.stop_sync();
            let _ = s.store().shut();
        }
        gleanash::dpapi::forget(&self.library);
        self.leave_nothing()
    }

    /// The closed scrapbook goes, and what the app kept about it beside it (this device's identity in it, its role and relay,
    /// the device marker): all of it in folders. The settings are a file and stay. The share extension hears of it too: what
    /// is shared from now on would be for nobody.
    fn leave_nothing(&self) -> Answer {
        let mut left = Ok(());
        for e in std::fs::read_dir(&self.app_dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir()) {
            left = left.and(std::fs::remove_dir_all(e.path()));
        }
        self.publish();
        left.map(|_| Value::Null).map_err(|e| Error::new("failed", e.to_string()))
    }

    // ------------------------------------------------------------ the background

    /// The app left the screen. For up to `most` the devices go on syncing, as long as there is something to pass on;
    /// then the scrapbook is put down (`Control::rest`), so that the system may end the app without a word. `hurry` cuts
    /// the wait short. Returns when that is done, or when the app came back meanwhile ([`Shell::wake`]).
    pub fn rest(&self, most: Duration, hurry: &dyn Fn() -> bool) {
        let turn = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let _one = lock(&self.life);
        let back = || self.turn.load(Ordering::SeqCst) != turn;
        let until = Instant::now() + most;
        let mut quiet = Instant::now();
        while !back() && !hurry() && Instant::now() < until && quiet.elapsed() < QUIET {
            if self.busy() {
                quiet = Instant::now();
            }
            std::thread::sleep(TICK);
        }
        // Something may still be changing the scrapbook: an add of the page's, or the item an import is at. It is put down in
        // the middle of that too, and again after each change.
        self.leaving.store(!back(), Ordering::SeqCst);
        let until = Instant::now() + PUT_DOWN;
        while !back() && (!self.control.rest() || self.changing()) && Instant::now() < until {
            std::thread::sleep(TICK);
        }
    }

    /// The app is on the screen again: a [`Shell::rest`] that still waits stops, and the devices are looked for again.
    pub fn wake(&self) {
        self.turn.fetch_add(1, Ordering::SeqCst);
        let _one = lock(&self.life);
        self.leaving.store(false, Ordering::SeqCst);
        self.control.wake();
    }

    /// Something is being added: the page's files, or the inbox.
    fn changing(&self) -> bool {
        lock(&self.importing).on || self.adding.load(Ordering::SeqCst) > 0
    }

    /// Something is being added, another device is being brought up to date, or a file is on its way.
    fn busy(&self) -> bool {
        self.changing()
            || self.control.session().is_some_and(|s| {
                let st = s.sync_status();
                st.syncing() || !st.transfers.is_empty()
            })
    }

    /// Where the share extension leaves what was shared ([`inbox`]).
    pub fn inbox(&self) -> Option<PathBuf> {
        self.group.as_ref().map(|g| g.join(inbox::DIR))
    }

    /// Add what waits in the inbox ([`inbox::import`]). `None`: there was nothing to do (no scrapbook is open, nothing waits,
    /// or a run is under way, which looks once more before it ends).
    pub fn import_inbox(&self) -> Option<inbox::Report> {
        let inbox = self.inbox()?;
        {
            let mut i = lock(&self.importing);
            if i.on {
                i.again = true;
                return None;
            }
            i.on = true;
        }
        inbox::sweep(&inbox, inbox::HALF_WRITTEN);
        let mut all = inbox::Report::default();
        loop {
            let r = inbox::import(&self.control, &inbox, &|| !self.leaving.load(Ordering::SeqCst));
            // (What is left could not be added now. The next time the app comes to the front tries again.)
            let more = !r.ids.is_empty() && r.errors.is_empty() && !inbox::waiting(&inbox).is_empty();
            all.ids.extend(r.ids);
            all.errors = r.errors;
            all.left = r.left;
            let mut i = lock(&self.importing);
            if !std::mem::take(&mut i.again) && !more {
                i.on = false;
                break;
            }
        }
        (all != inbox::Report::default()).then_some(all)
    }

    /// Bring the extension's list of folders and tags up to date ([`inbox::publish`]).
    pub fn publish(&self) {
        if let Some(g) = &self.group {
            inbox::publish(self, g);
        }
    }

    /// The app is ending: the scrapbook is closed, and its folder marked so.
    pub fn shutdown(&self) {
        self.turn.fetch_add(1, Ordering::SeqCst);
        self.control.shutdown();
    }
}

/// Nothing passed for this long: the other devices have what there is.
const QUIET: Duration = Duration::from_millis(1500);
const TICK: Duration = Duration::from_millis(100);
/// How long [`Shell::rest`] waits for a change that is still being made.
const PUT_DOWN: Duration = Duration::from_secs(4);

impl gleanash_shell::Host for Shell {
    fn control(&self) -> &Arc<Control> {
        &self.control
    }
    fn ipc(&self, body: &[u8]) -> Vec<u8> {
        self.call(body)
    }
}

#[cfg(test)]
mod tests;
