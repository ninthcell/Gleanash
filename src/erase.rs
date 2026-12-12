//! "Erase Gleanash from this PC": what the app leaves on a PC and how it
//! is taken away.
//!
//! What a running program cannot delete is its own exe, the window's profile (WebView2 keeps it open) and the
//! settings it writes again on its way out. So the work is split in two:
//!
//! 1. The running program (`Control::erase`) closes the library, deletes the library folder when the person
//!    asked, the remembered library keys and the decrypted originals in the temp folder, then starts the
//!    helper and ends.
//! 2. The helper (`--erase <pid>`, [`helper_main`]) runs from a copy of the exe in the temp folder, so the real
//!    exe is free to be deleted. It waits for the program to end, deletes the app data folder, the window profile
//!    and (when asked) the exe with the files the update puts next to it, and last its own copy. What it could not
//!    delete is written to `%TEMP%\gleanash-erase.log`.
//!
//! The helper recomputes the folders from the environment (`GLEANASH_APPDATA` in tests); only the exe path comes
//! on the command line, and only a file that looks like this program's exe is deleted.
//!
//! **macOS has no helper** (the App Store forbids code outside the bundle, and an open file
//! can be unlinked there). `Control::erase` does the same first part (plus the Keychain items and the plain copies); the
//! program does not end at once: the page shows its end screen, and when the program ends the shell deletes the app data
//! folder ([`Plan`] with only `app_dir`, `Shell::finish_erase`) after the library's clean close and the window's data.
//! The app itself is for the person to move to the Trash.
//!
//! Not touched: copies the person made (backups, exports), what Windows keeps by itself (recent files, thumbnail
//! cache, SmartScreen), the shared WebView2 runtime.

#[cfg(not(target_os = "macos"))]
use crate::update_swap::{detached, sys};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `--erase <pid>`: the helper's argument (docs/DESKTOP_IPC.md "Erase").
pub const ARG: &str = "--erase";
/// `--erase-exe <path>`: also delete this exe and its update files.
pub const EXE_ARG: &str = "--erase-exe";
/// What the helper could not delete, in the temp folder (written only when something is left).
pub const LOG: &str = "gleanash-erase.log";
/// The helper's own folder under the temp folder is `gleanash-erase-<pid>`.
#[cfg(not(target_os = "macos"))]
const HELPER_DIR: &str = "gleanash-erase-";
/// The helper waits this long for the program to end; after that it is ended.
#[cfg(not(target_os = "macos"))]
const EXIT_WAIT: Duration = Duration::from_secs(90);
/// A delete is tried again for a while: a virus scanner or a closing process may hold a file for a moment.
const TRIES: u32 = 12;
const PAUSE: Duration = Duration::from_millis(250);

/// What is deleted after the program has ended (the helper's part).
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// `%APPDATA%\Gleanash` (or `GLEANASH_APPDATA`): settings, keys, device markers, sync state, update records.
    pub app_dir: PathBuf,
    /// `%LOCALAPPDATA%\Gleanash`: the window's profile. None in a test profile, where it lives inside `app_dir`.
    pub local_dir: Option<PathBuf>,
    /// The decrypted originals and other work copies in the temp folder.
    pub temp_dirs: Vec<PathBuf>,
    /// The exe and the files next to it, when the person asked.
    pub exe_files: Vec<PathBuf>,
}

impl Plan {
    /// The folders of this process's environment; `exe` only when the exe is to go too.
    pub fn current(exe: Option<&Path>) -> Option<Plan> {
        Some(Plan { app_dir: crate::dpapi::app_dir()?, local_dir: local_dir(), temp_dirs: temp_dirs(), exe_files: exe.map(exe_files).unwrap_or_default() })
    }
}

/// `%LOCALAPPDATA%\Gleanash`, which holds only the window's profile (`desktop-tauri/src/app.rs` `webview_data_dir`).
/// None when the profile is separate (`GLEANASH_APPDATA`): it is inside the app data folder then.
pub fn local_dir() -> Option<PathBuf> {
    if std::env::var_os("GLEANASH_APPDATA").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(|d| PathBuf::from(d).join("Gleanash"))
}

/// The folders in the temp folder that may hold a decrypted original or an archive's work copy: the earlier
/// versions' `gleanash-open` and `gleanash-copy`, the archive's `gleanash-archive`, and the plain-copy root
/// `gleanash-plain`. The last one holds every instance's copies, so a test profile
/// (`GLEANASH_APPDATA`) leaves it alone: it may share the temp folder with a real run.
pub fn temp_dirs() -> Vec<PathBuf> {
    let t = crate::plaincopies::temp_base();
    let isolated = local_dir().is_none();
    ["gleanash-open", "gleanash-copy", "gleanash-archive", "gleanash-plain"].iter().filter(|n| !(isolated && **n == "gleanash-plain")).map(|n| t.join(n)).collect()
}

/// The exe and what the update puts next to it (`update_swap`).
pub fn exe_files(exe: &Path) -> Vec<PathBuf> {
    let mut v = vec![exe.to_path_buf()];
    for s in [".new", ".new.part", ".old", ".bad"] {
        v.push(crate::update::suffixed(exe, s));
    }
    v
}

/// The running program's exe under its own name (a program just swapped in may run as `<exe>.old`).
/// None on macOS: the app bundle is for the person to move to the Trash (the Mac erase has no "delete the program too").
pub fn own_exe() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let name = exe.to_string_lossy().to_string();
    Some([".old", ".bad", ".new"].iter().find_map(|s| name.strip_suffix(s)).map(PathBuf::from).unwrap_or(exe))
}

/// A file or folder deleted, tried again for a while. A path that is not there is fine.
pub fn remove_path(p: &Path) -> Result<(), String> {
    let mut last = String::new();
    for i in 0..TRIES {
        let r = match std::fs::symlink_metadata(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => Err(e),
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
            Ok(_) => std::fs::remove_file(p),
        };
        match r {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        if i + 1 < TRIES {
            std::thread::sleep(PAUSE);
        }
    }
    Err(last)
}

/// Delete everything of `plan` and say what is left: `"<path>: <why>"` per path that stays.
pub fn run(plan: &Plan) -> Vec<String> {
    let mut left = Vec::new();
    let mut all: Vec<&Path> = vec![plan.app_dir.as_path()];
    all.extend(plan.local_dir.as_deref());
    all.extend(plan.temp_dirs.iter().map(|p| p.as_path()));
    all.extend(plan.exe_files.iter().map(|p| p.as_path()));
    for p in all {
        if let Err(e) = remove_path(p) {
            left.push(format!("{}: {e}", p.display()));
        }
    }
    left
}

/// Is this a path of an exe of this program (the only kind of file `--erase-exe` deletes)?
#[cfg(not(target_os = "macos"))]
fn looks_like_exe(p: &Path) -> bool {
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.ends_with(".exe") && name.contains("gleanash") && p.is_absolute()
}

/// Start the helper: this exe copied into the temp folder, run with `--erase <pid>`, outliving this process.
/// `exe` also deletes that exe and its update files.
#[cfg(not(target_os = "macos"))]
pub fn spawn_helper(exe: Option<&Path>) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("{HELPER_DIR}{pid}"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let copy = dir.join("gleanash-erase.exe");
    std::fs::copy(&me, &copy).map_err(|e| format!("copying the program to {}: {e}", copy.display()))?;
    let mut c = detached(&copy);
    c.arg(ARG).arg(pid.to_string());
    if let Some(e) = exe {
        c.arg(EXE_ARG).arg(e);
    }
    c.spawn().map(|_| ()).map_err(|e| format!("starting the helper: {e}"))
}

/// `gleanash-erase.exe --erase <pid> [--erase-exe <path>]`. Runs before anything else of the program: no window,
/// no profile, no single-instance check. Exit code: 0 everything is gone, 1 something is left (see [`LOG`]), 64 bad arguments.
#[cfg(not(target_os = "macos"))]
pub fn helper_main(argv: &[String]) -> i32 {
    let Some(i) = argv.iter().position(|a| a == ARG) else { return 64 };
    let Some(pid) = argv.get(i + 1).and_then(|p| p.parse::<u32>().ok()) else { return 64 };
    let exe = argv.iter().position(|a| a == EXE_ARG).and_then(|j| argv.get(j + 1)).map(PathBuf::from);
    if exe.as_deref().is_some_and(|e| !looks_like_exe(e)) {
        return 64;
    }
    if !sys::wait_exit(pid, EXIT_WAIT) {
        sys::terminate(pid);
        sys::wait_exit(pid, Duration::from_secs(10));
    }
    let Some(plan) = Plan::current(exe.as_deref()) else { return 2 };
    let left = run(&plan);
    if !left.is_empty() {
        let _ = std::fs::write(std::env::temp_dir().join(LOG), left.join("\n") + "\n");
    }
    remove_self_soon();
    if left.is_empty() {
        0
    } else {
        1
    }
}

/// The helper's own folder cannot go while the helper runs: a command that waits a moment does it.
#[cfg(not(target_os = "macos"))]
fn remove_self_soon() {
    let Ok(me) = std::env::current_exe() else { return };
    let Some(dir) = me.parent() else { return };
    if !dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with(HELPER_DIR)) {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `raw_arg`: the quotes are cmd's own (Rust would escape them as for a program's argument list).
        let _ = std::process::Command::new("cmd")
            .raw_arg(format!("/D /C \"ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"\"", dir.display()))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn();
    }
}

/// Size and file count of a folder, counting at most `budget` entries (a library can hold many files); `complete`
/// is false when the budget ended the count.
pub fn dir_size(dir: &Path, budget: usize) -> (u64, bool) {
    let mut bytes = 0u64;
    let mut seen = 0usize;
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > budget {
                return (bytes, false);
            }
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                todo.push(e.path());
            } else {
                bytes += m.len();
            }
        }
    }
    (bytes, true)
}

#[cfg(test)]
#[path = "erase_tests.rs"]
mod tests;
