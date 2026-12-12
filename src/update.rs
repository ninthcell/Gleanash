//! The desktop's update check and download (docs/DESKTOP_UPDATE.md §3 method B
//! "download", §4-1, §4-2, §4-5, §5-4; the command surface is docs/DESKTOP_IPC.md
//! "Updates").
//!
//! What this module does: now and then it fetches the signed manifest, checks it
//! with `gleanash-update` (signature, platform, channel, revocations, the `seq`
//! rule, the host list), and when a newer release is for this profile (rollout)
//! it downloads the exe next to the running one as `<exe>.new`, checks its size
//! and SHA-256 and keeps the result in `update-state.json`. When the person asks
//! (`update_apply`, U4) it swaps the exe in and has the watcher process
//! (`update_swap.rs`) start and guard the new one. What it does not do (U5):
//! show anything.
//!
//! Files, all in the running exe's folder (the same drive, so a later rename is
//! one step): `<exe>.new.part` while downloading (never resumed), `<exe>.new`
//! once complete and checked. Only one `.new` is kept; a newer release replaces
//! it, `rollout: 0` of the same release deletes it.
//!
//! Off (`state: "off"`): this build has no `GLEANASH_RELEASE_SEQ`, no
//! `GLEANASH_UPDATE_URL`, or `packaging/update-keys.json` has no key or host.
//! Nothing is asked of the network and no file is written.
//!
//! The request is one `GET` of the manifest (and one of the exe); nothing that
//! names the device, the library or this installation is sent.

use gleanash_update::manifest::MAX_FILE;
use gleanash_update::{embedded_trust, is_frozen, url_host, verify, verify_signed, Context, Manifest, Reject, State, Trust};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- build values

/// The release channel of this app.
pub const CHANNEL: &str = "stable";
/// The profile's update file (in the app data folder).
pub const STATE_FILE: &str = "update-state.json";
/// Between two automatic checks (§4-1).
pub const CHECK_EVERY: u64 = 6 * 3600;
/// A window shown again checks when the last check is older than this (§4-1).
pub const SHOW_STALE: u64 = 3600;
/// After this many hash or size mismatches in a row the release rests a day (§4-5).
pub const HASH_FAILS_MAX: u32 = 3;
/// How long such a release rests, seconds.
pub const REST_SECS: u64 = 86_400;
/// The first check comes this many seconds after start, plus up to `FIRST_CHECK_SPAN` more (§4-1: 1 to 3 minutes).
const FIRST_CHECK_MIN: u64 = 60;
const FIRST_CHECK_SPAN: u64 = 121;
/// Free space kept besides the exe itself.
const DISK_MARGIN: u64 = 16 << 20;
/// No release exe is larger than this (a manifest saying more is refused).
const MAX_EXE: u64 = 1 << 30;
/// The scheduler's wake-up while idle.
const TICK: Duration = Duration::from_secs(20);

/// The app updates itself. Not on macOS: the Mac App Store updates the app (review guideline 2.4.5(vii)).
/// A macOS build has no release number, no manifest address and no trusted keys, so [`Updater`] is off: no check,
/// no download, no swap, no watcher, and nothing goes out on the network for it.
pub const SELF_UPDATE: bool = !cfg!(target_os = "macos");

/// `GLEANASH_RELEASE_SEQ` at compile time: this exe's release number.
pub fn build_seq() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        option_env!("GLEANASH_RELEASE_SEQ").and_then(|s| s.trim().parse::<u64>().ok()).filter(|s| *s > 0)
    }
}

/// `GLEANASH_UPDATE_URL` at compile time: where the signed manifest is.
pub fn build_url() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        option_env!("GLEANASH_UPDATE_URL").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
}

/// This build can check for updates: both build values and the trusted keys and hosts are there.
pub fn build_enabled() -> bool {
    SELF_UPDATE && build_seq().is_some() && build_url().is_some() && gleanash_update::updates_configured()
}

/// For example `windows-x86_64`: what a manifest's `platform` must say.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

static EXE_VERSION: OnceLock<String> = OnceLock::new();

/// The desktop program tells its own version (`desktop-tauri`'s crate version);
/// without it this library's version is shown.
pub fn set_exe_version(v: &str) {
    let _ = EXE_VERSION.set(v.to_string());
}

pub fn exe_version() -> String {
    EXE_VERSION.get().cloned().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// How this process was started: by the person or the system, or by the watcher right after a swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Start {
    #[default]
    Normal,
    /// `--after-update`: the watcher started this exe, new, and waits for its "well".
    AfterUpdate,
}

/// `--after-update` in this process's arguments.
pub fn start_kind() -> Start {
    if std::env::args().skip(1).any(|a| a == "--after-update") {
        Start::AfterUpdate
    } else {
        Start::Normal
    }
}

/// Test mode only ([`crate::test_mode`]: never in a release build):
/// `GLEANASH_TEST_SEQ` stands in for the build's release number and turns the swap machinery on
/// without update keys or an address, so a test needs no signed manifest and no network.
fn test_seq() -> Option<u64> {
    if !SELF_UPDATE || !crate::test_mode() {
        return None;
    }
    std::env::var("GLEANASH_TEST_SEQ").ok()?.trim().parse::<u64>().ok().filter(|s| *s > 0)
}

/// Starts the watcher: `(<exe>.old, this process's id, background)`.
pub type SpawnWatcher = Arc<dyn Fn(&Path, u32, bool) -> std::io::Result<()> + Send + Sync>;

/// What the app tells the update's apply step about the rest of the program (`Control` is the real one).
pub trait ApplyHost: Send + Sync {
    /// What the person started that still runs: (can be cancelled, cannot be cancelled).
    fn busy(&self) -> (bool, bool);
    /// Cancel what can be cancelled.
    fn cancel(&self);
    /// The window is not shown (closed to the tray): the new process starts in the tray too.
    fn background(&self) -> bool;
    /// The swap is done and the watcher runs: close the library and end the process.
    fn exit(&self);
}

/// `update_apply` was refused: the reason, as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotReady(pub &'static str);

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- http

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// The server answered with this status.
    Status(u16),
    /// Could not connect, timed out, or the body broke off.
    Other(String),
}

/// The network, as this module needs it: `GET` a URL and read the body. A test
/// puts its own in; [`UreqHttp`] is the real one.
pub trait Http: Send + Sync {
    /// `big`: the exe (a long timeout) rather than the manifest.
    fn open(&self, url: &str, big: bool) -> Result<Box<dyn Read + Send>, NetError>;
}

/// `ureq`: https only, no cookies, no identity in the request.
pub struct UreqHttp {
    https_only: bool,
    /// Tests only: `(prefix, replacement)` of a URL (an `https://` host to a local server).
    #[cfg(test)]
    pub(crate) rewrite: Option<(String, String)>,
}

impl UreqHttp {
    pub fn new() -> UreqHttp {
        UreqHttp {
            https_only: true,
            #[cfg(test)]
            rewrite: None,
        }
    }
}

impl Default for UreqHttp {
    fn default() -> Self {
        UreqHttp::new()
    }
}

impl Http for UreqHttp {
    fn open(&self, url: &str, big: bool) -> Result<Box<dyn Read + Send>, NetError> {
        #[cfg(test)]
        let (url, https_only) = match &self.rewrite {
            Some((from, to)) if url.starts_with(from.as_str()) => (format!("{to}{}", &url[from.len()..]), false),
            _ => (url.to_string(), self.https_only),
        };
        #[cfg(not(test))]
        let (url, https_only) = (url.to_string(), self.https_only);
        let mut b = ureq::Agent::config_builder().https_only(https_only).timeout_connect(Some(Duration::from_secs(10))).user_agent("Gleanash");
        #[cfg(test)]
        {
            // The local test server is never reached through a proxy of the machine.
            b = b.proxy(None);
        }
        b = if big {
            b.timeout_global(Some(Duration::from_secs(30 * 60)))
        } else {
            b.timeout_global(Some(Duration::from_secs(30)))
        };
        let agent: ureq::Agent = b.build().into();
        let resp = agent.get(&url).call().map_err(|e| match e {
            ureq::Error::StatusCode(c) => NetError::Status(c),
            o => NetError::Other(o.to_string()),
        })?;
        let limit = if big { MAX_EXE + 1 } else { MAX_FILE as u64 + 1 };
        Ok(Box::new(resp.into_body().into_with_config().limit(limit).reader()))
    }
}

/// The body of `url` in memory, at most `max` bytes (`None`: larger).
fn get_small(http: &dyn Http, url: &str, max: usize) -> Result<Option<Vec<u8>>, NetError> {
    let mut r = http.open(url, false)?;
    let mut out = Vec::new();
    (&mut r).take(max as u64 + 1).read_to_end(&mut out).map_err(|e| NetError::Other(e.to_string()))?;
    Ok((out.len() <= max).then_some(out))
}

// ---------------------------------------------------------------- the state file

/// A release found in a manifest.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub seq: u64,
    pub version: String,
    pub size: u64,
    /// Lower-case hex SHA-256 of the exe.
    pub sha256: String,
    /// By language code (`ko`, `en`, `ja`, `zh`, `default`).
    pub notes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_seq: Option<u64>,
}

impl Found {
    fn of(m: &Manifest) -> Found {
        Found { seq: m.seq, version: m.version.clone(), size: m.size, sha256: m.sha256.clone(), notes: m.notes.clone(), min_seq: m.min_seq }
    }
}

/// The downloaded and checked `<exe>.new`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    #[serde(flatten)]
    pub found: Found,
    /// `max_seq` before this one was accepted: given back when the file is dropped
    /// unused (`rollout: 0`, the file gone), so the same release can come again.
    pub prev_max_seq: u64,
    /// Unix seconds.
    pub downloaded_at: u64,
}

/// A release whose download failed its check, and how often in a row.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct HashFails {
    pub seq: u64,
    pub count: u32,
}

/// A release that is not tried again until `until` (Unix seconds).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Rest {
    pub seq: u64,
    pub until: u64,
}

/// Where a swap of the exe stands (docs/DESKTOP_UPDATE.md §3 B steps 3 to 7).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SwapPhase {
    /// `<exe>` is the new file and `<exe>.old` the previous one; the watcher waits for the new process to say it is well.
    Swapped,
    /// The new process reached its first screen (or the tray) and said so. The next start deletes `.old` and `.bad`.
    Healthy,
    /// The watcher put the previous exe back (`<exe>.bad` is the failed one). The next start deletes `.bad`.
    RolledBack,
}

/// A swap that was made: written after the renames and before the watcher is started, and kept until the
/// next start has cleaned up. Only this record tells the watcher, and a start after a crash, what happened.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Swap {
    /// The release that was swapped in.
    pub seq: u64,
    pub to_version: String,
    pub notes: BTreeMap<String, String>,
    /// What was running before.
    pub from_seq: u64,
    pub from_version: String,
    pub phase: SwapPhase,
    /// Unix seconds of the swap.
    pub at: u64,
    /// `RolledBack` only: `timeout` (no "well" within the time) or `died` (the new process ended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// "Updated to a new version" (status `updated`), kept until the page says it showed it (`update_ack`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Updated {
    pub from: String,
    pub to: String,
    pub notes: BTreeMap<String, String>,
}

/// "The update did not start and the previous version came back" (status `rolled_back`), kept until `update_ack`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RolledBack {
    /// The release that failed.
    pub version: String,
    pub seq: u64,
    pub reason: String,
}

/// `<app data>/update-state.json`: the crate's [`State`] (`max_seq`, `revoked`,
/// `failed_seqs`, `profile_random`, `format`) and, next to it, what this module
/// and U4 remember. Fields that this version does not know are kept when the file
/// is written again (U4 may add its own).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct StateFile {
    #[serde(flatten)]
    pub core: State,
    /// The verified download, if there is one. U4 hashes the file again before swapping.
    pub staged: Option<Staged>,
    pub hash_fails: Option<HashFails>,
    pub rest: Option<Rest>,
    /// Unix seconds of the last finished check, successful or not.
    pub last_check: Option<u64>,
    /// Unix seconds of the last check that read a valid manifest.
    pub last_ok: Option<u64>,
    /// The last valid manifest was older than the freeze limit (`gleanash_update::FREEZE_DAYS`).
    pub frozen: bool,
    /// The last swap of the exe, until the start after its "well" has cleaned up (U4).
    pub swap: Option<Swap>,
    /// Shown once by the page after a swap went well; `update_ack` clears it.
    pub updated: Option<Updated>,
    /// Shown once by the page after a rollback; `update_ack` clears it.
    pub rolled_back: Option<RolledBack>,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

impl StateFile {
    pub fn new() -> StateFile {
        StateFile { core: State::new(), ..StateFile::default() }
    }

    pub fn from_json(s: &str) -> Option<StateFile> {
        let mut f: StateFile = serde_json::from_str(s).ok()?;
        if f.core.format == 0 {
            f.core.format = 1;
        }
        (f.core.format == 1).then_some(f)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("state serializes") + "\n"
    }

    /// The file at `path`: a missing file is a new state; a damaged one is kept as
    /// `<path>.bad` and a new state starts with the revocations that can still be read
    /// from it (a file of another format or with one wrong field keeps them).
    /// A file that is there but cannot be read (locked, no access) is an error: the
    /// caller must not start over and write a new state over it (its revocations).
    pub fn load(path: &Path) -> std::io::Result<StateFile> {
        let s = match std::fs::read(path) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StateFile::new()),
            Err(e) => return Err(e),
        };
        Ok(StateFile::from_json(&s).unwrap_or_else(|| {
            let _ = std::fs::copy(path, path.with_extension("json.bad"));
            let mut f = StateFile::new();
            if let Some(r) = serde_json::from_str::<Value>(&s).ok().as_ref().and_then(|v| v.get("revoked")).and_then(Value::as_array) {
                f.core.revoked.extend(r.iter().filter_map(Value::as_str).map(String::from));
            }
            f
        }))
    }

    /// Write through a temporary file and a rename. The rename is tried a few times:
    /// the watcher process may be reading the file at that moment (Windows refuses a
    /// rename over an open file).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(self.to_json().as_bytes())?;
        f.sync_all()?;
        drop(f);
        let mut last = Ok(());
        for _ in 0..10 {
            last = std::fs::rename(&tmp, path);
            if last.is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        last
    }

    /// The file at `path` if it is there and valid; a missing or damaged file is `None`
    /// and nothing is changed on disk (the watcher reads this way, every few hundred ms).
    pub fn read(path: &Path) -> Option<StateFile> {
        StateFile::from_json(&std::fs::read_to_string(path).ok()?)
    }
}

// ---------------------------------------------------------------- the updater

/// What an [`Updater`] needs to know.
pub struct Setup {
    pub app_dir: PathBuf,
    /// The running exe: `<exe>.new` is made beside it.
    pub exe: PathBuf,
    /// `None`: updates are off.
    pub trust: Option<Trust>,
    /// This exe's `seq` (0: off).
    pub own_seq: u64,
    /// This exe's version, for the status.
    pub version: String,
    /// The manifest's address (empty: off).
    pub url: String,
    pub http: Arc<dyn Http>,
    /// Unix seconds. Tests move it.
    pub clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// "Check for new versions automatically" (the setting).
    pub auto: bool,
    /// How this process was started.
    pub start: Start,
    /// Starts `<exe>.old --update-watch <pid> [--background]` (tests record the call).
    pub spawn: SpawnWatcher,
    /// A test run: the swap works without keys and an address (see [`test_seq`]); nothing is ever fetched.
    pub test_swap: bool,
}

impl Setup {
    /// The build's values and the running exe.
    pub fn from_build(app_dir: &Path, auto: bool) -> Setup {
        let test = test_seq();
        Setup {
            app_dir: app_dir.to_path_buf(),
            exe: std::env::current_exe().unwrap_or_default(),
            trust: if SELF_UPDATE { embedded_trust().ok().filter(|t| t.configured()) } else { None },
            own_seq: test.or(build_seq()).unwrap_or(0),
            version: exe_version(),
            url: build_url().unwrap_or_default(),
            http: Arc::new(UreqHttp::new()),
            clock: Arc::new(unix_now),
            auto,
            start: start_kind(),
            spawn: Arc::new(crate::update_swap::spawn_watcher),
            test_swap: test.is_some(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Idle,
    Checking,
    Downloading { done: u64, total: u64 },
    /// A newer release exists but cannot be downloaded here (the folder cannot be written, no space).
    DownloadPage,
    UpToDate,
    Failed,
    /// `update_apply` waits for something the person started to end.
    Waiting { cancellable: bool },
    /// The swap is under way; the process ends soon.
    Applying,
    /// The swap did not happen (`swap_failed`, `hash_mismatch`); the old version goes on.
    ApplyFailed,
}

struct Inner {
    sf: StateFile,
    /// `update-state.json` is there but could not be read: `sf` is not what the
    /// profile has learned (its revocations), so nothing is written over the file and no
    /// check runs until a later attempt reads it.
    unread: bool,
    phase: Phase,
    /// The error code of the last check, if it failed.
    error: Option<String>,
    /// The newer release the last check found (shown while downloading and for the download page).
    offer: Option<Found>,
    /// A release the check skipped on purpose (failed before, resting).
    skipped: Option<u64>,
    next_check: u64,
    /// The last status sent as an event.
    emitted: String,
    /// The release being applied (`waiting`, `applying`): `staged` is emptied when the files are swapped.
    applying: Option<Found>,
}

/// Checks and downloads. One per app (`Control` owns it).
pub struct Updater {
    s: Setup,
    enabled: bool,
    ctx_platform: String,
    started_at: u64,
    inner: Mutex<Inner>,
    cv: Condvar,
    busy: AtomicBool,
    stop: AtomicBool,
    auto: AtomicBool,
    /// An apply runs (waiting or swapping).
    apply_active: AtomicBool,
    /// `update_apply {force: true}` was asked: cancel what can be cancelled.
    apply_force: AtomicBool,
    listener: Mutex<Option<Box<dyn Fn(Value) + Send + Sync>>>,
}

/// Why a download did not end in a file.
enum Dl {
    /// The folder cannot be written or is too full: the person goes to the download page.
    NoWrite,
    /// Size or SHA-256 differs from the manifest.
    Mismatch,
    /// The connection failed or broke off.
    Net,
    Io,
    Stopped,
    /// The manifest asks for an exe larger than any release.
    TooBig,
}

struct BusyGuard<'a>(&'a AtomicBool);
impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    u64::from_le_bytes(b)
}

impl Updater {
    /// Off in this build, or with the build's values: what the app uses.
    pub fn from_build(app_dir: &Path, auto: bool) -> Arc<Updater> {
        Updater::new(Setup::from_build(app_dir, auto))
    }

    pub fn new(s: Setup) -> Arc<Updater> {
        let enabled = SELF_UPDATE && s.own_seq > 0 && (s.test_swap || (s.trust.as_ref().is_some_and(|t| t.configured()) && !s.url.is_empty()));
        let now = (s.clock)();
        // Leftovers of an earlier swap or download: before the state is read (docs/DESKTOP_UPDATE.md §3 B "시작할 때 정리").
        if SELF_UPDATE {
            crate::update_swap::reconcile(&s.app_dir, &s.exe, s.start, s.own_seq, now);
        }
        let loaded = if enabled { StateFile::load(&s.app_dir.join(STATE_FILE)) } else { Ok(StateFile::new()) };
        let up = Updater {
            enabled,
            ctx_platform: platform(),
            started_at: now,
            auto: AtomicBool::new(s.auto),
            inner: Mutex::new(Inner {
                sf: StateFile::new(),
                unread: false,
                phase: Phase::Idle,
                error: None,
                offer: None,
                skipped: None,
                next_check: now + FIRST_CHECK_MIN + random_u64() % FIRST_CHECK_SPAN,
                emitted: String::new(),
                applying: None,
            }),
            s,
            cv: Condvar::new(),
            busy: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            apply_active: AtomicBool::new(false),
            apply_force: AtomicBool::new(false),
            listener: Mutex::new(None),
        };
        if enabled {
            let mut i = lock(&up.inner);
            match loaded {
                Ok(sf) => up.adopt(&mut i, sf),
                Err(e) => {
                    eprintln!("update: reading {STATE_FILE}: {e}");
                    i.unread = true;
                    i.error = Some("state_io".into());
                }
            }
            i.emitted = up.status_of(&i).to_string();
        }
        Arc::new(up)
    }

    /// Take the state read from the file: give the profile its random bytes, forget a download that is gone.
    fn adopt(&self, i: &mut Inner, sf: StateFile) {
        i.sf = sf;
        i.unread = false;
        let mut dirty = i.sf.core.ensure_profile_random({
            let mut r = [0u8; 16];
            let _ = getrandom::fill(&mut r);
            r
        });
        dirty |= self.check_staged(i);
        if dirty {
            self.persist(i);
        }
    }

    /// The state file could not be read at start: try again (before each check). True when the state is the file's now.
    fn reread(&self, i: &mut Inner) -> bool {
        if !i.unread {
            return true;
        }
        match StateFile::load(&self.state_path()) {
            Ok(sf) => {
                self.adopt(i, sf);
                true
            }
            Err(e) => {
                eprintln!("update: reading {STATE_FILE}: {e}");
                false
            }
        }
    }

    /// Called with this status object whenever it changes.
    pub fn set_listener(&self, f: impl Fn(Value) + Send + Sync + 'static) {
        *lock(&self.listener) = Some(Box::new(f));
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Checks need keys and an address; a test run of the swap has neither.
    fn can_check(&self) -> bool {
        self.enabled && self.s.trust.is_some()
    }

    pub fn auto(&self) -> bool {
        self.auto.load(Ordering::SeqCst)
    }

    /// `<exe>.new`.
    pub fn new_path(&self) -> PathBuf {
        suffixed(&self.s.exe, ".new")
    }

    fn part_path(&self) -> PathBuf {
        suffixed(&self.s.exe, ".new.part")
    }

    fn state_path(&self) -> PathBuf {
        self.s.app_dir.join(STATE_FILE)
    }

    /// The verified download, if there is one.
    pub fn staged(&self) -> Option<Staged> {
        lock(&self.inner).sf.staged.clone()
    }

    fn now(&self) -> u64 {
        (self.s.clock)()
    }

    /// Write the state. False when it was not written: never over a file that could not be read (its revocations
    /// would be lost), and the write itself can fail.
    fn persist(&self, i: &Inner) -> bool {
        if i.unread {
            return false;
        }
        match std::fs::create_dir_all(&self.s.app_dir).and_then(|_| i.sf.save(&self.state_path())) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("update: writing {STATE_FILE}: {e}");
                false
            }
        }
    }

    /// Mutate the inner state under the lock, then tell the listener if the status changed.
    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let (r, ev) = {
            let mut i = lock(&self.inner);
            let r = f(&mut i);
            let st = self.status_of(&i);
            let s = st.to_string();
            let ev = (s != i.emitted).then(|| {
                i.emitted = s;
                st
            });
            (r, ev)
        };
        if let Some(st) = ev {
            if let Some(l) = lock(&self.listener).as_ref() {
                l(st);
            }
        }
        r
    }

    // ------------------------------------------------------------ status

    /// The status object (`update_status`'s answer and the `update` event's `status`).
    pub fn status(&self) -> Value {
        self.status_of(&lock(&self.inner))
    }

    fn status_of(&self, i: &Inner) -> Value {
        let (state, new, progress): (&str, Option<&Found>, Option<(u64, u64)>) = if !self.enabled {
            ("off", None, None)
        } else {
            match (&i.phase, &i.sf.staged) {
                (Phase::Waiting { .. }, _) => ("waiting", i.applying.as_ref(), None),
                (Phase::Applying, _) => ("applying", i.applying.as_ref(), None),
                // The swap did not happen: the file waits still (or was dropped, a hash mismatch).
                (Phase::ApplyFailed, st) => ("error", st.as_ref().map(|s| &s.found), None),
                (Phase::Downloading { done, total }, _) => ("downloading", i.offer.as_ref(), Some((*done, *total))),
                (_, Some(st)) => ("ready", Some(&st.found), None),
                (Phase::Checking, None) => ("checking", None, None),
                (Phase::DownloadPage, None) => ("download_page", i.offer.as_ref(), None),
                (Phase::UpToDate, None) => ("up_to_date", None, None),
                (Phase::Failed, None) => ("error", None, None),
                (Phase::Idle, None) => ("idle", None, None),
            }
        };
        let new = new.map(|f| {
            json!({"version": f.version, "seq": f.seq, "notes": f.notes, "size": f.size,
                   "urgent": f.min_seq.is_some_and(|m| self.s.own_seq < m)})
        });
        json!({
            "state": state,
            "current": {"version": self.s.version, "seq": self.s.own_seq},
            "auto": self.auto(),
            "last_check": i.sf.last_check,
            "last_ok": i.sf.last_ok,
            "frozen": i.sf.frozen,
            "error": i.error,
            "new": new,
            "progress": progress.map(|(d, t)| json!({"done": d, "total": t})),
            "skipped_seq": i.skipped,
            "waiting": match i.phase {
                Phase::Waiting { cancellable } if self.enabled => json!({"cancellable": cancellable}),
                _ => Value::Null,
            },
            "updated": self.enabled.then(|| i.sf.updated.as_ref().map(|u| json!({"from": u.from, "to": u.to, "notes": u.notes}))).flatten(),
            "rolled_back": self.enabled.then(|| i.sf.rolled_back.as_ref().map(|r| json!({"version": r.version, "seq": r.seq, "reason": r.reason}))).flatten(),
        })
    }

    // ------------------------------------------------------------ applying (U4)

    /// `update_apply`: swap the downloaded exe in and restart (docs/DESKTOP_UPDATE.md §3 B, §4-4).
    /// Only with a verified file waiting. Returns at once with the status (`waiting` while
    /// something the person started runs, else `applying`); the rest runs in the background
    /// and ends in `host.exit()` (or, when the swap fails, in `error` with `swap_failed`).
    /// `force`: cancel what can be cancelled instead of waiting for it; asked again while
    /// waiting, it turns a waiting apply into a forcing one.
    pub fn apply(self: &Arc<Self>, host: Arc<dyn ApplyHost>, force: bool) -> Result<Value, NotReady> {
        if !self.enabled {
            return Err(NotReady("updates are off in this build"));
        }
        if force {
            self.apply_force.store(true, Ordering::SeqCst);
        }
        if self.apply_active.swap(true, Ordering::SeqCst) {
            return Ok(self.status());
        }
        let ready = self.with(|i| {
            if self.stop.load(Ordering::SeqCst) || matches!(i.phase, Phase::Downloading { .. }) {
                return None;
            }
            let found = i.sf.staged.as_ref().map(|s| s.found.clone())?;
            let (can, other) = host.busy();
            i.applying = Some(found);
            i.error = None;
            i.phase = if can || other { Phase::Waiting { cancellable: can } } else { Phase::Applying };
            Some(())
        });
        if ready.is_none() {
            self.apply_active.store(false, Ordering::SeqCst);
            self.apply_force.store(false, Ordering::SeqCst);
            return Err(NotReady("no downloaded update waits"));
        }
        let st = self.status();
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("update-apply".into()).spawn(move || me.run_apply(host));
        if spawned.is_err() {
            self.apply_failed("swap_failed");
        }
        Ok(st)
    }

    /// The thread of `apply`: wait for the person's jobs, then swap.
    fn run_apply(self: Arc<Self>, host: Arc<dyn ApplyHost>) {
        // A check or download still running ends first (it could replace the file).
        while self.busy.swap(true, Ordering::SeqCst) {
            if self.stop.load(Ordering::SeqCst) {
                return self.apply_failed("swap_failed");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _g = BusyGuard(&self.busy);
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return self.apply_failed("swap_failed");
            }
            let (can, other) = host.busy();
            if !can && !other {
                break;
            }
            if can && self.apply_force.load(Ordering::SeqCst) {
                host.cancel();
            }
            self.with(|i| i.phase = Phase::Waiting { cancellable: can });
            std::thread::sleep(Duration::from_millis(100));
        }
        self.with(|i| i.phase = Phase::Applying);
        match self.swap_in(host.background()) {
            Ok(()) => host.exit(),
            Err(code) => self.apply_failed(code),
        }
    }

    /// The apply ended without a swap: the old version goes on, the status says why.
    fn apply_failed(&self, code: &'static str) {
        self.with(|i| {
            i.phase = Phase::ApplyFailed;
            i.error = Some(code.to_string());
            i.applying = None;
        });
        self.apply_force.store(false, Ordering::SeqCst);
        self.apply_active.store(false, Ordering::SeqCst);
    }

    /// §3 B steps 2 and 3 and the watcher: hash the file again, swap the names, write the record,
    /// start the watcher. Nothing is left half done on failure. After `Ok` the process must end.
    fn swap_in(&self, background: bool) -> Result<(), &'static str> {
        let Some(st) = lock(&self.inner).sf.staged.clone() else { return Err("swap_failed") };
        let (exe, new) = (self.s.exe.clone(), self.new_path());
        // (a) The file is what was verified at the download. It is held from here to its rename, so that
        // nobody can write or replace it in between.
        let mut held = match crate::update_swap::Held::open(&new) {
            Ok(h) => Some(h),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                eprintln!("update: opening {}: {e}", new.display());
                return Err("swap_failed");
            }
        };
        if !held.as_mut().is_some_and(|h| h.matches(st.found.size, &st.found.sha256)) {
            drop(held);
            self.with(|i| {
                self.unstage(i, true);
                self.persist(i);
            });
            return Err("hash_mismatch");
        }
        let held = held.expect("matched above");
        // (c) `<exe>` to `<exe>.old`, the held file to `<exe>`; undone when the second step fails.
        crate::update_swap::swap_files(&exe, held).map_err(|e| {
            eprintln!("update: swapping the exe: {e}");
            "swap_failed"
        })?;
        // The record comes after the renames and before the watcher: only a crash in between leaves the new exe
        // without a record, and a record without a swap is never written.
        let record = Swap {
            seq: st.found.seq,
            to_version: st.found.version.clone(),
            notes: st.found.notes.clone(),
            from_seq: self.s.own_seq,
            from_version: self.s.version.clone(),
            phase: SwapPhase::Swapped,
            at: self.now(),
            reason: None,
        };
        let undo = |me: &Updater| {
            let _ = crate::update_swap::undo_swap(&exe, &new);
            me.with(|i| {
                i.sf.swap = None;
                i.sf.staged = Some(st.clone());
                me.persist(i);
            });
        };
        let saved = self.with(|i| {
            i.sf.staged = None;
            i.sf.swap = Some(record);
            std::fs::create_dir_all(&self.s.app_dir).and_then(|_| i.sf.save(&self.state_path())).is_ok()
        });
        if !saved {
            undo(self);
            return Err("swap_failed");
        }
        // (d) The watcher waits for this process to end, then starts the new exe.
        if let Err(e) = (self.s.spawn)(&crate::update_swap::old_path(&exe), std::process::id(), background) {
            eprintln!("update: starting the watcher: {e}");
            undo(self);
            return Err("swap_failed");
        }
        Ok(())
    }

    /// The page showed the "updated" or "rolled back" notice: forget it.
    pub fn ack(&self) {
        if !self.enabled {
            return;
        }
        self.with(|i| {
            if i.sf.updated.take().is_some() | i.sf.rolled_back.take().is_some() {
                self.persist(i);
            }
        });
    }

    /// This process reached its first screen (or the tray) with the library open: the swap that
    /// started it went well. Writes the "well" the watcher waits for, and the "updated" notice.
    /// Nothing happens when no swap waits (the usual start).
    pub fn mark_healthy(&self) {
        if !self.enabled {
            let path = self.state_path();
            if let Some(mut sf) = StateFile::read(&path) {
                if crate::update_swap::healthy_on(&mut sf, self.s.own_seq, self.s.start) {
                    let _ = sf.save(&path);
                }
            }
            return;
        }
        self.with(|i| {
            if crate::update_swap::healthy_on(&mut i.sf, self.s.own_seq, self.s.start) {
                self.persist(i);
            }
        });
    }

    // ------------------------------------------------------------ settings and schedule

    /// "Check for new versions automatically". Turning it on checks soon when the last check is old.
    pub fn set_auto(&self, on: bool) {
        self.auto.store(on, Ordering::SeqCst);
        if !self.enabled {
            return;
        }
        let now = self.now();
        self.with(|i| {
            if on && self.stale(i, now) {
                i.next_check = now;
            }
        });
        self.cv.notify_all();
    }

    fn stale(&self, i: &Inner, now: u64) -> bool {
        now.saturating_sub(i.sf.last_check.unwrap_or(0).max(self.started_at)) > SHOW_STALE
    }

    /// Would showing the window now start a check (auto on, last check older than an hour)?
    pub fn wants_check_on_show(&self) -> bool {
        self.can_check() && self.auto() && !self.stop.load(Ordering::SeqCst) && !self.busy.load(Ordering::SeqCst) && self.stale(&lock(&self.inner), self.now())
    }

    /// The window was shown again (tray, second start): check, in the background, if the last check is old.
    pub fn window_shown(self: &Arc<Self>) {
        if !self.wants_check_on_show() {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let now = me.now();
            me.with(|i| i.next_check = now + CHECK_EVERY);
            me.check_blocking();
        });
    }

    /// "Check now": in the background, whatever the setting says. The result comes as `update` events.
    /// Returns the status at this moment: "checking" when one was started (or was already running).
    pub fn check_now(self: &Arc<Self>) -> Value {
        if !self.enabled || self.stop.load(Ordering::SeqCst) || self.busy.swap(true, Ordering::SeqCst) {
            return self.status();
        }
        self.with(|i| i.phase = Phase::Checking);
        let st = self.status();
        let me = self.clone();
        std::thread::spawn(move || me.run_check());
        st
    }

    /// One scheduler step: a check when it is time and the setting is on. The thread calls it every few seconds; tests call it with a moved clock.
    pub fn tick(&self) {
        if !self.can_check() || self.stop.load(Ordering::SeqCst) {
            return;
        }
        let now = self.now();
        let due = self.with(|i| {
            let due = now >= i.next_check;
            if due {
                i.next_check = now + CHECK_EVERY;
            }
            due
        });
        if due && self.auto() {
            self.check_blocking();
        }
    }

    /// Start the scheduler thread (nothing happens when updates are off).
    pub fn start(self: &Arc<Self>) {
        if !self.enabled {
            return;
        }
        let me = self.clone();
        let _ = std::thread::Builder::new().name("update".into()).spawn(move || {
            let m = Mutex::new(());
            while !me.stop.load(Ordering::SeqCst) {
                me.tick();
                let g = lock(&m);
                let _ = me.cv.wait_timeout(g, TICK);
            }
        });
    }

    /// Stop the scheduler and any download in progress.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.cv.notify_all();
    }

    // ------------------------------------------------------------ the check

    /// Check now and, if a newer release is for this profile, download it. Blocks.
    /// False when updates are off or a check is already running.
    pub fn check_blocking(&self) -> bool {
        if !self.enabled || self.stop.load(Ordering::SeqCst) {
            return false;
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.run_check();
        true
    }

    /// The check itself; `busy` is held by the caller and given back here.
    fn run_check(&self) {
        let _g = BusyGuard(&self.busy);
        let now = self.now();
        self.with(|i| {
            i.phase = Phase::Checking;
            i.sf.last_check = Some(now);
        });
        let r = self.check_inner(now);
        self.with(|i| {
            // An apply that waits for this check to end keeps its own state (`waiting`, `applying`).
            let applying = self.apply_active.load(Ordering::SeqCst);
            match r {
                Ok(p) => {
                    if !applying {
                        i.phase = p;
                    }
                    i.error = None;
                }
                Err(code) => {
                    if !applying {
                        i.phase = Phase::Failed;
                    }
                    i.error = Some(code.to_string());
                }
            }
            self.persist(i);
        });
    }

    fn check_inner(&self, now: u64) -> Result<Phase, &'static str> {
        let trust = self.s.trust.as_ref().ok_or("no_keys")?;
        // Without what the profile has learned (revoked keys, the newest manifest seen) no manifest is judged.
        if !self.with(|i| self.reread(i)) {
            return Err("state_io");
        }
        let ctx = Context { platform: &self.ctx_platform, channel: CHANNEL, own_seq: self.s.own_seq };
        let bytes = match get_small(&*self.s.http, &self.s.url, MAX_FILE) {
            Ok(Some(b)) => b,
            Ok(None) => return Err("malformed"),
            Err(_) => return Err("network"),
        };
        let core = lock(&self.inner).sf.core.clone();
        // Signature first: even a manifest with nothing new tells its age and may revoke a key.
        let signed = verify_signed(&bytes, trust, &core, &ctx).map_err(|r| r.code())?;
        let m = signed.manifest.clone();
        let saved = self.with(|i| {
            // A newly revoked key may have vouched for the file that waits: it goes, and comes again if this
            // manifest still offers it.
            if i.sf.core.apply_revocations(&signed) {
                self.unstage(i, true);
            }
            // The newest authentic manifest seen: an older one is a replay; `verify` refuses it below
            // and it must not stop a release either.
            let stale = i.sf.core.is_stale(&signed);
            // The reserve key's release outranks a waiting file of a later number, or other bytes under the same one
            // (a leaked primary key).
            let outranked = i.sf.staged.as_ref().is_some_and(|s| s.found.seq > m.seq || (s.found.seq == m.seq && s.found.sha256 != m.sha256));
            if !stale && signed.reserve && outranked {
                self.unstage(i, true);
            }
            i.sf.core.note_seen(&signed);
            i.sf.frozen = is_frozen(&m, now);
            i.sf.last_ok = Some(now);
            // The release was stopped (§5-4): the file waiting for the person goes.
            if !stale && m.rollout == 0 && i.sf.staged.as_ref().is_some_and(|s| s.found.seq == m.seq) {
                self.unstage(i, true);
            }
            i.skipped = None;
            self.persist(i)
        });
        // What this manifest taught (a revocation above all) must be on disk before anything is downloaded on its
        // strength: the next start reads the file, and without the revocation would trust the key again.
        if !saved {
            return Err("state_io");
        }
        let core = lock(&self.inner).sf.core.clone();
        match verify(&bytes, trust, &core, &ctx) {
            Ok(m) => self.offer(&m, now),
            Err(Reject::NotNewer) => {
                let staged_same = lock(&self.inner).sf.staged.as_ref().is_some_and(|s| s.found.seq == m.seq);
                if m.seq > self.s.own_seq && !staged_same {
                    // Accepted before and not here any more (it failed to start): not downloaded again.
                    self.with(|i| i.skipped = Some(m.seq));
                }
                Ok(Phase::UpToDate)
            }
            Err(r) => Err(r.code()),
        }
    }

    /// A newer release: skip it, or download it.
    fn offer(&self, m: &Manifest, now: u64) -> Result<Phase, &'static str> {
        let found = Found::of(m);
        let skip = self.with(|i| {
            let rest = i.sf.rest.as_ref().is_some_and(|r| r.seq == m.seq && now < r.until);
            if i.sf.core.has_failed(m.seq) || rest {
                i.skipped = Some(m.seq);
                return Some(Phase::UpToDate);
            }
            if !i.sf.core.in_rollout(m.seq, m.rollout) {
                return Some(Phase::UpToDate);
            }
            if i.sf.staged.as_ref().is_some_and(|s| s.found.seq == m.seq) {
                return Some(Phase::UpToDate);
            }
            i.offer = Some(found.clone());
            i.phase = Phase::Downloading { done: 0, total: m.size };
            None
        });
        if let Some(p) = skip {
            return Ok(p);
        }
        match self.download(m, now) {
            Ok(()) => Ok(Phase::UpToDate),
            Err(Dl::NoWrite) => Ok(Phase::DownloadPage),
            Err(Dl::Mismatch) => Err("hash_mismatch"),
            Err(Dl::Net) => Err("download_failed"),
            Err(Dl::Io) => Err("io"),
            Err(Dl::TooBig) => Err("malformed"),
            Err(Dl::Stopped) => Ok(Phase::Idle),
        }
    }

    /// Drop the downloaded file and its record. `restore`: give the accepted `seq` back.
    fn unstage(&self, i: &mut Inner, restore: bool) {
        if let Some(st) = i.sf.staged.take() {
            let _ = std::fs::remove_file(self.new_path());
            let _ = std::fs::remove_file(self.part_path());
            if restore && i.sf.core.max_seq == st.found.seq {
                i.sf.core.max_seq = st.prev_max_seq;
            }
        }
    }

    /// At start: is the recorded download still there and still needed? True when the file changed.
    fn check_staged(&self, i: &mut Inner) -> bool {
        let Some(st) = i.sf.staged.clone() else { return false };
        if st.found.seq <= self.s.own_seq {
            // Applied (this exe is that release or newer): nothing waits any more.
            i.sf.staged = None;
            let _ = std::fs::remove_file(self.new_path());
            return true;
        }
        let ok = std::fs::metadata(self.new_path()).is_ok_and(|m| m.is_file() && m.len() == st.found.size);
        if !ok {
            self.unstage(i, true);
            return true;
        }
        false
    }

    fn download(&self, m: &Manifest, now: u64) -> Result<(), Dl> {
        if m.size > MAX_EXE {
            return Err(Dl::TooBig);
        }
        let new = self.new_path();
        let part = self.part_path();
        let dir = new.parent().unwrap_or(Path::new("."));
        if gleanash_store::space::free_bytes(dir).is_some_and(|free| free < m.size.saturating_add(DISK_MARGIN)) {
            return Err(Dl::NoWrite);
        }
        let mut f = std::fs::File::create(&part).map_err(|_| Dl::NoWrite)?;
        let fail = |e: Dl| {
            let _ = std::fs::remove_file(&part);
            Err(e)
        };
        let mut body = match self.s.http.open(&m.url, true) {
            Ok(b) => b,
            Err(_) => {
                drop(f);
                return fail(Dl::Net);
            }
        };
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        let mut last = Instant::now();
        let outcome: Result<(), Dl> = loop {
            if self.stop.load(Ordering::SeqCst) {
                break Err(Dl::Stopped);
            }
            let n = match body.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => n,
                Err(_) => break Err(Dl::Net),
            };
            total += n as u64;
            if total > m.size {
                break Err(Dl::Mismatch);
            }
            hasher.update(&buf[..n]);
            if let Err(e) = f.write_all(&buf[..n]) {
                break Err(if gleanash_store::space::is_full(&e) { Dl::NoWrite } else { Dl::Io });
            }
            if last.elapsed() >= Duration::from_millis(250) {
                last = Instant::now();
                self.with(|i| i.phase = Phase::Downloading { done: total, total: m.size });
            }
        };
        let outcome = outcome.and_then(|_| f.sync_all().map_err(|_| Dl::Io));
        drop(f);
        if let Err(e) = outcome {
            if matches!(e, Dl::Mismatch) {
                self.note_mismatch(m.seq, now);
            }
            return fail(e);
        }
        let hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if total != m.size || hex != m.sha256 {
            self.note_mismatch(m.seq, now);
            return fail(Dl::Mismatch);
        }
        if std::fs::rename(&part, &new).is_err() {
            return fail(Dl::Io);
        }
        self.with(|i| {
            let prev = i.sf.staged.as_ref().map(|s| s.prev_max_seq).unwrap_or(i.sf.core.max_seq);
            i.sf.core.accept_seq(m.seq);
            i.sf.staged = Some(Staged { found: Found::of(m), prev_max_seq: prev, downloaded_at: now });
            i.phase = Phase::UpToDate;
            i.sf.hash_fails = None;
            i.sf.rest = None;
            self.persist(i);
        });
        Ok(())
    }

    /// A download failed its size or hash check (§4-5): three in a row rest the release for a day.
    fn note_mismatch(&self, seq: u64, now: u64) {
        self.with(|i| {
            let count = match &i.sf.hash_fails {
                Some(h) if h.seq == seq => h.count + 1,
                _ => 1,
            };
            if count >= HASH_FAILS_MAX {
                i.sf.hash_fails = None;
                i.sf.rest = Some(Rest { seq, until: now + REST_SECS });
            } else {
                i.sf.hash_fails = Some(HashFails { seq, count });
            }
            self.persist(i);
        });
    }
}

/// The open file is `size` bytes long and its SHA-256 is `sha256` (lower-case hex).
pub(crate) fn file_matches(f: &mut std::fs::File, size: u64, sha256: &str) -> bool {
    if f.metadata().map(|m| m.len()).ok() != Some(size) {
        return false;
    }
    let (mut h, mut buf) = (Sha256::new(), vec![0u8; 256 * 1024]);
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => h.update(&buf[..n]),
            Err(_) => return false,
        }
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    hex == sha256
}

pub(crate) fn suffixed(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

// ---------------------------------------------------------------- the owner's check

/// `gleanash.exe --check-update <url>` (docs/DESKTOP_UPDATE.md §5-1 step 5): fetch the
/// manifest from its public address, check signature, platform, channel, host and the exe
/// it points to (size and SHA-256), and say what it found. Keeps nothing: no state file,
/// no download on disk. Returns the process exit code: 0 all checks passed, 1 something
/// failed, 2 this build cannot check.
pub fn check_url_cli(url: &str, out: &mut dyn Write) -> i32 {
    if !SELF_UPDATE {
        let _ = writeln!(out, "This build does not update itself (the Mac App Store does): nothing to check.");
        return 2;
    }
    let Some(trust) = embedded_trust().ok().filter(|t| t.configured()) else {
        let _ = writeln!(out, "This build has no update keys or hosts (packaging/update-keys.json): nothing to check against.");
        return 2;
    };
    check_url_with(&UreqHttp::new(), &trust, build_seq().unwrap_or(0), url, out)
}

pub(crate) fn check_url_with(http: &dyn Http, trust: &Trust, own_seq: u64, url: &str, out: &mut dyn Write) -> i32 {
    let mut ok = true;
    let mut say = |good: bool, line: String| {
        ok &= good;
        let _ = writeln!(out, "{} {line}", if good { "ok  " } else { "FAIL" });
    };
    let bytes = match get_small(http, url, MAX_FILE) {
        Ok(Some(b)) => b,
        Ok(None) => {
            say(false, format!("{url}: larger than {MAX_FILE} bytes, not a manifest file"));
            return 1;
        }
        Err(e) => {
            say(false, format!("{url}: {e:?}"));
            return 1;
        }
    };
    say(true, format!("got {} bytes from {url}", bytes.len()));
    let ctx = Context { platform: &platform(), channel: CHANNEL, own_seq };
    let signed = match verify_signed(&bytes, trust, &State::new(), &ctx) {
        Ok(s) => s,
        Err(r) => {
            say(false, format!("manifest rejected: {r}"));
            return 1;
        }
    };
    let m = &signed.manifest;
    say(true, format!("signature valid (key {}), platform {}, channel {}", signed.signers.join(", "), m.platform, m.channel));
    say(true, format!("version {}, seq {}, rollout {}%, issued {}, size {}, sha256 {}", m.version, m.seq, m.rollout, m.issued, m.size, m.sha256));
    if !m.revoke.is_empty() {
        say(true, format!("revokes keys: {}", m.revoke.join(", ")));
    }
    let now = unix_now();
    say(!is_frozen(m, now), format!("issued {} ({})", m.issued, if is_frozen(m, now) { "older than 180 days: sign it again" } else { "fresh" }));
    let rel = match m.seq.cmp(&own_seq) {
        std::cmp::Ordering::Greater => "newer than this build",
        std::cmp::Ordering::Equal => "the same as this build",
        std::cmp::Ordering::Less => "older than this build",
    };
    say(true, format!("seq {} is {rel} (seq {own_seq})", m.seq));
    let host_ok = url_host(&m.url).is_some_and(|h| trust.hosts.iter().any(|a| *a == h));
    say(host_ok, format!("exe address {} ({})", m.url, if host_ok { "https, allowed host" } else { "not https on an allowed host" }));
    if !host_ok {
        return 1;
    }
    if m.size > MAX_EXE {
        say(false, format!("exe size {} is over the limit", m.size));
        return 1;
    }
    let mut body = match http.open(&m.url, true) {
        Ok(b) => b,
        Err(e) => {
            say(false, format!("downloading the exe: {e:?}"));
            return 1;
        }
    };
    let (mut h, mut total, mut buf) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
    let read_ok = loop {
        match body.read(&mut buf) {
            Ok(0) => break true,
            Ok(n) => {
                total += n as u64;
                if total > m.size {
                    break true;
                }
                h.update(&buf[..n]);
            }
            Err(e) => {
                say(false, format!("downloading the exe: {e}"));
                break false;
            }
        }
    };
    if read_ok {
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        say(total == m.size, format!("exe size {total} bytes (manifest {})", m.size));
        say(hex == m.sha256, format!("exe sha256 {hex}"));
    }
    let _ = writeln!(out, "{}", if ok { "All checks passed." } else { "Some checks FAILED." });
    i32::from(!ok)
}

/// Windows: a program without a console (the release exe) writes to the console
/// of the shell that started it, unless its output goes to a file or a pipe already.
#[cfg(windows)]
pub fn attach_parent_console() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    // SAFETY: plain Win32 calls; the handle of the opened CONOUT$ is leaked on purpose (it lives as the standard handle).
    unsafe {
        let cur = GetStdHandle(STD_OUTPUT_HANDLE);
        if !cur.is_null() && cur as isize != -1 {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
            let h = f.as_raw_handle();
            SetStdHandle(STD_OUTPUT_HANDLE, h);
            SetStdHandle(STD_ERROR_HANDLE, h);
            std::mem::forget(f);
        }
    }
}

#[cfg(not(windows))]
pub fn attach_parent_console() {}

// The update's tests drive an enabled `Updater`; the Mac build has none (`SELF_UPDATE`), so its test says that instead.
#[cfg(all(test, not(target_os = "macos")))]
#[path = "update_tests.rs"]
mod tests;

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;

    /// The Mac App Store updates the app. Whatever the build values, the updater is off: it says `off`,
    /// checks nothing, applies nothing, and never touches the network.
    #[test]
    fn the_mac_build_never_updates_itself() {
        struct NoNet;
        impl Http for NoNet {
            fn open(&self, _: &str, _: bool) -> Result<Box<dyn Read + Send>, NetError> {
                panic!("the Mac build asked the network for an update");
            }
        }
        assert!(!SELF_UPDATE && !build_enabled() && build_seq().is_none() && build_url().is_none());
        let dir = std::env::temp_dir().join(format!("gleanash-mac-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Setup::from_build(&dir, true);
        // Even a setup that asks for everything (a release number, an address, the test swap) stays off.
        s.own_seq = 7;
        s.url = "https://example.invalid/manifest".into();
        s.test_swap = true;
        s.http = Arc::new(NoNet);
        let up = Updater::new(s);
        assert!(!up.enabled());
        assert_eq!(up.status()["state"], "off");
        assert_eq!(up.check_now()["state"], "off");
        assert!(!up.check_blocking());
        up.start();
        up.window_shown();
        assert!(up.apply(Arc::new(NoHost), false).is_err());
        up.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct NoHost;
    impl ApplyHost for NoHost {
        fn busy(&self) -> (bool, bool) {
            (false, false)
        }
        fn cancel(&self) {}
        fn background(&self) -> bool {
            false
        }
        fn exit(&self) {}
    }
}
