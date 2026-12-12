//! The shell's test-only drop commands (`test_drop`, `test_web_drop`, `test_drag`): what a drop of files, or of a browser's
//! picture, does without the OS drag. They take the same path as a real drop on every platform: the platform's drop
//! target (`win::drop_target`, `mac_drop`) ends in the same `dropped()` / `web_dropped()` the commands call, so the page
//! gets the same `gl:shell` events and the shell keeps the bytes under the same token.
//! Its own test binary: test mode is a process-wide environment variable.

use glshell::proto::{self, Pool};
use glshell::{app, Args, Shell};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;
use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponseBody};
use tauri::test::{get_ipc_response, mock_context, noop_assets, MockRuntime, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use tauri::{Listener, WebviewWindow, WebviewWindowBuilder};

fn png(r: u8, w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([r, (x * 3) as u8, (y * 5) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn invoke(w: &WebviewWindow<MockRuntime>, op: &str, args: Value) -> Result<Value, Value> {
    get_ipc_response(
        w,
        InvokeRequest {
            cmd: "shell".into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: proto::APP_ORIGIN.parse().unwrap(),
            body: InvokeBody::Json(json!({"op": op, "args": args})),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.into(),
        },
    )
    .map(|r| {
        let InvokeResponseBody::Json(s) = r else { panic!("{op}") };
        serde_json::from_str(&s).unwrap()
    })
}

fn shell_event(rx: &Receiver<String>, kind: &str) -> Value {
    loop {
        let v: Value = serde_json::from_str(&rx.recv_timeout(Duration::from_secs(10)).expect("a gl:shell event")).unwrap();
        if v["kind"] == kind {
            return v;
        }
    }
}

#[test]
fn a_test_drop_gives_the_page_the_events_of_a_real_drop_and_holds_a_browsers_bytes_under_a_token() {
    std::env::set_var("GLEANASH_TEST_CONTROL", "1");
    let dir: PathBuf = std::env::temp_dir().join(format!("gl-dropops-{}", gleanash_store::new_id()));
    let (app_dir, lib, files) = (dir.join("app"), dir.join("lib"), dir.join("files"));
    std::fs::create_dir_all(files.join("sub")).unwrap();
    std::env::set_var("GLEANASH_APPDATA", dir.join("profile"));
    std::fs::write(files.join("a.png"), png(1, 30, 20)).unwrap();
    std::fs::write(files.join("sub").join("b.png"), png(2, 30, 20)).unwrap();

    let shell = Shell::new(app_dir.clone(), Args::default(), false, false);
    assert!(shell.test, "test mode is on");
    let pool = Pool::start(shell.clone());
    let app = app::builder(tauri::test::mock_builder(), shell.clone(), pool).build(mock_context(noop_assets())).unwrap();
    let (tx, rx) = channel::<String>();
    app.listen_any(app::EV_SHELL, move |e| {
        let _ = tx.send(e.payload().to_string());
    });
    let w = WebviewWindowBuilder::new(&app, app::MAIN, Default::default()).build().unwrap();
    // (a library to add to: the `web_drop` below)
    shell.grants.grant(&lib);
    let gl = |env: Value| -> Value {
        let r = get_ipc_response(
            &w,
            InvokeRequest {
                cmd: "gl".into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: proto::APP_ORIGIN.parse().unwrap(),
                body: InvokeBody::Raw(serde_json::to_vec(&env).unwrap()),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
        .unwrap();
        match r {
            InvokeResponseBody::Raw(b) => serde_json::from_slice(&b).unwrap(),
            InvokeResponseBody::Json(s) => serde_json::from_str(&s).unwrap(),
        }
    };
    let made = gl(json!({"v": 1, "id": 1, "cmd": "create", "dir": lib, "name": "Drop ops", "password": "correct horse battery"}));
    assert_eq!(made["ok"], true, "{made}");

    // Files: the paths, with the folder expanded into its files, and the paths are granted.
    invoke(&w, "test_drag", json!({"on": true, "paths": [files.join("a.png")]})).unwrap();
    let drag = shell_event(&rx, "drag");
    assert_eq!((drag["on"].clone(), drag["paths"].as_array().map(|p| p.len())), (json!(true), Some(1)));
    invoke(&w, "test_drop", json!({"paths": [files.join("a.png"), files.join("sub")]})).unwrap();
    let drop = shell_event(&rx, "drop");
    assert_eq!(drop["paths"].as_array().unwrap().len(), 2);
    let expanded: Vec<String> = drop["files"].as_array().unwrap().iter().map(|p| PathBuf::from(p.as_str().unwrap()).file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(expanded, ["a.png", "b.png"]);
    assert!(shell.grants.allows(&files.join("sub").join("b.png")));

    // A browser's picture: the page gets a token and names, the shell keeps the bytes, the token adds them once.
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png(7, 40, 30));
    let view = invoke(&w, "test_web_drop", json!({"name": "cat.png", "bytes_b64": b64, "url": "https://site.example/post/1", "src": "https://cdn.example/cat.png", "x": 12.0, "y": 34.0})).unwrap();
    let drop = shell_event(&rx, "drop");
    assert_eq!(drop["web"], view);
    assert_eq!((drop["x"].clone(), drop["y"].clone()), (json!(12.0), json!(34.0)));
    assert_eq!((view["count"].clone(), view["names"].clone(), view["src"].clone()), (json!(1), json!(["cat.png"]), json!("https://cdn.example/cat.png")));
    assert!(!view.to_string().contains(&b64[..40]), "no bytes to the page");
    assert_eq!(shell.web_drops.len(), 1);
    let token = view["token"].as_str().unwrap();
    let added = invoke(&w, "web_drop", json!({"token": token})).unwrap();
    assert_eq!((added["ok"].clone(), added["result"]["ids"].as_array().map(|v| v.len())), (json!(true), Some(1)), "{added}");
    assert!(shell.web_drops.is_empty());
    // The line of the drop (names of formats and sizes, no bytes, no addresses) is in `drop.log`.
    let log = std::fs::read_to_string(app_dir.join(glshell::webdrop::LOG_FILE)).unwrap();
    assert!(log.contains("test_web_drop=") && log.contains("web files=1") && !log.contains("cdn.example"), "{log}");

    // An address alone (a link dragged out of an address bar): no bytes, one entry.
    let view = invoke(&w, "test_web_drop", json!({"name": "", "bytes_b64": "", "url": "https://site.example/post/2"})).unwrap();
    assert_eq!((view["count"].clone(), view["url"].clone()), (json!(0), json!("https://site.example/post/2")));
    shell.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
