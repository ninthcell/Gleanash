//! One running copy per profile on the Mac, and how a second start hands its arguments over.
//!
//! `tauri-plugin-single-instance` binds `/tmp/<id>_si.sock`; the App Sandbox refuses that (`EPERM`), the plugin then lets
//! the copy run, and two processes open the same container store (measured in the sandbox). So on the
//! Mac the app does it itself, in two parts:
//! - **Who is first: `flock` on `<app data>/instance.lock`.** The kernel drops the lock when the process dies, however it
//!   dies, so there is no pid file to go stale. The app data folder is the container's inside the sandbox and the
//!   profile's (`GLEANASH_APPDATA`) in tests, so one lock is one library store.
//! - **How a second start talks to the first: a short Unix socket in `std::env::temp_dir()`** (inside the sandbox the
//!   container's `tmp/`, the one place a sandboxed app may bind; RESULTS row 17). The second start connects, sends its
//!   arguments as one JSON line, waits for the `ok` byte (or 3 s) and ends. A socket file left by a dead first instance is
//!   harmless: the one who holds the lock deletes it before it binds.
//!
//! A start that finds the lock held but cannot reach the first instance (no socket after 3 s) does **not** run on: the
//! store must not be opened twice. [`Gate::Busy`] says so and the caller exits.
//!
//! The socket path must fit `sun_path` (104 bytes on the Mac). The name is short (`gl-<8 hex>.sock`); a folder so long
//! that it still does not fit is bound by `chdir` into it and a relative name (done at start before the app has threads,
//! and the old directory is restored at once).
//!
//! **The only entry is [`gate`]**, called from `main` before the profile is touched. The `--mcp` start is a start that must
//! *not* be single (an agent starts it next to the running app): it skips the call there, nothing in here needs to know.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Largest `sun_path` on macOS (including the closing NUL).
const SUN_PATH_MAX: usize = 104;
/// How long a second start waits for the first one to answer (also while the first is between its lock and its `bind`).
const CONNECT_WAIT: Duration = Duration::from_secs(3);
/// The first instance checks that its socket file still exists this often (macOS clears old files from `tmp/`).
const KEEP_EVERY: Duration = Duration::from_secs(300);
/// A request larger than this is not ours.
const MAX_REQUEST: u64 = 256 * 1024;

/// What `gate` found.
pub enum Gate {
    /// This start is the first one. Keep the value for the whole run (it holds the lock); hand [`Listener`] to
    /// [`Listener::serve`] once there is something to call.
    First(First),
    /// A first instance exists and got our arguments. End the process with success.
    Forwarded,
    /// A first instance holds the lock but did not answer. End the process with a failure (message inside).
    Busy(String),
}

pub struct First {
    _lock: Option<File>,
    pub listener: Option<Listener>,
}

pub struct Listener {
    sock: UnixListener,
    path: PathBuf,
}

/// The one place that decides "first or second". `app_dir` is the profile folder, `argv` the arguments without the program.
pub fn gate(app_dir: &Path, argv: &[String]) -> Gate {
    gate_in(app_dir, &std::env::temp_dir(), argv)
}

/// [`gate`] with the socket folder given (tests use their own).
pub fn gate_in(app_dir: &Path, sock_dir: &Path, argv: &[String]) -> Gate {
    let _ = std::fs::create_dir_all(app_dir);
    let sock_path = socket_path(app_dir, sock_dir);
    let lock = match File::options().create(true).truncate(false).read(true).write(true).open(app_dir.join("instance.lock")) {
        Ok(f) => f,
        // Cannot even make the lock file: no way to tell, so keep today's behaviour of running (the plugin did too).
        Err(e) => {
            eprintln!("gleanash: single instance lock: {e}");
            return Gate::First(First { _lock: None, listener: None });
        }
    };
    match lock.try_lock() {
        Ok(()) => {
            // Ours. Whatever file is at the socket path is a dead one's.
            let listener = match Listener::bind(&sock_path) {
                Ok(l) => Some(l),
                Err(e) => {
                    eprintln!("gleanash: single instance socket {}: {e}", sock_path.display());
                    None
                }
            };
            Gate::First(First { _lock: Some(lock), listener })
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let start = Instant::now();
            let mut last;
            loop {
                match send(&sock_path, argv) {
                    Ok(()) => return Gate::Forwarded,
                    Err(e) => last = e.to_string(),
                }
                if start.elapsed() >= CONNECT_WAIT {
                    return Gate::Busy(format!("Gleanash is already running but did not answer ({last})"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        Err(std::fs::TryLockError::Error(e)) => {
            eprintln!("gleanash: single instance lock: {e}");
            Gate::First(First { _lock: Some(lock), listener: None })
        }
    }
}

/// `<sock_dir>/gl-<hash of the profile folder>.sock`: one socket per profile, as short as it can be.
pub fn socket_path(app_dir: &Path, sock_dir: &Path) -> PathBuf {
    let p = std::fs::canonicalize(app_dir).unwrap_or_else(|_| app_dir.to_path_buf());
    let mut h: u64 = 1469598103934665603;
    for b in p.to_string_lossy().bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    sock_dir.join(format!("gl-{:08x}.sock", h >> 32))
}

fn too_long(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().len() + 1 > SUN_PATH_MAX
}

/// Runs `f` with the working directory set to `dir` (for a relative `sun_path`). Only before the app has other threads
/// (or on the rare rebind of a very long path): the working directory is the whole process's.
fn in_dir<T>(dir: &Path, f: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
    let back = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    std::env::set_current_dir(dir)?;
    let r = f();
    let _ = std::env::set_current_dir(back);
    r
}

fn bind_at(path: &Path) -> std::io::Result<UnixListener> {
    if !too_long(path) {
        return UnixListener::bind(path);
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Err(std::io::Error::other("socket path too long")) };
    in_dir(dir, || UnixListener::bind(name))
}

fn connect_at(path: &Path) -> std::io::Result<UnixStream> {
    if !too_long(path) {
        return UnixStream::connect(path);
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Err(std::io::Error::other("socket path too long")) };
    in_dir(dir, || UnixStream::connect(name))
}

/// The second start's side: send `argv`, wait for the answer, done.
pub fn send(path: &Path, argv: &[String]) -> std::io::Result<()> {
    let mut s = connect_at(path)?;
    s.set_write_timeout(Some(CONNECT_WAIT))?;
    s.set_read_timeout(Some(CONNECT_WAIT))?;
    let mut line = serde_json::to_vec(&serde_json::json!({ "argv": argv })).map_err(std::io::Error::other)?;
    line.push(b'\n');
    s.write_all(&line)?;
    let mut ack = [0u8; 2];
    s.read_exact(&mut ack)?;
    if &ack != b"ok" {
        return Err(std::io::Error::other("unexpected answer"));
    }
    Ok(())
}

impl Listener {
    fn bind(path: &Path) -> std::io::Result<Listener> {
        let _ = std::fs::remove_file(path);
        let sock = bind_at(path)?;
        Ok(Listener { sock, path: path.to_path_buf() })
    }

    /// Answers second starts on a thread of its own, one `handle(argv)` per start, for the rest of the run.
    pub fn serve(self, handle: impl Fn(Vec<String>) + Send + 'static) {
        std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || self.run(handle))
            .expect("single-instance thread");
    }

    fn run(mut self, handle: impl Fn(Vec<String>)) {
        loop {
            // Wait for a connection, but wake now and then to see that the socket file is still there.
            let mut p = libc::pollfd { fd: self.sock.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let n = unsafe { libc::poll(&mut p, 1, KEEP_EVERY.as_millis() as libc::c_int) };
            if n == 0 || (n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted) {
                if std::fs::symlink_metadata(&self.path).is_err() {
                    if let Ok(l) = Listener::bind(&self.path) {
                        self.sock = l.sock;
                    }
                }
                continue;
            }
            if n < 0 {
                return;
            }
            let Ok((mut c, _)) = self.sock.accept() else { continue };
            if let Some(argv) = read_request(&mut c) {
                // Answer first: the second start ends as soon as it is handed over, whatever `handle` takes.
                let _ = c.write_all(b"ok");
                drop(c);
                handle(argv);
            }
        }
    }
}

fn read_request(c: &mut UnixStream) -> Option<Vec<String>> {
    let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    // One line; `take` keeps a stray client from filling memory.
    BufReader::new(c.take(MAX_REQUEST)).read_until(b'\n', &mut buf).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&buf).ok()?;
    v["argv"].as_array()?.iter().map(|a| a.as_str().map(String::from)).collect()
}
