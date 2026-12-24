//! Running out of disk space.
//!
//! - [`is_full`]: does an error mean "no space" (disk full, quota)?
//! - [`free_bytes`]: free space of the drive holding a path (Windows, macOS, iOS).
//! - A virtual disk for tests ([`limit`]): every write the store makes goes
//!   through [`Charged`] / [`write_all`], which consult a registry of byte
//!   budgets by folder. A write that does not fit writes what fits, then
//!   fails with `StorageFull`, as a full NTFS volume does. `fail_fsync`
//!   makes fsyncs under a folder fail the same way (delayed allocation on
//!   some file systems). Removing a file does not give space back: tests
//!   call [`limit`] again ("the user freed space").
//!
//! The registry is empty outside tests; the check is then one atomic load.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The error a write gets when it does not fit.
pub fn full_error(what: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::StorageFull, format!("no space left on the drive ({what})"))
}

/// Disk full or quota exceeded (Windows ERROR_DISK_FULL 112,
/// ERROR_HANDLE_DISK_FULL 39; POSIX ENOSPC 28, EDQUOT 122 on Linux / 69 on
/// macOS, mapped by std to `StorageFull` / `QuotaExceeded`).
pub fn is_full(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    if matches!(e.kind(), StorageFull | QuotaExceeded | FileTooLarge) {
        return true;
    }
    match e.raw_os_error() {
        Some(112) | Some(39) if cfg!(windows) => true,
        Some(28) if cfg!(unix) => true,
        _ => false,
    }
}

/// Free bytes on the drive holding `p` (for the user's message), if known.
pub fn free_bytes(p: &Path) -> Option<u64> {
    if let Some(left) = virtual_left(p) {
        return Some(left);
    }
    os_free(p)
}

#[cfg(windows)]
fn os_free(p: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    // The nearest existing folder (the library may not exist yet).
    let mut q = p.to_path_buf();
    while !q.exists() {
        q = q.parent()?.to_path_buf();
    }
    let w: Vec<u16> = q.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: a NUL-terminated wide string and three out-pointers to u64.
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then_some(avail)
}

/// macOS and iOS: `statvfs` of the nearest existing folder; `f_bavail` (what a normal user may still use) times
/// the fragment size. iOS says first what it would make room for.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn os_free(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let mut q = p.to_path_buf();
    while !q.exists() {
        q = q.parent()?.to_path_buf();
    }
    #[cfg(target_os = "ios")]
    if let Some(n) = room_for_the_person(&q) {
        return Some(n);
    }
    let c = std::ffi::CString::new(q.as_os_str().as_bytes()).ok()?;
    // SAFETY: a NUL-terminated path and an out-struct that `statvfs` fills when it returns 0.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
}

/// iOS lets go of other apps' caches when the person wants something stored; this is what there is then, about what Settings
/// shows. (`statvfs` counts only what is free already: on a phone that fills itself with cached photos, next to nothing.)
#[cfg(target_os = "ios")]
fn room_for_the_person(dir: &Path) -> Option<u64> {
    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFURLVolumeAvailableCapacityForImportantUsageKey: *const c_void;
        fn CFURLCreateFromFileSystemRepresentation(allocator: *const c_void, path: *const u8, len: isize, directory: u8) -> *const c_void;
        fn CFURLCopyResourcePropertyForKey(url: *const c_void, key: *const c_void, value: *mut *const c_void, error: *mut *const c_void) -> u8;
        fn CFNumberGetValue(number: *const c_void, kind: isize, value: *mut c_void) -> u8;
        fn CFRelease(object: *const c_void);
    }
    /// `kCFNumberSInt64Type`
    const I64: isize = 4;
    let path = dir.as_os_str().as_bytes();
    let (mut number, mut n) = (std::ptr::null(), 0i64);
    // SAFETY: the path outlives the call that copies it; what the "Create" and "Copy" calls give is released once, and the
    // number is written into an i64, as its type says.
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(std::ptr::null(), path.as_ptr(), path.len() as isize, 1);
        if url.is_null() {
            return None;
        }
        let ok = CFURLCopyResourcePropertyForKey(url, kCFURLVolumeAvailableCapacityForImportantUsageKey, &mut number, std::ptr::null_mut());
        CFRelease(url);
        if ok == 0 || number.is_null() {
            return None;
        }
        CFNumberGetValue(number, I64, (&mut n as *mut i64).cast());
        CFRelease(number);
    }
    u64::try_from(n).ok().filter(|&n| n > 0)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
fn os_free(_p: &Path) -> Option<u64> {
    None
}

/// The drive (Windows: `C:`) or the folder a path is on, for messages.
pub fn drive_of(p: &Path) -> String {
    let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    if cfg!(windows) && s.len() >= 2 && s.as_bytes()[1] == b':' {
        return s[..2].to_uppercase();
    }
    s
}

// ---------------------------------------------------------------- the virtual disk (tests)

struct Budget {
    dir: PathBuf,
    left: u64,
    fail_fsync: bool,
}

static ANY: AtomicBool = AtomicBool::new(false);
static BUDGETS: Mutex<Vec<Budget>> = Mutex::new(Vec::new());

fn norm(p: &Path) -> PathBuf {
    // Paths are compared as given: tests pass the same form they open with.
    PathBuf::from(p.to_string_lossy().replace('\\', "/").to_lowercase())
}

/// Tests: from now on, at most `bytes` more may be written under `dir`
/// (any depth). `u64::MAX` lifts the limit.
pub fn limit(dir: &Path, bytes: u64) {
    let mut b = BUDGETS.lock().unwrap_or_else(|e| e.into_inner());
    let d = norm(dir);
    b.retain(|x| x.dir != d);
    if bytes != u64::MAX {
        b.push(Budget { dir: d, left: bytes, fail_fsync: false });
    }
    ANY.store(!b.is_empty(), Ordering::SeqCst);
}

/// Tests: make fsyncs under `dir` fail with `StorageFull` (needs a
/// [`limit`] on `dir`; lifted with it).
pub fn fail_fsync(dir: &Path, on: bool) {
    let mut b = BUDGETS.lock().unwrap_or_else(|e| e.into_inner());
    let d = norm(dir);
    if let Some(x) = b.iter_mut().find(|x| x.dir == d) {
        x.fail_fsync = on;
    }
}

fn find<'a>(b: &'a mut [Budget], p: &Path) -> Option<&'a mut Budget> {
    let n = norm(p);
    b.iter_mut().find(|x| n.starts_with(&x.dir))
}

fn virtual_left(p: &Path) -> Option<u64> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let mut b = BUDGETS.lock().unwrap_or_else(|e| e.into_inner());
    find(&mut b, p).map(|x| x.left)
}

/// How many of `want` bytes may be written to `p` now (consumed).
pub(crate) fn charge(p: &Path, want: usize) -> usize {
    if !ANY.load(Ordering::Relaxed) {
        return want;
    }
    let mut b = BUDGETS.lock().unwrap_or_else(|e| e.into_inner());
    match find(&mut b, p) {
        None => want,
        Some(x) => {
            let n = (want as u64).min(x.left);
            x.left -= n;
            n as usize
        }
    }
}

/// Fails if fsyncs under `p` are set to fail.
pub(crate) fn check_fsync(p: &Path) -> std::io::Result<()> {
    if !ANY.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut b = BUDGETS.lock().unwrap_or_else(|e| e.into_inner());
    match find(&mut b, p) {
        Some(x) if x.fail_fsync => Err(full_error("fsync")),
        _ => Ok(()),
    }
}

/// `f.write_all(bytes)` to the file at `p`, under the budget: what does not
/// fit is not written and the call fails with `StorageFull`.
pub(crate) fn write_all(f: &mut File, p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let n = charge(p, bytes.len());
    f.write_all(&bytes[..n])?;
    if n < bytes.len() {
        return Err(full_error(&p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()));
    }
    Ok(())
}

/// A file writer under the budget (for `io::copy`, `BufWriter`).
pub(crate) struct Charged<'a, W: Write> {
    pub w: W,
    pub path: &'a Path,
}

impl<W: Write> Write for Charged<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = charge(self.path, buf.len());
        if n == 0 && !buf.is_empty() {
            return Err(full_error("write"));
        }
        self.w.write(&buf[..n])
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.w.flush()
    }
}
