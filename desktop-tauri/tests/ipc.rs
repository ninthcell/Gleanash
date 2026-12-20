//! The shell's IPC and protocol without a window: Tauri's mock runtime for
//! the commands and events, the protocol handler and its pool called
//! directly. A real library in a temp folder (no sync, no DPAPI, a separate
//! profile: the person's settings and Run entries are never touched).

use glshell::proto::{self, Pool};
use glshell::{app, Args, Shell};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::http::{header, Method, Request, StatusCode};
use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponseBody};
use tauri::test::{get_ipc_response, mock_context, noop_assets, MockRuntime, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use tauri::{Listener, WebviewWindow, WebviewWindowBuilder};

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        // Any separate profile keeps Windows' startup list out of reach.
        std::env::set_var("GLEANASH_APPDATA", std::env::temp_dir().join("gl-shell-tests-profile"));
        let d = std::env::temp_dir().join("gl-shell-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(d.join("app")).unwrap();
        Tmp(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        for _ in 0..30 {
            let _ = std::fs::remove_dir_all(&self.0);
            if !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn png(r: u8, w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([r, (x * 3) as u8, (y * 5) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn invoke(w: &WebviewWindow<MockRuntime>, cmd: &str, body: InvokeBody) -> Result<InvokeResponseBody, Value> {
    get_ipc_response(
        w,
        InvokeRequest {
            cmd: cmd.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: proto::APP_ORIGIN.parse().unwrap(),
            body,
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
}

/// `invoke("gl", bytes)` as the page does: raw envelope in, raw answer out.
fn gl(w: &WebviewWindow<MockRuntime>, env: Value, seen: &mut Vec<String>) -> Value {
    let r = invoke(w, "gl", InvokeBody::Raw(serde_json::to_vec(&env).unwrap())).expect("gl");
    let InvokeResponseBody::Raw(b) = r else { panic!("gl answers raw bytes") };
    let s = String::from_utf8(b).unwrap();
    seen.push(s.clone());
    serde_json::from_str(&s).unwrap()
}

fn ok(w: &WebviewWindow<MockRuntime>, env: Value, seen: &mut Vec<String>) -> Value {
    let what = env.to_string();
    let a = gl(w, env, seen);
    assert_eq!(a["ok"], true, "{what} → {a}");
    a["result"].clone()
}

fn wait(rx: &Receiver<String>, secs: u64, seen: &mut Vec<String>, f: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let s = rx.recv_timeout(end.saturating_duration_since(Instant::now())).expect("event in time");
        seen.push(s.clone());
        let v: Value = serde_json::from_str(&s).unwrap();
        if f(&v) {
            return v;
        }
    }
}

fn get(shell: &Shell, path: &str, range: Option<&str>, method: Method) -> tauri::http::Response<Vec<u8>> {
    let mut b = Request::builder().method(method).uri(format!("{}{path}", proto::BASE));
    if let Some(r) = range {
        b = b.header(header::RANGE, r);
    }
    proto::serve(shell, &b.body(vec![]).unwrap())
}

fn ipc(shell: &Shell, method: Method, origin: Option<&str>, body: &[u8]) -> tauri::http::Response<Vec<u8>> {
    let mut b = Request::builder().method(method).uri(format!("{}/ipc", proto::BASE));
    if let Some(o) = origin {
        b = b.header(header::ORIGIN, o);
    }
    proto::serve(shell, &b.body(body.to_vec()).unwrap())
}

fn hdr(r: &tauri::http::Response<Vec<u8>>, k: header::HeaderName) -> String {
    r.headers().get(k).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default()
}

/// An original with an MV-HEVC `lhvC` box reads `free` there through `gl://o/`,
/// in any range, and the file itself is as it was.
#[test]
fn the_lhvc_box_is_hidden_in_every_answer_for_an_original() {
    let t = Tmp::new("lhvc");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    let j: Value = serde_json::from_str(include_str!("../../web/tests/fixtures/lhvc.json")).unwrap();
    let call = |v: Value| {
        let (body, _) = shell.call(&serde_json::to_vec(&v).unwrap());
        let a: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(a["ok"], true, "{v} → {a}");
        a["result"].clone()
    };
    shell.grants.grant(&t.0.join("lib"));
    shell.grants.grant(&t.0.join("in"));
    call(json!({"cmd": "create", "dir": t.0.join("lib"), "name": "Videos", "password": "correct horse battery"}));
    std::fs::create_dir_all(t.0.join("in")).unwrap();
    for name in ["moov in front", "moov at the end, large mdat", "no lhvC"] {
        let case = j["cases"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap();
        let hex = case["hex"].as_str().unwrap();
        let file: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut shown = file.clone();
        for p in case["offsets"].as_array().unwrap() {
            let p = p.as_u64().unwrap() as usize;
            shown[p..p + 4].copy_from_slice(b"free");
        }
        let path = t.0.join("in").join(format!("{}.mp4", name.len()));
        std::fs::write(&path, &file).unwrap();
        let id = call(json!({"cmd": "add", "path": path})).as_str().unwrap().to_string();
        let url = format!("/o/{id}");
        let n = file.len();
        let at = case["offsets"][0].as_u64().map_or(n / 2, |p| p as usize);
        // Ranges first (the file has not been looked at yet), cutting the box type on both sides.
        for (a, b) in [(0, 3), (at - 2, at + 2), (at + 1, at + 3), (at + 3, n), (0, n)] {
            let r = get(&shell, &url, Some(&format!("bytes={a}-{}", b - 1)), Method::GET);
            assert_eq!((r.status(), r.body().as_slice()), (StatusCode::PARTIAL_CONTENT, &shown[a..b]), "{name} {a}..{b}");
        }
        assert_eq!(get(&shell, &url, None, Method::GET).body(), &shown, "{name}");
        let head = get(&shell, &url, None, Method::HEAD);
        assert_eq!((hdr(&head, header::CONTENT_LENGTH), head.body().len()), (n.to_string(), 0));
        // The library's own copy is the file that was added.
        let s = shell.control.session().unwrap();
        assert_eq!(s.read_file(&id, "original").unwrap(), file, "{name}");
    }
}

#[test]
fn envelope_events_protocol_no_keys_and_clean_close() {
    let t = Tmp::new("ipc");
    let lib = t.0.join("lib");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    let pool = Pool::start(shell.clone());
    let app = app::builder(tauri::test::mock_builder(), shell.clone(), pool.clone()).build(mock_context(noop_assets())).unwrap();
    let (tx, rx) = channel::<String>();
    app.listen_any(app::EV, move |e| {
        let _ = tx.send(e.payload().to_string());
    });
    app::forward_events(app.handle(), &shell);
    let w = WebviewWindowBuilder::new(&app, app::MAIN, Default::default()).build().unwrap();
    let mut seen = vec![];
    let password = "correct horse battery";

    // A folder the person did not choose is refused before anything happens.
    let a = gl(&w, json!({"v": 1, "id": 1, "cmd": "create", "dir": lib, "name": "Shell test", "password": password}), &mut seen);
    assert_eq!((a["ok"].clone(), a["code"].clone(), a["id"].clone()), (json!(false), json!("not_chosen"), json!(1)));
    // Chosen (here: as if picked in the dialog), it is made and opened.
    shell.grants.grant(&lib);
    ok(&w, json!({"v": 1, "id": 2, "cmd": "create", "dir": lib, "name": "Shell test", "password": password}), &mut seen);
    wait(&rx, 10, &mut seen, |v| v["ev"] == "opened");

    // Adding: only dropped / picked files.
    let pic = t.0.join("in").join("a.png");
    std::fs::create_dir_all(pic.parent().unwrap()).unwrap();
    let bytes = png(40, 300, 200);
    std::fs::write(&pic, &bytes).unwrap();
    assert_eq!(gl(&w, json!({"cmd": "add", "path": pic}), &mut seen)["code"], "not_chosen");
    assert_eq!(gl(&w, json!({"cmd": "upload", "paths": [pic]}), &mut seen)["code"], "not_chosen");
    assert_eq!(gl(&w, json!({"cmd": "add", "path": t.0.join("in").join("..").join("in").join("a.png")}), &mut seen)["code"], "not_chosen");
    shell.grants.grant(&t.0.join("in"));
    let id = ok(&w, json!({"cmd": "add", "path": pic}), &mut seen).as_str().unwrap().to_string();
    // Backup and restore folders: only picked ones.
    let usb = t.0.join("usb");
    assert_eq!(gl(&w, json!({"cmd": "set_backup", "dest": usb.join("bk"), "every": "weekly"}), &mut seen)["code"], "not_chosen");
    let new_lib = json!({"cmd": "new_library_from_backup", "backup": usb.join("bk"), "password": "password1", "dir": t.0.join("restored")});
    assert_eq!(gl(&w, new_lib.clone(), &mut seen)["code"], "not_chosen");
    assert_eq!(gl(&w, json!({"cmd": "move_to_new_library", "dir": t.0.join("restored"), "new_password": "password1"}), &mut seen)["code"], "not_chosen");
    let probe = json!({"cmd": "backup_probe", "backup": usb.join("bk"), "password": "password1"});
    assert_eq!(gl(&w, probe.clone(), &mut seen)["code"], "not_chosen", "the backup folder is read only once chosen");
    shell.grants.grant(&usb);
    assert_ne!(gl(&w, probe, &mut seen)["code"], "not_chosen");
    assert_eq!(gl(&w, new_lib, &mut seen)["code"], "not_chosen", "both folders must be chosen");
    assert_eq!(ok(&w, json!({"cmd": "set_backup", "dest": usb.join("bk"), "every": "weekly"}), &mut seen)["every"], "weekly");
    // The free space of a folder is asked only for folders the person chose (D1).
    let other = t.0.join("not-chosen");
    assert_eq!(gl(&w, json!({"cmd": "disk_free", "dir": other}), &mut seen)["code"], "not_chosen");
    assert!(ok(&w, json!({"cmd": "disk_free", "dir": usb.join("bk")}), &mut seen)["free"].is_u64() || !cfg!(windows));
    // A file another app saved among the decrypted copies goes only into a folder the person chose: the grant is
    // checked before the line is even looked up (a granted folder and a line that is not there: not_found).
    assert_eq!(gl(&w, json!({"cmd": "plain_copy_keep", "id": "0123456789abcdef", "action": "export", "dir": other}), &mut seen)["code"], "not_chosen");
    assert_eq!(gl(&w, json!({"cmd": "plain_copy_keep", "id": "0123456789abcdef", "action": "export", "dir": usb}), &mut seen)["code"], "not_found");
    wait(&rx, 10, &mut seen, |v| v["ev"] == "library" && v["items"].as_array().is_some_and(|a| a.iter().any(|i| i["id"] == id.as_str())));

    // The same list through the raw path, Tauri's JSON path and the protocol.
    let raw = ok(&w, json!({"cmd": "list", "offset": 0, "limit": 1000}), &mut seen);
    assert_eq!(raw["total"], 1);
    let InvokeResponseBody::Json(j) = invoke(&w, "gl_json", InvokeBody::Json(json!({"req": {"cmd": "list"}}))).unwrap() else { panic!("json") };
    seen.push(j.clone());
    let j: Value = serde_json::from_str(&j).unwrap();
    assert_eq!(j["result"]["items"], raw["items"]);
    let post = ipc(&shell, Method::POST, Some(proto::APP_ORIGIN), br#"{"v":1,"id":"p","cmd":"list"}"#);
    let p: Value = serde_json::from_slice(post.body()).unwrap();
    seen.push(String::from_utf8_lossy(post.body()).into_owned());
    assert_eq!((p["id"].clone(), p["result"]["items"].clone()), (json!("p"), raw["items"].clone()));
    assert_eq!(hdr(&post, header::ACCESS_CONTROL_ALLOW_ORIGIN), proto::APP_ORIGIN);
    // Any other `Origin`, or none: 403 before the envelope is looked at (the edit below does not happen).
    let evil = serde_json::to_vec(&json!({"cmd": "edit", "ids": [id], "edit": {"add_tags": ["foreign"]}})).unwrap();
    // (Each platform's origin is refused on the other: `http://tauri.localhost` on macOS, `tauri://localhost` on Windows.)
    let others = [None, Some("null"), Some("https://tauri.localhost"), Some("http://tauri.localhost"), Some("tauri://localhost"), Some("tauri://localhost/"), Some("tauri://localhost:8080"), Some("http://tauri.localhost:8080"), Some("http://tauri.localhost/"), Some("http://gl.localhost"), Some("gl://localhost"), Some("https://example.com"), Some("https://platform.twitter.com"), Some("https://www.youtube-nocookie.com"), Some("http://tauri.localhost.example.com")];
    for origin in others.into_iter().filter(|o| *o != Some(proto::APP_ORIGIN)) {
        for method in [Method::POST, Method::GET] {
            let r = ipc(&shell, method, origin, &evil);
            assert_eq!((r.status(), hdr(&r, header::HeaderName::from_static("x-hm-code"))), (StatusCode::FORBIDDEN, "forbidden".to_string()), "{origin:?}");
        }
    }
    let item = ok(&w, json!({"cmd": "item", "id": id}), &mut seen);
    assert!(item["name"] == "a" && !item.to_string().contains("foreign"), "{item}");

    // An edit (element operations) comes back as a change event.
    ok(&w, json!({"cmd": "edit", "ids": [id], "edit": {"add_tags": ["한글"], "annotation": "안녕하세요 한글"}}), &mut seen);
    let e = wait(&rx, 10, &mut seen, |v| v["ev"] == "library" && v["items"].as_array().is_some_and(|a| a.iter().any(|i| i["id"] == id.as_str() && i["annotation"] == "안녕하세요 한글")));
    assert_eq!(e["v"], 1);
    assert!(e["rev"].as_u64().unwrap() > raw["rev"].as_u64().unwrap());

    // Shell operations.
    let InvokeResponseBody::Json(info) = invoke(&w, "shell", InvokeBody::Json(json!({"op": "info"}))).unwrap() else { panic!() };
    let info: Value = serde_json::from_str(&info).unwrap();
    assert_eq!(info["proto"], proto::BASE);
    assert!(invoke(&w, "shell", InvokeBody::Json(json!({"op": "test_drop", "args": {"paths": []}}))).is_err(), "test-only ops need test mode");
    assert!(invoke(&w, "shell", InvokeBody::Json(json!({"op": "no_such"}))).is_err());

    // ---- the protocol
    let pv = get(&shell, &format!("/p/{id}"), None, Method::GET);
    assert_eq!(pv.status(), StatusCode::OK);
    assert!(hdr(&pv, header::CONTENT_TYPE).starts_with("image/"));
    assert_eq!(hdr(&pv, header::CACHE_CONTROL), "no-store");
    assert_eq!(hdr(&pv, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert!(hdr(&pv, header::CONTENT_SECURITY_POLICY).contains("sandbox"));
    let all = get(&shell, &format!("/o/{id}"), None, Method::GET);
    assert_eq!((all.status(), all.body().as_slice()), (StatusCode::OK, bytes.as_slice()), "the original, decrypted");
    assert_eq!(hdr(&all, header::CONTENT_TYPE), "image/png");
    assert_eq!(hdr(&all, header::ACCEPT_RANGES), "bytes");
    let n = bytes.len();
    let r = get(&shell, &format!("/o/{id}"), Some("bytes=0-9"), Method::GET);
    assert_eq!((r.status(), r.body().as_slice()), (StatusCode::PARTIAL_CONTENT, &bytes[0..10]));
    assert_eq!(hdr(&r, header::CONTENT_RANGE), format!("bytes 0-9/{n}"));
    let r = get(&shell, &format!("/o/{id}"), Some("bytes=100-"), Method::GET);
    assert_eq!((r.status(), r.body().as_slice()), (StatusCode::PARTIAL_CONTENT, &bytes[100..]));
    let r = get(&shell, &format!("/o/{id}"), Some("bytes=-16"), Method::GET);
    assert_eq!(r.body().as_slice(), &bytes[n - 16..]);
    assert_eq!(hdr(&r, header::CONTENT_RANGE), format!("bytes {}-{}/{n}", n - 16, n - 1));
    let r = get(&shell, &format!("/o/{id}"), Some(&format!("bytes={n}-")), Method::GET);
    assert_eq!((r.status(), hdr(&r, header::CONTENT_RANGE)), (StatusCode::RANGE_NOT_SATISFIABLE, format!("bytes */{n}")));
    let r = get(&shell, &format!("/o/{id}"), Some("bytes=9-3"), Method::GET);
    assert_eq!(r.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    let r = get(&shell, &format!("/o/{id}"), Some("bytes=0-9"), Method::HEAD);
    assert_eq!((r.status(), r.body().len(), hdr(&r, header::CONTENT_LENGTH)), (StatusCode::PARTIAL_CONTENT, 0, "10".to_string()));
    assert_eq!(get(&shell, "/o/..%2Fkeys.json", None, Method::GET).status(), StatusCode::BAD_REQUEST);
    assert_eq!(get(&shell, &format!("/o/{}", gleanash_store::new_id()), None, Method::GET).status(), StatusCode::NOT_FOUND);
    assert_eq!(get(&shell, "/x/1", None, Method::GET).status(), StatusCode::NOT_FOUND);
    assert_eq!(get(&shell, &format!("/o/{id}"), None, Method::DELETE).status(), StatusCode::BAD_REQUEST);

    // ---- no key material and no password in anything the page got
    let s = shell.control.session().unwrap();
    let fk = s.library().items.iter().find(|i| i.id == id).unwrap().fk.clone();
    assert!(!fk.is_empty());
    ok(&w, json!({"cmd": "state"}), &mut seen);
    ok(&w, json!({"cmd": "item", "id": id}), &mut seen);
    ok(&w, json!({"cmd": "info"}), &mut seen);
    ok(&w, json!({"cmd": "settings"}), &mut seen);
    for x in &seen {
        assert!(!x.contains(&fk) && !x.contains("\"fk\"") && !x.contains(password), "key material or password in {x}");
    }

    // ---- another Gleanash (another profile) on the same folder: the store's lock.
    let other = Shell::new(t.0.join("app2"), Args { library: Some(lib.clone()), ..Default::default() }, false, false);
    let (a, _) = other.call_value(json!({"cmd": "open", "dir": lib, "password": password}));
    assert_eq!(a["code"], "in_use", "{a}");
    assert!(a["error"].as_str().unwrap().contains("이미 열려 있습니다"), "{a}");
    assert_eq!(other.call_value(json!({"cmd": "status"})).0["result"]["error"], a["error"], "the tray line says it too");
    other.shutdown();

    // ---- quit: answered, then the clean exit; the next open keeps the device id.
    let device = ok(&w, json!({"cmd": "info"}), &mut seen)["device"].as_str().unwrap().to_string();
    drop(s);
    let q = gl(&w, json!({"cmd": "quit", "id": 9}), &mut seen);
    assert_eq!((q["ok"].clone(), q["id"].clone()), (json!(true), json!(9)));
    shell.shutdown();
    assert!(shell.is_shut());
    shell.shutdown(); // twice is fine
    pool.stop();
    drop(w);
    drop(app);
    let again = Shell::new(t.0.join("app"), Args::default(), false, false);
    let r = again.call_value(json!({"cmd": "open", "password": password}));
    assert_eq!(r.0["ok"], true, "{}", r.0);
    let d2 = again.call_value(json!({"cmd": "info"})).0["result"]["device"].as_str().unwrap().to_string();
    assert_eq!(d2, device, "a clean close keeps the device id");
    again.shutdown();
}

#[test]
fn cancellation_and_dropped_webview() {
    let t = Tmp::new("cancel");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    // No workers: every request stays queued until cancelled.
    let pool = Pool::with_workers(shell.clone(), 0);
    let (tx, rx) = channel::<(String, StatusCode, String)>();
    for tag in ["a", "b", "c", "d"] {
        let tx = tx.clone();
        let req = Request::builder().uri(format!("{}/p/{}?c={tag}", proto::BASE, gleanash_store::new_id())).body(vec![]).unwrap();
        pool.submit(req, Box::new(move |r| {
            let code = r.headers().get("X-Hm-Code").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
            let _ = tx.send((tag.to_string(), r.status(), code));
        }));
    }
    assert_eq!(pool.queued(), 4);
    assert_eq!(pool.cancel(&["b".into(), "zz".into()]), 1);
    let (tag, st, code) = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!((tag.as_str(), st, code.as_str()), ("b", StatusCode::NO_CONTENT, "cancelled"));
    assert_eq!(pool.queued(), 3);
    // The webview went away: the rest is answered at once, nothing decrypted.
    assert_eq!(pool.drop_all(), 3);
    let mut rest: Vec<String> = (0..3).map(|_| rx.recv_timeout(Duration::from_secs(1)).unwrap().0).collect();
    rest.sort();
    assert_eq!(rest, ["a", "c", "d"]);
    assert_eq!(pool.served.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert_eq!(pool.cancelled.load(std::sync::atomic::Ordering::Relaxed), 4);

    // With workers: requests of a dropped webview that were queued before
    // the drop are not served.
    let pool = Pool::start(shell.clone());
    let (tx, rx) = channel();
    let req = Request::builder().uri(format!("{}/p/x?c=q", proto::BASE)).body(vec![]).unwrap();
    pool.submit(req, Box::new(move |r| {
        let _ = tx.send(r.status());
    }));
    // Answered (no library: 400 for a bad id or 503), either way exactly once.
    assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
    pool.stop();
}

#[test]
fn ranges_and_grants() {
    use glshell::proto::parse_range;
    assert_eq!(parse_range("bytes=0-9", 100), Some(Ok((0, Some(9)))));
    assert_eq!(parse_range("bytes=5-", 100), Some(Ok((5, None))));
    assert_eq!(parse_range("bytes=-10", 100), Some(Ok((90, None))));
    assert_eq!(parse_range("bytes=-200", 100), Some(Ok((0, None))));
    assert_eq!(parse_range("bytes=0-1,5-6", 100), Some(Ok((0, Some(1)))));
    assert_eq!(parse_range("bytes=9-3", 100), Some(Err(())));
    assert_eq!(parse_range("bytes=-0", 100), Some(Err(())));
    assert_eq!(parse_range("items=0-1", 100), None);
    assert_eq!(parse_range("bytes=x-1", 100), None);

    // Windows paths: `\` separates and case does not matter. (`grants_on_posix_paths` is the other platforms' half.)
    #[cfg(windows)]
    {
        use std::path::Path;
        let g = glshell::Grants::default();
        g.grant(Path::new(r"C:\Users\x\Pictures\Trip"));
        assert!(g.allows(Path::new(r"C:\Users\x\Pictures\Trip")));
        assert!(g.allows(Path::new(r"c:/users/x/pictures/trip/a.jpg")));
        assert!(!g.allows(Path::new(r"C:\Users\x\Pictures\Trip2\a.jpg")), "a sibling with the same prefix");
        assert!(!g.allows(Path::new(r"C:\Users\x\Pictures\Trip\..\..\Documents\a.txt")));
        assert!(!g.allows(Path::new(r"C:\Users\x\Pictures")));
    }
}

/// The same rules with the paths of this platform, run where `\` is not a separator (macOS, Linux): there a
/// Windows-style path is one file name, so the `..` and the sibling checks must hold for the POSIX forms.
#[cfg(not(windows))]
#[test]
fn grants_on_posix_paths() {
    use std::path::Path;
    let g = glshell::Grants::default();
    g.grant(Path::new("/Users/x/Pictures/Trip/"));
    assert!(g.allows(Path::new("/Users/x/Pictures/Trip")));
    assert!(g.allows(Path::new("/Users/x/Pictures/Trip/a.jpg")));
    assert!(g.allows(Path::new("/Users/x/Pictures/Trip/sub/b.jpg")));
    assert!(!g.allows(Path::new("/Users/x/Pictures/Trip2/a.jpg")), "a sibling with the same prefix");
    assert!(!g.allows(Path::new("/Users/x/Pictures/Trip/../../Documents/a.txt")));
    assert!(!g.allows(Path::new("/Users/x/Pictures/Trip/sub/../../../x")));
    assert!(!g.allows(Path::new("/Users/x/Pictures")));
    assert!(!g.allows(Path::new("/users/x/pictures/trip/a.jpg")), "case is kept off Windows");
    // `\` is a file name character here: `Trip\a` is a sibling of `Trip`, not a file inside it.
    assert!(!g.allows(Path::new(r"/Users/x/Pictures/Trip\a.jpg")));
    assert!(!g.allows(Path::new(r"C:\Users\x\Pictures\Trip\a.jpg")), "a Windows path is not a path here");
}

#[test]
fn tray_status_line() {
    let open = json!({"state": "open"});
    assert_eq!(app::status_line(&json!({"state": "closed", "error": ""}), None, true), "여는 중…");
    assert_eq!(app::status_line(&json!({"state": "closed", "error": ""}), None, false), "열린 스크랩북 없음");
    assert_eq!(app::status_line(&json!({"state": "closed", "error": "in another"}), None, false), "in another");
    assert_eq!(app::status_line(&json!({"state": "locked"}), None, false), "잠김 · 비밀번호를 입력해 주세요");
    assert_eq!(app::status_line(&open, Some(&json!({"running": false})), false), "오프라인 · 릴레이가 설정되지 않음");
    let s = json!({"running": true, "peers": [{}, {}], "syncing": true, "transfers": [{"out": false}], "local_only": 3});
    assert_eq!(app::status_line(&open, Some(&s), false), "기기 2대와 동기화 중 · 받는 중 1개", "no only-here count on the desktop");
    let s = json!({"running": true, "peers": [{}], "syncing": false, "transfers": [], "local_only": 0, "sole_archive": true});
    assert_eq!(app::status_line(&open, Some(&s), false), "기기 1대와 연결됨 · 원본은 이 컴퓨터에만 보관됨");
}

#[test]
fn args() {
    let a = Args::parse(["--background", "--library", "D:\\lib", "--no-sync", "--pos", "10,20,800,600", "--cdp", "9333", "--quit"].map(String::from));
    assert!(a.background && a.no_sync && a.quit);
    assert_eq!(a.pos, Some((10, 20, 800, 600)));
    assert_eq!((a.cdp, a.page.as_str()), (Some(9333), "app"));
    assert!(!a.after_update);
    // The watcher starts the swapped-in exe as `--after-update [--background]`; the Run entry never carries it.
    let a = Args::parse(["--after-update", "--background"].map(String::from));
    assert!(a.after_update && a.background);
    assert!(!glshell::win::run_command().unwrap().contains("after-update"));
    let _ = Arc::new(0);
}

// ---- the clipboard as the trigger for the copied originals

/// With the real clipboard and the real listener of `win.rs`: `copy` puts the original on the clipboard, the window
/// closing leaves it, a PowerShell (another app) putting text there removes it after the time, and a copy made again
/// meanwhile stays. It changes the clipboard of the desktop it runs on and cannot give the old content back, so it
/// is not part of the sweep: `cargo test -p gleanash-desktop --test ipc -- --ignored clipboard` on a PC nobody uses,
/// one test process at a time (the listener is the process's only one).
#[cfg(windows)]
#[test]
#[ignore = "changes the real clipboard of this desktop"]
fn another_app_changing_the_clipboard_removes_the_copied_original() {
    use gleanash::control::PlainTiming;
    let t = Tmp::new("clipboard");
    let lib = t.0.join("lib");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    shell.control.set_plain_timing(PlainTiming { tick_ms: 100, idle_ms: 600_000, prepare_ms: 600_000, clip_ms: 3_000 });
    {
        let s = shell.clone();
        glshell::win::watch_clipboard(move || s.control.clipboard_updated());
    }
    shell.grants.grant(&lib);
    let r = shell.call_value(json!({"cmd": "create", "dir": lib, "name": "Clipboard", "password": "correct horse battery"})).0;
    assert_eq!(r["ok"], true, "{r}");
    let pic = t.0.join("in").join("a.png");
    std::fs::create_dir_all(pic.parent().unwrap()).unwrap();
    std::fs::write(&pic, png(40, 80, 60)).unwrap();
    shell.grants.grant(&t.0.join("in"));
    let id = shell.call_value(json!({"cmd": "add", "path": pic})).0["result"].as_str().unwrap().to_string();
    let pc = gleanash::plaincopies::PlainCopies::for_app(&shell.app_dir);
    let copies = || pc.list().into_iter().map(|c| c.path).collect::<Vec<_>>();
    let until = |what: &str, f: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(Instant::now() < end, "not within 20 s: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let other_app_copies = |text: &str| {
        let s = std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &format!("Set-Clipboard -Value '{text}'")]).status().unwrap();
        assert!(s.success());
    };

    let r = shell.call_value(json!({"cmd": "copy", "ids": [id]})).0;
    assert_eq!(r["ok"], true, "{r}");
    let first = copies();
    assert_eq!(first.len(), 1);
    assert!(first[0].is_file());
    // Our own writes (the clear and the sets of the copy) are not "another app".
    std::thread::sleep(Duration::from_millis(500));
    assert!(first[0].is_file());
    // The window closes: the clipboard copy stays.
    shell.control.window_closed();
    assert!(first[0].is_file());

    // Another app copies text: a minute (here 3 s) later the file is gone.
    other_app_copies("something else 1");
    assert!(first[0].is_file(), "not at once: a paste may be running");
    until("the copy is removed after the clipboard changed", &|| !first[0].exists());

    // Copy again: it is ours again. Another app changes the clipboard, and we copy again before the time is up.
    shell.call_value(json!({"cmd": "copy", "ids": [id]}));
    assert!(first[0].is_file());
    other_app_copies("something else 2");
    shell.call_value(json!({"cmd": "copy", "ids": [id]}));
    std::thread::sleep(Duration::from_millis(3_800));
    assert!(first[0].is_file(), "made again after the change: it stays");
    // The library closes: it goes.
    shell.call_value(json!({"cmd": "close"}));
    assert!(!first[0].exists());
    shell.shutdown();
}

/// The same trigger on a Mac, with the real watch of `win.rs` (a thread reading the pasteboard's `changeCount` every
/// second) and the real copy path (`clip::write`: file URL + picture), against a **named pasteboard** that stands in
/// for the general one (`macclip::set_test_pasteboard`), so nobody's clipboard is touched and it runs in the sweep.
/// "Another app copies" is a write to the same pasteboard through a second handle, as a process outside does.
#[cfg(target_os = "macos")]
#[test]
fn another_app_changing_the_pasteboard_removes_the_copied_original_on_the_mac() {
    use gleanash::control::PlainTiming;
    use gleanash::macclip;
    let t = Tmp::new("pasteboard");
    let lib = t.0.join("lib");
    let name = format!("app.gleanash.test.gl350-{}", std::process::id());
    macclip::set_test_pasteboard(Some(&name));
    let pb = macclip::named(&name);
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    shell.control.set_plain_timing(PlainTiming { tick_ms: 100, idle_ms: 600_000, prepare_ms: 600_000, clip_ms: 2_000 });
    {
        let s = shell.clone();
        glshell::win::watch_clipboard(move || s.control.clipboard_updated());
    }
    shell.grants.grant(&lib);
    let r = shell.call_value(json!({"cmd": "create", "dir": lib, "name": "Pasteboard", "password": "correct horse battery"})).0;
    assert_eq!(r["ok"], true, "{r}");
    let pic = t.0.join("in").join("a.png");
    std::fs::create_dir_all(pic.parent().unwrap()).unwrap();
    std::fs::write(&pic, png(40, 80, 60)).unwrap();
    shell.grants.grant(&t.0.join("in"));
    let id = shell.call_value(json!({"cmd": "add", "path": pic})).0["result"].as_str().unwrap().to_string();
    let pc = gleanash::plaincopies::PlainCopies::for_app(&shell.app_dir);
    let copies = || pc.list().into_iter().map(|c| c.path).collect::<Vec<_>>();
    let until = |what: &str, f: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(Instant::now() < end, "not within 20 s: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    let r = shell.call_value(json!({"cmd": "copy", "ids": [id]})).0;
    assert_eq!(r["ok"], true, "{r}");
    let first = copies();
    assert_eq!(first.len(), 1);
    assert!(first[0].is_file());
    // What a receiving app finds on the pasteboard: the copy's file URL and the picture (PNG, and the TIFF the system derives).
    let types = macclip::types(&pb);
    for want in ["public.file-url", "public.png", "public.tiff"] {
        assert!(types.iter().any(|x| x == want), "{want} in {types:?}");
    }
    assert_eq!(std::fs::canonicalize(&macclip::file_paths(&pb)[0]).unwrap(), std::fs::canonicalize(&first[0]).unwrap());
    let img = image::load_from_memory(&macclip::png(&pb).unwrap()).unwrap();
    let src_img = image::open(&pic).unwrap();
    assert_eq!((img.width(), img.height()), (src_img.width(), src_img.height()));
    // Our own writes (the clear, the URL, the picture) are not "another app": the watch has seen them by now.
    std::thread::sleep(Duration::from_millis(3_000));
    assert!(first[0].is_file());
    // The window closes: the clipboard copy stays.
    shell.control.window_closed();
    assert!(first[0].is_file());

    // Another app copies text: the watch hears it within a second, and two seconds (the test's minute) later the file is gone.
    macclip::put_text(&pb, "something else 1");
    assert!(first[0].is_file(), "not at once: a paste may be running");
    until("the copy is removed after the pasteboard changed", &|| !first[0].exists());

    // Copy again: it is ours again. Another app changes the pasteboard, and we copy again before the time is up.
    shell.call_value(json!({"cmd": "copy", "ids": [id]}));
    assert!(first[0].is_file());
    macclip::put_text(&pb, "something else 2");
    shell.call_value(json!({"cmd": "copy", "ids": [id]}));
    std::thread::sleep(Duration::from_millis(4_500));
    assert!(first[0].is_file(), "made again after the change: it stays");
    // The library closes: it goes.
    shell.call_value(json!({"cmd": "close"}));
    assert!(!first[0].exists());
    shell.shutdown();
    macclip::set_test_pasteboard(None);
    macclip::release(&pb);
}

// ---- originals that are still arriving: held requests

use glshell::proto::{Served, Server, MAX_PENDING};
use gleanash_store::PartPub;

/// A library in a temp folder and the publication of a download in it (as
/// the downloader would make): the fake download the held requests wait on.
fn download(t: &Tmp, shell: &Arc<Shell>) -> (Arc<gleanash::session::Session>, Arc<PartPub>) {
    let lib = t.0.join("lib");
    shell.grants.grant(&lib);
    let env = json!({"v": 1, "id": 1, "cmd": "create", "dir": lib, "name": "Held", "password": "correct horse battery"});
    let (body, _) = shell.call(&serde_json::to_vec(&env).unwrap());
    let a: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(a["ok"], true, "{a}");
    let s = shell.control.session().expect("session");
    let part = s.store().publish_part("dl1");
    part.set_total(10_000);
    (s, part)
}

/// What the page's requests meet: previews are answered; an original is
/// answered 206 once `part` has 100 verified bytes, else it waits.
fn fake_server(part: Arc<PartPub>, seen_calls: Arc<std::sync::atomic::AtomicUsize>) -> Server {
    Arc::new(move |req| {
        seen_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if req.uri().path().starts_with("/p/") {
            return Served::Done(tauri::http::Response::builder().status(StatusCode::OK).body(vec![]).unwrap());
        }
        let s = part.state();
        if !s.live {
            return Served::Done(tauri::http::Response::builder().status(StatusCode::CONFLICT).header("X-Hm-Code", "part_changed").body(vec![]).unwrap());
        }
        if s.readable >= 100 {
            return Served::Done(tauri::http::Response::builder().status(StatusCode::PARTIAL_CONTENT).body(vec![1, 2, 3]).unwrap());
        }
        Served::Wait { part: part.clone(), seen: s.version }
    })
}

fn submit(pool: &Pool, path: &str, tx: &std::sync::mpsc::Sender<(String, StatusCode, String)>) {
    let tx = tx.clone();
    let name = path.to_string();
    let req = Request::builder().uri(format!("{}{path}", proto::BASE)).body(vec![]).unwrap();
    pool.submit(req, Box::new(move |r| {
        let code = r.headers().get("X-Hm-Code").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        let _ = tx.send((name, r.status(), code));
    }));
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn held_requests_free_the_worker_wake_on_a_change_and_end_on_cancel() {
    let t = Tmp::new("held");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    let (_s, part) = download(&t, &shell);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // One worker only: if a held request kept it, the preview would not be answered.
    let pool = Pool::with_server(fake_server(part.clone(), calls.clone()), 1);
    let (tx, rx) = channel();
    for tag in ["a", "b", "c"] {
        submit(&pool, &format!("/o/dl1?c={tag}"), &tx);
    }
    until("three held", || pool.held() == 3);
    submit(&pool, "/p/x1", &tx);
    let got = rx.recv_timeout(Duration::from_secs(2)).expect("the preview is answered while originals are held");
    assert_eq!((got.0.as_str(), got.1), ("/p/x1", StatusCode::OK));
    assert_eq!((pool.held(), pool.queued()), (3, 0));
    // A change that does not give the bytes: tried again (still held), nobody answered.
    part.set_readable(50);
    until("tried again", || calls.load(std::sync::atomic::Ordering::Relaxed) >= 3 + 1 + 3);
    until("held again", || pool.held() == 3);
    assert!(rx.try_recv().is_err());
    // Cancelling a held request answers it 204 and leaves the others.
    assert_eq!(pool.cancel(&["b".into()]), 1);
    let got = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!((got.0.as_str(), got.1, got.2.as_str()), ("/o/dl1?c=b", StatusCode::NO_CONTENT, "cancelled"));
    assert_eq!(pool.held(), 2);
    // The bytes arrive: the other two are answered.
    part.set_readable(100);
    let mut done: Vec<_> = (0..2).map(|_| rx.recv_timeout(Duration::from_secs(2)).expect("held request answered")).collect();
    done.sort();
    assert_eq!(done.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(), [("/o/dl1?c=a", StatusCode::PARTIAL_CONTENT), ("/o/dl1?c=c", StatusCode::PARTIAL_CONTENT)]);
    assert_eq!(pool.held(), 0);
    pool.stop();
}

#[test]
fn held_requests_end_when_the_download_is_discarded_the_webview_goes_or_the_pool_stops() {
    let t = Tmp::new("held-end");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    let (s, part) = download(&t, &shell);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let pool = Pool::with_server(fake_server(part.clone(), calls), 2);
    let (tx, rx) = channel();
    submit(&pool, "/o/dl1?c=a", &tx);
    submit(&pool, "/o/dl1?c=b", &tx);
    until("two held", || pool.held() == 2);
    // The partial file is dropped: the held requests are served again and see the new state.
    s.store().retire_part("dl1");
    for _ in 0..2 {
        let got = rx.recv_timeout(Duration::from_secs(2)).expect("answered after the generation changed");
        assert_eq!((got.1, got.2.as_str()), (StatusCode::CONFLICT, "part_changed"));
    }
    // A fresh download; the webview goes away: held requests are answered 204 without work.
    let part2 = s.store().publish_part("dl1");
    part2.set_total(10_000);
    let pool2 = Pool::with_server(fake_server(part2.clone(), Arc::new(Default::default())), 2);
    submit(&pool2, "/o/dl1?c=x", &tx);
    submit(&pool2, "/o/dl1?c=y", &tx);
    until("two held", || pool2.held() == 2);
    assert_eq!(pool2.drop_all(), 2);
    for _ in 0..2 {
        let got = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!((got.1, got.2.as_str()), (StatusCode::NO_CONTENT, "cancelled"));
    }
    // A request that was being served when the webview went away is not held afterwards.
    let (gate_tx, gate_rx) = channel::<()>();
    let gate = Arc::new(std::sync::Mutex::new(gate_rx));
    let inner = fake_server(part2.clone(), Arc::new(Default::default()));
    let slow: Server = Arc::new(move |req| {
        let r = inner(req);
        let _ = gate.lock().unwrap().recv();
        r
    });
    let pool3 = Pool::with_server(slow, 1);
    submit(&pool3, "/o/dl1?c=z", &tx);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(pool3.drop_all(), 0);
    gate_tx.send(()).unwrap();
    let got = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!((got.1, got.2.as_str()), (StatusCode::NO_CONTENT, "cancelled"));
    assert_eq!(pool3.held(), 0);
    // Stopping the pool answers what it holds.
    submit(&pool2, "/o/dl1?c=s", &tx);
    until("held", || pool2.held() == 1);
    pool2.stop();
    let got = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!((got.1, got.2.as_str()), (StatusCode::NO_CONTENT, "cancelled"));
    pool.stop();
    pool3.stop();
}

/// B'2: a request for bytes beyond the verified front (the `moov` box at
/// the end of a video) is held while its range is fetched ahead, woken as the range arrives, and the
/// range goes with the viewer (`cancel`).
#[test]
fn a_range_beyond_the_front_is_held_asked_once_woken_when_it_arrives_and_dropped_with_the_viewer() {
    use gleanash_store::RangeClaim;
    let t = Tmp::new("held-range");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    let (s, part) = download(&t, &shell);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // The server of the real pool: the playback's tag names its ranges; a request whose range is not
    // here asks for it (once: `Known` afterwards) and waits for the download's next change.
    let server: Server = {
        let (part, calls, asked) = (part.clone(), calls.clone(), asked.clone());
        Arc::new(move |req| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if req.uri().path().starts_with("/p/") {
                return Served::Done(tauri::http::Response::builder().status(StatusCode::OK).body(vec![]).unwrap());
            }
            let tag = req.uri().query().and_then(|q| q.strip_prefix("c=")).map(String::from);
            let seen = part.state().version;
            let at = if tag.as_deref() == Some("e") { 9_000 } else { 20_000 };
            if part.range_has(tag.as_deref(), at, 100) {
                return Served::Done(tauri::http::Response::builder().status(StatusCode::PARTIAL_CONTENT).body(vec![9; 100]).unwrap());
            }
            if let RangeClaim::Ask { .. } = part.range_claim(tag.as_deref(), at, 1_000) {
                asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Served::Wait { part: part.clone(), seen }
        })
    };
    let pool = Pool::with_server(server, 1);
    let (tx, rx) = channel();
    submit(&pool, "/o/dl1?c=e", &tx);
    submit(&pool, "/o/dl1?c=f", &tx);
    until("two held", || pool.held() == 2);
    // One worker: a preview is answered while both wait for their ranges.
    submit(&pool, "/p/x1", &tx);
    let got = rx.recv_timeout(Duration::from_secs(2)).expect("a preview is answered while ranges are asked for");
    assert_eq!((got.0.as_str(), got.1), ("/p/x1", StatusCode::OK));
    // Each playback asked once, however often its request was tried again.
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 2);
    assert_eq!((part.range_stats().slots, part.range_stats().asked), (2, 2_000));
    // Part of "e"'s range arrives: not enough, still held (tried again, not asked again). Both are
    // taken out and served again on the change, so wait until both were tried and held again.
    let tried = calls.load(std::sync::atomic::Ordering::Relaxed);
    assert!(part.range_put(9_000, &[1; 60]));
    until("both tried again and held", || calls.load(std::sync::atomic::Ordering::Relaxed) >= tried + 2 && pool.held() == 2);
    assert!(rx.try_recv().is_err());
    assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 2);
    // The rest of it: "e" is woken and answered; "f" (its own range) still waits.
    let t0 = Instant::now();
    assert!(part.range_put(9_060, &[2; 940]));
    let got = rx.recv_timeout(Duration::from_secs(2)).expect("woken by the arriving range");
    assert_eq!((got.0.as_str(), got.1), ("/o/dl1?c=e", StatusCode::PARTIAL_CONTENT));
    // Woken by the change, not by the periodic recheck (`PENDING_RECHECK`, 2 s); loose enough for a loaded machine.
    assert!(t0.elapsed() < Duration::from_millis(1_500), "woken by the change: {:?}", t0.elapsed());
    // "f" was woken by the same change and is served again: it is out of the held list until it waits again.
    until("f held again", || pool.held() == 1);
    // "f"'s viewer closes: its request ends 204 and its range is dropped; "e"'s stays until its viewer closes.
    assert_eq!(pool.cancel(&["f".into()]), 1);
    s.store().release_ranges(Some(&["f".to_string()]));
    let got = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!((got.0.as_str(), got.1, got.2.as_str()), ("/o/dl1?c=f", StatusCode::NO_CONTENT, "cancelled"));
    assert_eq!((part.range_stats().slots, part.range_stats().held), (1, 1_000));
    s.store().release_ranges(Some(&["e".to_string()]));
    assert_eq!((part.range_stats().slots, part.range_stats().held), (0, 0));
    pool.stop();
}

#[test]
fn only_so_many_requests_are_held_and_a_missed_change_is_found_again() {
    let t = Tmp::new("held-cap");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    let (_s, part) = download(&t, &shell);
    let pool = Pool::with_server(fake_server(part.clone(), Arc::new(Default::default())), 1);
    let (tx, rx) = channel();
    for i in 0..MAX_PENDING + 1 {
        submit(&pool, &format!("/o/dl1?c=t{i}"), &tx);
    }
    // The one over the limit is refused at once: 503 not_yet, try again.
    let got = rx.recv_timeout(Duration::from_secs(2)).expect("the request over the limit is answered");
    assert_eq!((got.1, got.2.as_str()), (StatusCode::SERVICE_UNAVAILABLE, "not_yet"));
    until("the limit held", || pool.held() == MAX_PENDING);
    assert!(rx.try_recv().is_err());
    pool.drop_all();
    for _ in 0..MAX_PENDING {
        rx.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    pool.stop();

    // A server whose answer changed without the publication saying so (a closed
    // library, a missed wake): the held request is tried again within a few seconds.
    let ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (r2, p2) = (ready.clone(), part.clone());
    let server: Server = Arc::new(move |_| {
        if r2.load(std::sync::atomic::Ordering::Relaxed) {
            Served::Done(tauri::http::Response::builder().status(StatusCode::NOT_FOUND).header("X-Hm-Code", "not_here").body(vec![]).unwrap())
        } else {
            Served::Wait { part: p2.clone(), seen: p2.state().version }
        }
    });
    let pool = Pool::with_server(server, 1);
    submit(&pool, "/o/dl1?c=q", &tx);
    until("held", || pool.held() == 1);
    ready.store(true, std::sync::atomic::Ordering::Relaxed);
    let got = rx.recv_timeout(Duration::from_secs(5)).expect("found again by the periodic check");
    assert_eq!((got.1, got.2.as_str()), (StatusCode::NOT_FOUND, "not_here"));
    pool.stop();
}

/// The mood board's window: "always on top" is remembered apart for the library
/// and the board, click-through only exists inside a board, and leaving the board (or a page loaded again) ends it.
/// The mock runtime keeps no window styles; the real window's are checked by `tools/e2e-board.mjs`.
#[test]
fn board_mode_on_top_and_click_through() {
    let t = Tmp::new("board");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    let pool = Pool::start(shell.clone());
    let app = app::builder(tauri::test::mock_builder(), shell.clone(), pool.clone()).build(mock_context(noop_assets())).unwrap();
    let w = WebviewWindowBuilder::new(&app, app::MAIN, Default::default()).build().unwrap();
    let op = |op: &str, args: Value| -> Result<Value, Value> {
        invoke(&w, "shell", InvokeBody::Json(json!({"op": op, "args": args}))).map(|r| {
            let InvokeResponseBody::Json(s) = r else { panic!("{op}") };
            serde_json::from_str(&s).unwrap()
        })
    };
    let state = |v: &Value| (v["board"].as_bool().unwrap(), v["click_through"].as_bool().unwrap());
    let saved = || {
        let p: Value = serde_json::from_slice(&std::fs::read(t.0.join("app").join(glshell::PREFS_FILE)).unwrap()).unwrap();
        (p["on_top"].clone(), p["board_on_top"].clone())
    };

    // Outside a board there is no click-through.
    assert_eq!(state(&op("window", json!({})).unwrap()), (false, false));
    assert!(op("click_through", json!({"on": true})).is_err());
    op("click_through", json!({"on": false})).unwrap();

    // "Always on top": the library's and the board's are two settings.
    op("on_top", json!({"on": true})).unwrap();
    assert_eq!(saved(), (json!(true), json!(false)));
    assert_eq!(state(&op("board_mode", json!({"on": true})).unwrap()), (true, false));
    op("on_top", json!({"on": true})).unwrap();
    op("on_top", json!({"on": false})).unwrap();
    op("on_top", json!({"on": true})).unwrap();
    assert_eq!(saved(), (json!(true), json!(true)));

    // Click-through on, off, and ended by closing the board.
    assert_eq!(state(&op("click_through", json!({"on": true})).unwrap()), (true, true));
    assert_eq!(state(&op("click_through", json!({"on": false})).unwrap()), (true, false));
    op("click_through", json!({"on": true})).unwrap();
    assert_eq!(state(&op("board_mode", json!({"on": false})).unwrap()), (false, false));
    op("on_top", json!({"on": false})).unwrap();
    assert_eq!(saved(), (json!(false), json!(true)), "outside the board the library's setting changes");

    // Opacity: only inside a board, kept to 0.2–1, opaque again when the board closes.
    let opacity = |v: &Value| v["opacity"].as_f64().unwrap();
    assert_eq!(opacity(&op("window", json!({})).unwrap()), 1.0);
    assert!(op("opacity", json!({"value": 0.5})).is_err());
    op("opacity", json!({"value": 1})).unwrap();
    op("board_mode", json!({"on": true})).unwrap();
    assert_eq!(opacity(&op("opacity", json!({"value": 0.5})).unwrap()), 0.5);
    assert_eq!(opacity(&op("opacity", json!({"value": 0.01})).unwrap()), 0.2);
    assert_eq!(opacity(&op("opacity", json!({"value": 7})).unwrap()), 1.0);
    assert!(op("opacity", json!({})).is_err());
    op("opacity", json!({"value": 0.4})).unwrap();
    assert_eq!(opacity(&op("board_mode", json!({"on": false})).unwrap()), 1.0);

    // A page loaded again starts outside the board.
    op("board_mode", json!({"on": true})).unwrap();
    op("click_through", json!({"on": true})).unwrap();
    op("opacity", json!({"value": 0.4})).unwrap();
    op("ready", json!({})).unwrap();
    assert_eq!(state(&op("window", json!({})).unwrap()), (false, false));
    assert_eq!(opacity(&op("window", json!({})).unwrap()), 1.0);

    // Never saved: the next start knows only the two "on top" settings.
    op("board_mode", json!({"on": true})).unwrap();
    op("click_through", json!({"on": true})).unwrap();
    let text = std::fs::read_to_string(t.0.join("app").join(glshell::PREFS_FILE)).unwrap();
    assert!(!text.contains("click_through"), "{text}");
    let again = Shell::new(t.0.join("app"), Args::default(), false, false);
    assert_eq!(*glshell::lock(&again.board), glshell::BoardMode::default());
    assert!(glshell::lock(&again.prefs).board_on_top);
    pool.stop();
}

/// A new window an embedded player asks for goes to the default browser only for a plain https address.
/// (`%PATH%`: the shell would put the variable's value into the address.)
#[test]
fn a_new_window_goes_to_the_browser_for_https_addresses_only() {
    for good in ["https://x.com/SpaceX/status/1960535661984817592", "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=5", "https://example.com/%EA%B0%80%20"] {
        assert_eq!(app::browser_address(good), Some(good));
    }
    for bad in ["http://example.com/", "file:///C:/Windows/notepad.exe", r"\host\share\x.exe", "javascript:alert(1)", "about:blank", "ms-settings:", "https://a b.example/", "https://example.com/%PATH%"] {
        assert_eq!(app::browser_address(bad), None, "{bad}");
    }
}

/// A browser's picture dropped on the window waits in the shell under a token; `shell web_drop {token}` makes
/// the items from its bytes through the dispatcher, once. (The OS drag itself: `win::drop_target`'s tests.)
#[test]
fn a_browsers_picture_is_added_through_its_token_once() {
    use glshell::webdrop::WebDrop;
    let t = Tmp::new("webdrop");
    let lib = t.0.join("lib");
    let shell = Shell::new(t.0.join("app"), Args::default(), false, false);
    let pool = Pool::start(shell.clone());
    let app = app::builder(tauri::test::mock_builder(), shell.clone(), pool).build(mock_context(noop_assets())).unwrap();
    let w = WebviewWindowBuilder::new(&app, app::MAIN, Default::default()).build().unwrap();
    let mut seen = vec![];
    shell.grants.grant(&lib);
    ok(&w, json!({"v": 1, "id": 1, "cmd": "create", "dir": lib, "name": "Web drop", "password": "correct horse battery"}), &mut seen);
    let shell_op = |op: &str, args: Value| -> Value {
        let InvokeResponseBody::Json(j) = invoke(&w, "shell", InvokeBody::Json(json!({"op": op, "args": args}))).unwrap() else { panic!("json") };
        serde_json::from_str(&j).unwrap()
    };
    // No address: nothing is looked for on the network afterwards.
    let (token, view) = shell.web_drops.put(WebDrop { files: vec![("cat.png".into(), png(40, 300, 200)), ("dog.png".into(), png(90, 200, 300))], url: None, src: None });
    assert_eq!((view["count"].clone(), view["names"].clone()), (json!(2), json!(["cat.png", "dog.png"])));
    assert!(!view.to_string().contains("bytes"), "the page gets names and addresses, no bytes: {view}");
    let a = shell_op("web_drop", json!({"token": token}));
    assert_eq!((a["ok"].clone(), a["result"]["ids"].as_array().map(|v| v.len())), (json!(true), Some(2)), "{a}");
    assert!(a["result"]["message"].as_str().is_some_and(|m| !m.is_empty()), "{a}");
    let list = ok(&w, json!({"cmd": "list", "offset": 0, "limit": 100}), &mut seen);
    let mut names: Vec<String> = list["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_string()).collect();
    names.sort();
    assert_eq!(names, ["cat", "dog"]);
    // Once: the bytes are gone with the first ask; an unknown token is the same refusal, in an envelope's shape.
    for tok in [token.as_str(), "wd-nope", ""] {
        let again = shell_op("web_drop", json!({"token": tok}));
        assert_eq!((again["ok"].clone(), again["code"].clone()), (json!(false), json!("not_found")), "{tok}");
    }
    // Into a folder.
    let f = ok(&w, json!({"cmd": "folder", "name": "Pictures"}), &mut seen);
    let folder = f["id"].as_str().or_else(|| f.as_str()).unwrap().to_string();
    let (token, _) = shell.web_drops.put(WebDrop { files: vec![("bird.png".into(), png(150, 120, 120))], url: None, src: None });
    let a = shell_op("web_drop", json!({"token": token, "folder": folder}));
    assert_eq!(a["ok"], true, "{a}");
    let id = a["result"]["ids"][0].as_str().unwrap().to_string();
    assert_eq!(ok(&w, json!({"cmd": "item", "id": id}), &mut seen)["folders"], json!([folder]));
    // Test-only: `test_web_drop` needs a test run.
    assert!(invoke(&w, "shell", InvokeBody::Json(json!({"op": "test_web_drop", "args": {"name": "a.png", "bytes_b64": "AAAA"}}))).is_err(), "test-only ops need test mode");
    shell.shutdown();
}
