//! The Mac's single instance (src/instance.rs): a second start hands its arguments to the first and ends, `--quit`
//! ends the first, a socket file left behind does not stop a first start, a held lock without an answer is `Busy`.
//! The two-process tests run this test binary again as the "app" (`child`, role in the environment): no window, no profile.

#![cfg(target_os = "macos")]

use glshell::instance::{gate_in, socket_path, Gate};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    // Short: a socket path must fit 104 bytes.
    let d = PathBuf::from("/tmp").join(format!("gl-si-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Not a test of its own: the body of the child processes (`GL_SI_APP` names the profile folder).
#[test]
fn child() {
    let Some(app) = std::env::var_os("GL_SI_APP") else { return };
    let app = PathBuf::from(app);
    let sock = PathBuf::from(std::env::var_os("GL_SI_SOCK").unwrap());
    let argv: Vec<String> = std::env::var("GL_SI_ARGS").unwrap_or_default().split_whitespace().map(String::from).collect();
    match gate_in(&app, &sock, &argv) {
        Gate::Forwarded => {
            println!("GATE forwarded");
            std::process::exit(0);
        }
        Gate::Busy(m) => {
            println!("GATE busy {m}");
            std::process::exit(75);
        }
        Gate::First(mut f) => {
            println!("GATE first");
            let got = app.join("got.txt");
            f.listener.take().expect("listener").serve(move |argv| {
                use std::io::Write;
                let mut o = std::fs::OpenOptions::new().create(true).append(true).open(&got).unwrap();
                writeln!(o, "{}", argv.join(" ")).unwrap();
                if argv.iter().any(|a| a == "--quit") {
                    std::process::exit(0);
                }
            });
            std::thread::sleep(Duration::from_secs(120));
            std::process::exit(9);
        }
    }
}

fn spawn(app: &Path, sock: &Path, args: &str) -> (Child, BufReader<std::process::ChildStdout>) {
    let mut c = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env("GL_SI_APP", app)
        .env("GL_SI_SOCK", sock)
        .env("GL_SI_ARGS", args)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = BufReader::new(c.stdout.take().unwrap());
    (c, out)
}

/// The child's `GATE <what>` line.
fn gate_line(out: &mut BufReader<std::process::ChildStdout>) -> String {
    loop {
        let mut l = String::new();
        assert!(out.read_line(&mut l).unwrap() > 0, "child ended without a GATE line");
        // (libtest prints "test child ... " in front of it)
        if let Some(i) = l.find("GATE ") {
            return l[i + 5..].trim().to_string();
        }
    }
}

fn wait_exit(c: &mut Child, within: Duration) -> Option<i32> {
    let t = Instant::now();
    while t.elapsed() < within {
        if let Some(s) = c.try_wait().unwrap() {
            return s.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

#[test]
fn second_start_hands_over_and_ends_and_quit_ends_the_first() {
    let d = tmp("two");
    let (app, sock) = (d.join("app"), d.join("s"));
    std::fs::create_dir_all(&sock).unwrap();
    let (mut first, mut fo) = spawn(&app, &sock, "");
    assert_eq!(gate_line(&mut fo), "first");

    let t = Instant::now();
    let (mut second, mut so) = spawn(&app, &sock, "--background --library x");
    assert_eq!(gate_line(&mut so), "forwarded");
    assert_eq!(wait_exit(&mut second, Duration::from_secs(5)), Some(0), "the second start ends with success");
    assert!(t.elapsed() < Duration::from_secs(5), "and at once");
    let got = std::fs::read_to_string(app.join("got.txt")).unwrap();
    assert_eq!(got.trim(), "--background --library x", "the first got the arguments");
    assert!(first.try_wait().unwrap().is_none(), "a plain hand-over leaves the first running");

    let (mut quit, mut qo) = spawn(&app, &sock, "--quit");
    assert_eq!(gate_line(&mut qo), "forwarded");
    assert_eq!(wait_exit(&mut quit, Duration::from_secs(5)), Some(0));
    assert_eq!(wait_exit(&mut first, Duration::from_secs(5)), Some(0), "--quit ended the first");
    assert!(std::fs::read_to_string(app.join("got.txt")).unwrap().contains("--quit"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_socket_file_left_behind_does_not_stop_a_first_start() {
    let d = tmp("stale");
    let (app, sock) = (d.join("app"), d.join("s"));
    std::fs::create_dir_all(&sock).unwrap();
    std::fs::create_dir_all(&app).unwrap();
    let path = socket_path(&app, &sock);
    // A dead first instance: a real socket file nobody listens on ...
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    assert!(path.exists());
    // (not asserted: connect is refused, unless another test's fork() holds the old fd for a moment)
    // ... and, after a kill -9, the lock is free again.
    let (mut a, mut ao) = spawn(&app, &sock, "");
    assert_eq!(gate_line(&mut ao), "first", "the stale socket was replaced");
    let (mut b, mut bo) = spawn(&app, &sock, "--background");
    assert_eq!(gate_line(&mut bo), "forwarded", "and answers");
    assert_eq!(wait_exit(&mut b, Duration::from_secs(5)), Some(0));
    a.kill().unwrap();
    let _ = a.wait();
    assert!(path.exists(), "a killed first instance leaves its socket file");
    let (mut c, mut co) = spawn(&app, &sock, "");
    assert_eq!(gate_line(&mut co), "first", "the lock died with the process");
    c.kill().unwrap();
    let _ = c.wait();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_held_lock_without_an_answer_is_busy_and_a_long_path_still_works() {
    let d = tmp("busy");
    let (app, sock) = (d.join("app"), d.join("s"));
    std::fs::create_dir_all(&sock).unwrap();
    // Someone holds the lock, nobody listens: the store must not be opened twice.
    std::fs::create_dir_all(&app).unwrap();
    let held = std::fs::File::options().create(true).truncate(false).read(true).write(true).open(app.join("instance.lock")).unwrap();
    held.try_lock().unwrap();
    let t = Instant::now();
    let Gate::Busy(m) = gate_in(&app, &sock, &["x".into()]) else { panic!("expected Busy") };
    assert!(t.elapsed() >= Duration::from_secs(2) && t.elapsed() < Duration::from_secs(8), "waits for the first: {:?}", t.elapsed());
    assert!(m.contains("already running"), "{m}");
    drop(held);

    // A socket folder too long for `sun_path` (104 bytes): bound through a relative name, the working folder comes back.
    let mut long = d.join("long");
    while long.as_os_str().len() < 130 {
        long = long.join("a-long-folder-name-0123456789");
    }
    std::fs::create_dir_all(&long).unwrap();
    let before = std::env::current_dir().unwrap();
    let app2 = d.join("app2");
    let Gate::First(mut f) = gate_in(&app2, &long, &[]) else { panic!("expected First") };
    assert_eq!(std::env::current_dir().unwrap(), before);
    let (tx, rx) = std::sync::mpsc::channel();
    f.listener.take().expect("bound through a relative name").serve(move |a| tx.send(a).unwrap());
    let Gate::Forwarded = gate_in(&app2, &long, &["--quit".into(), "y".into()]) else { panic!("expected Forwarded") };
    assert_eq!(std::env::current_dir().unwrap(), before);
    assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), vec!["--quit".to_string(), "y".to_string()]);
    let _ = std::fs::remove_dir_all(&d);
}
