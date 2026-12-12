//! Swapping the program's own exe, the watcher that guards the new one, and the clean-up
//! at start (docs/DESKTOP_UPDATE.md §3 method B steps 3 to 7, §4-5; the commands are in
//! docs/DESKTOP_IPC.md "The app's own update").
//!
//! The files, all next to the running exe (`<exe>` is `gleanash.exe` in a release):
//!
//! | file | what |
//! |---|---|
//! | `<exe>.new` | the downloaded, verified release (`update.rs`) |
//! | `<exe>.old` | the previous exe after a swap; the watcher runs from it |
//! | `<exe>.bad` | the new exe after a rollback |
//! | `<exe>.new.part` | a download in progress |
//!
//! The order of a swap (`Updater::swap_in`): rename `<exe>` to `<exe>.old` and `<exe>.new` to
//! `<exe>` ([`swap_files`]), write the record (`update-state.json`, field `swap`, phase `swapped`),
//! start `<exe>.old --update-watch <pid>` ([`spawn_watcher`]), then the program closes its
//! library and ends. The watcher ([`watch_main`]) waits for that process to end, starts
//! `<exe> --after-update`, and waits for the new process to write phase `healthy` into the
//! record (it does so when the library is open and the first screen or the tray is there).
//! No "well" within [`watch_secs`] seconds, or the new process ends: it kills the new one, records
//! the failure (`failed_seqs`, `rolled_back` notice), renames `<exe>` to `<exe>.bad` and `<exe>.old`
//! back to `<exe>`, and starts the old version.
//!
//! The next start ([`reconcile`]) cleans up from the record alone, so a watcher that died leaves
//! no mess: `healthy` deletes `.old` and `.bad`, `rolled_back` deletes `.bad`.
//!
//! What cannot be repaired by software is a power cut between the two renames of a swap (no
//! `<exe>` at all for a few milliseconds): the user guide says to rename `<exe>.old` back.

use crate::update::{suffixed, RolledBack, Start, StateFile, Swap, SwapPhase, Updated, STATE_FILE};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

/// How long the watcher gives the new process to say it is well (§3 B step 6).
pub const WATCH_SECS: u64 = 90;
/// Tests set this (seconds) to shorten [`WATCH_SECS`].
pub const WATCH_ENV: &str = "GLEANASH_UPDATE_WATCH_SECS";
/// The watcher's wait for the old process to end; after this it is ended (its library is closed by then).
const OLD_EXIT_WAIT: Duration = Duration::from_secs(90);
/// A `.new.part` this old is nobody's download (another copy of the program may be writing one).
const PART_STALE: Duration = Duration::from_secs(600);
/// A `.old` or `.bad` this old with no record at all is a leftover.
const STRAY_STALE: Duration = Duration::from_secs(86_400);
/// The watcher's note, in the app data folder (the last watch only).
pub const WATCH_LOG: &str = "update-watch.log";

/// The seconds the new process has: [`WATCH_ENV`] (1 to 3600) or [`WATCH_SECS`].
pub fn watch_secs() -> u64 {
    std::env::var(WATCH_ENV).ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|s| (1..=3600).contains(s)).unwrap_or(WATCH_SECS)
}

pub fn old_path(exe: &Path) -> PathBuf {
    suffixed(exe, ".old")
}

pub fn bad_path(exe: &Path) -> PathBuf {
    suffixed(exe, ".bad")
}

// ---------------------------------------------------------------- the renames

/// A rename, tried again a few times: a virus scanner may hold a fresh file for a moment.
fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = Ok(());
    for i in 0..6 {
        last = std::fs::rename(from, to);
        if last.is_ok() {
            return Ok(());
        }
        if i < 5 {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    last
}

/// `<exe>.new`, open from the check of its bytes to its rename. On Windows nobody else can write,
/// rename, replace or delete it meanwhile (only reading is shared), and the rename is of this very
/// file, by its handle, not of whatever has its name by then.
pub struct Held {
    file: std::fs::File,
    #[cfg(not(windows))]
    path: PathBuf,
}

impl Held {
    /// Tried again a few times, as [`rename_retry`]: another program may hold a fresh file for a moment.
    pub fn open(path: &Path) -> std::io::Result<Held> {
        let mut o = std::fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Foundation::GENERIC_READ;
            use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_SHARE_READ};
            o.access_mode(GENERIC_READ | DELETE).share_mode(FILE_SHARE_READ);
        }
        #[cfg(not(windows))]
        o.read(true);
        let mut tries = 0;
        let file = loop {
            match o.open(path) {
                Ok(f) => break f,
                Err(e) if tries == 5 || e.kind() == std::io::ErrorKind::NotFound => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
            tries += 1;
        };
        Ok(Held {
            file,
            #[cfg(not(windows))]
            path: path.to_path_buf(),
        })
    }

    /// The held bytes are `size` long with SHA-256 `sha256`.
    pub fn matches(&mut self, size: u64, sha256: &str) -> bool {
        crate::update::file_matches(&mut self.file, size, sha256)
    }

    /// Give the held file the name `to`, which must not exist.
    #[cfg(windows)]
    fn rename_to(&self, to: &Path) -> std::io::Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{FileRenameInfo, SetFileInformationByHandle, FILE_RENAME_INFO};
        let name: Vec<u16> = std::path::absolute(to)?.as_os_str().encode_wide().collect();
        let at = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
        // Room for the name and its terminating zero, aligned for the struct.
        let len = (at + (name.len() + 1) * 2).max(std::mem::size_of::<FILE_RENAME_INFO>());
        let mut buf = vec![0u64; len.div_ceil(8)];
        // SAFETY: `buf` is zeroed (no replace, no root directory), large and aligned enough for the
        // struct and the name written behind its header; the handle is open for the whole call.
        let ok = unsafe {
            let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
            std::ptr::addr_of_mut!((*info).FileNameLength).write((name.len() * 2) as u32);
            std::ptr::copy_nonoverlapping(name.as_ptr(), buf.as_mut_ptr().cast::<u8>().add(at).cast::<u16>(), name.len());
            SetFileInformationByHandle(self.file.as_raw_handle() as _, FileRenameInfo, info.cast(), len as u32)
        };
        if ok == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    #[cfg(not(windows))]
    fn rename_to(&self, to: &Path) -> std::io::Result<()> {
        std::fs::rename(&self.path, to)
    }
}

/// `<exe>` becomes `<exe>.old` and the held `new` becomes `<exe>`; it is closed here. Windows lets a
/// running exe be renamed (the loader opens it with delete sharing). When the second rename fails the
/// first is undone, so a failure changes nothing.
pub fn swap_files(exe: &Path, new: Held) -> Result<(), String> {
    let old = old_path(exe);
    if old.exists() {
        std::fs::remove_file(&old).map_err(|e| format!("removing the earlier {}: {e}", old.display()))?;
    }
    rename_retry(exe, &old).map_err(|e| format!("renaming {} to {}: {e}", exe.display(), old.display()))?;
    if let Err(e) = new.rename_to(exe) {
        let undone = rename_retry(&old, exe);
        return Err(format!("renaming the new program to {}: {e} (undone: {})", exe.display(), undone.is_ok()));
    }
    Ok(())
}

/// Put things back after [`swap_files`] when a later step failed: `<exe>` to `new`, `<exe>.old` to `<exe>`.
pub fn undo_swap(exe: &Path, new: &Path) -> std::io::Result<()> {
    rename_retry(exe, new)?;
    rename_retry(&old_path(exe), exe)
}

/// Remove a file; true when it is gone afterwards.
fn remove(p: &Path) -> bool {
    match std::fs::remove_file(p) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

fn older_than(p: &Path, age: Duration) -> bool {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|d| d > age)
}

// ---------------------------------------------------------------- the state

/// The swap that started this process went well: phase `healthy` and the "updated" notice.
/// True when `sf` changed (write it). Only a process that was started by the watcher
/// (`--after-update`), or the new exe started by hand after the watcher died (its release number
/// is the swap's), may say so.
pub fn healthy_on(sf: &mut StateFile, own_seq: u64, start: Start) -> bool {
    let Some(sw) = sf.swap.as_mut() else { return false };
    if sw.phase != SwapPhase::Swapped || !(start == Start::AfterUpdate || (own_seq != 0 && own_seq == sw.seq)) {
        return false;
    }
    sw.phase = SwapPhase::Healthy;
    sf.updated = Some(Updated { from: sw.from_version.clone(), to: sw.to_version.clone(), notes: sw.notes.clone() });
    true
}

/// The start-up clean-up (§3 B "시작할 때 정리"): look at the files next to `exe` and the record in
/// `<app_dir>/update-state.json` and leave things as they should be. Called before the state is read for
/// use. Writes nothing when there is nothing to do.
pub fn reconcile(app_dir: &Path, exe: &Path, start: Start, own_seq: u64, _now: u64) {
    if exe.as_os_str().is_empty() {
        return;
    }
    let (part, old, bad) = (suffixed(exe, ".new.part"), old_path(exe), bad_path(exe));
    // Another copy of the program may be downloading just now (its start is checked later than this):
    // only a part nobody has written for ten minutes is a leftover.
    if older_than(&part, PART_STALE) {
        remove(&part);
    }
    let path = app_dir.join(STATE_FILE);
    let Some(mut sf) = StateFile::read(&path) else {
        stray(&[&old, &bad]);
        return;
    };
    let Some(sw) = sf.swap.clone() else {
        stray(&[&old, &bad]);
        return;
    };
    let mut changed = false;
    match sw.phase {
        // The new exe was well and this is a later start: the safety copies go.
        SwapPhase::Healthy => {
            let (a, b) = (remove(&old), remove(&bad));
            if a && b {
                sf.swap = None;
                changed = true;
            }
        }
        // The watcher put the old exe back: the failed one goes.
        SwapPhase::RolledBack => {
            if remove(&bad) {
                sf.swap = None;
                changed = true;
            }
        }
        // Still waiting for the "well": this is the watched start, or the watcher died. Only an old exe that
        // runs although the record says "swapped" shows that someone put it back (the failed file stays for the
        // person to look at; it is only a leftover to us).
        SwapPhase::Swapped => {
            if start != Start::AfterUpdate && own_seq != 0 && own_seq == sw.from_seq && own_seq != sw.seq {
                sf.core.mark_failed(sw.seq);
                sf.rolled_back = Some(RolledBack { version: sw.to_version.clone(), seq: sw.seq, reason: "restored".into() });
                remove(&bad);
                sf.swap = None;
                changed = true;
            }
        }
    }
    if changed {
        if let Err(e) = sf.save(&path) {
            eprintln!("update: writing {STATE_FILE}: {e}");
        }
    }
}

/// `.old` or `.bad` with no record: only an old one is removed.
fn stray(files: &[&Path]) {
    for f in files {
        if older_than(f, STRAY_STALE) {
            remove(f);
        }
    }
}

// ---------------------------------------------------------------- processes

#[cfg(windows)]
pub(crate) mod sys {
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};

    /// True when process `pid` is gone (or was not there), false when it still runs after `timeout`.
    pub fn wait_exit(pid: u32, timeout: Duration) -> bool {
        // SAFETY: plain Win32 calls; the handle is closed here.
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if h.is_null() {
                return true;
            }
            let r = WaitForSingleObject(h, timeout.as_millis().min(u32::MAX as u128 - 1) as u32);
            CloseHandle(h);
            r == WAIT_OBJECT_0
        }
    }

    pub fn terminate(pid: u32) {
        // SAFETY: as above.
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                TerminateProcess(h, 1);
                CloseHandle(h);
            }
        }
    }

    pub const DETACHED: u32 = 0x0000_0008 | 0x0000_0200; // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
}

#[cfg(not(windows))]
pub(crate) mod sys {
    use std::time::Duration;
    pub fn wait_exit(_pid: u32, _timeout: Duration) -> bool {
        true
    }
    pub fn terminate(_pid: u32) {}
}

/// A command that outlives this process: no console, no input, no output, its own process group.
pub(crate) fn detached(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(sys::DETACHED);
    }
    c
}

/// `<exe>.old --update-watch <pid> [--background]`: the program that guards the swap. `old` is the
/// previous exe's new name; the watcher is that very file, started again.
pub fn spawn_watcher(old: &Path, pid: u32, background: bool) -> std::io::Result<()> {
    let mut c = detached(old);
    c.arg("--update-watch").arg(pid.to_string());
    if background {
        c.arg("--background");
    }
    c.spawn().map(|_| ())
}

// ---------------------------------------------------------------- the watcher

struct Log(Option<std::fs::File>);

impl Log {
    fn open(app_dir: &Path) -> Log {
        Log(std::fs::File::create(app_dir.join(WATCH_LOG)).ok())
    }
    fn say(&mut self, msg: impl AsRef<str>) {
        if let Some(f) = self.0.as_mut() {
            let t = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let _ = writeln!(f, "{t} {}", msg.as_ref());
        }
    }
}

/// `gleanash.exe.old --update-watch <pid> [--background]` (the arguments after the program name).
/// Runs before anything else of the program: no window, no profile, no single-instance check.
/// Returns the process exit code: 0 the new exe was well (or there was nothing to watch), 1 it
/// was rolled back, 2 and up: could not even look.
pub fn watch_main(argv: &[String]) -> i32 {
    let Some(i) = argv.iter().position(|a| a == "--update-watch") else { return 64 };
    let Some(pid) = argv.get(i + 1).and_then(|p| p.parse::<u32>().ok()) else { return 64 };
    let background = argv.iter().any(|a| a == "--background");
    let Some(app_dir) = crate::dpapi::app_dir() else { return 2 };
    let _ = std::fs::create_dir_all(&app_dir);
    let mut log = Log::open(&app_dir);
    let Ok(me) = std::env::current_exe() else { return 2 };
    // This very file is `<exe>.old`.
    let Some(exe) = me.to_str().and_then(|s| s.strip_suffix(".old")).map(PathBuf::from) else {
        log.say(format!("not started as <exe>.old: {}", me.display()));
        return 64;
    };
    watch(&app_dir, &exe, pid, background, Duration::from_secs(watch_secs()), &mut log)
}

fn watch(app_dir: &Path, exe: &Path, pid: u32, background: bool, limit: Duration, log: &mut Log) -> i32 {
    let state_path = app_dir.join(STATE_FILE);
    log.say(format!("watching swap of {} (old process {pid}, limit {} s)", exe.display(), limit.as_secs()));
    if !sys::wait_exit(pid, OLD_EXIT_WAIT) {
        log.say("the old process did not end; ending it");
        sys::terminate(pid);
        sys::wait_exit(pid, Duration::from_secs(10));
    }
    let Some(sw) = StateFile::read(&state_path).and_then(|s| s.swap).filter(|s| s.phase == SwapPhase::Swapped) else {
        log.say("no swap waits in the state file; nothing to do");
        return 0;
    };
    let mut cmd = detached(exe);
    cmd.arg("--after-update");
    if background {
        cmd.arg("--background");
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            log.say(format!("starting the new exe failed: {e}"));
            return roll_back(app_dir, exe, None, &sw, "died", background, log);
        }
    };
    log.say(format!("new process {} started", child.id()));
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // It may have said it was well and ended afterwards (quit by the person): that is not ours.
                if well(&state_path, sw.seq) {
                    log.say(format!("the new process ended ({status}) after it was well"));
                    return 0;
                }
                log.say(format!("the new process ended before it was well ({status})"));
                return roll_back(app_dir, exe, None, &sw, "died", background, log);
            }
            Ok(None) => {}
            Err(e) => log.say(format!("waiting for the new process: {e}")),
        }
        if well(&state_path, sw.seq) {
            log.say(format!("the new process is well after {} ms", t0.elapsed().as_millis()));
            return 0;
        }
        if t0.elapsed() >= limit {
            log.say("no \"well\" in time");
            return roll_back(app_dir, exe, Some(&mut child), &sw, "timeout", background, log);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The record says phase `healthy` for this release, or says nothing about it any more (someone else took over).
fn well(state_path: &Path, seq: u64) -> bool {
    match StateFile::read(state_path) {
        Some(sf) => match sf.swap {
            Some(sw) => sw.seq != seq || sw.phase != SwapPhase::Swapped,
            None => true,
        },
        None => false,
    }
}

/// Put the previous exe back (§3 B step 6) and start it. The failure is written first: a watcher
/// that dies half way still leaves the next start knowing what happened.
fn roll_back(app_dir: &Path, exe: &Path, child: Option<&mut std::process::Child>, sw: &Swap, reason: &str, background: bool, log: &mut Log) -> i32 {
    if let Some(c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
    let state_path = app_dir.join(STATE_FILE);
    // A state file that cannot be read is not written over (its revocations): the exe goes back all the same.
    match StateFile::load(&state_path) {
        Ok(mut sf) => {
            sf.core.mark_failed(sw.seq);
            sf.rolled_back = Some(RolledBack { version: sw.to_version.clone(), seq: sw.seq, reason: reason.into() });
            if let Some(s) = sf.swap.as_mut() {
                s.phase = SwapPhase::RolledBack;
                s.reason = Some(reason.into());
            }
            if let Err(e) = sf.save(&state_path) {
                log.say(format!("writing the state file: {e}"));
            }
        }
        Err(e) => log.say(format!("reading the state file: {e}")),
    }
    let (old, bad) = (old_path(exe), bad_path(exe));
    if !remove(&bad) {
        log.say("an earlier .bad stays");
    }
    // The new exe may still be shutting down: the rename is tried again for a while.
    let renamed = rename_retry(exe, &bad).and_then(|_| rename_retry(&old, exe));
    match renamed {
        Ok(()) => log.say(format!("rolled back ({reason}): {} is the previous version again", exe.display())),
        Err(e) => {
            log.say(format!("rolling back failed: {e}"));
            return 3;
        }
    }
    let mut cmd = detached(exe);
    if background {
        cmd.arg("--background");
    }
    match cmd.spawn() {
        Ok(c) => log.say(format!("previous version started (process {})", c.id())),
        Err(e) => log.say(format!("starting the previous version failed: {e}")),
    }
    1
}

#[cfg(test)]
#[path = "update_swap_tests.rs"]
mod tests;
