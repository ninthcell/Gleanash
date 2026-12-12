//! macOS drag out as file promises, without a person's hand: the shell's test op
//! `test_drag_drop` hands the items' promises to a private pasteboard, reads them back as `NSFilePromiseReceiver`s (the
//! classes Finder and every AppKit receiver use) and lets them write into a folder: the same delegate and the same
//! writing a real drop ends in. Its own test binary: it sets the test-mode variables for the process.
#![cfg(target_os = "macos")]

use glshell::proto::{self, Pool};
use glshell::{app, Args, Shell};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponseBody};
use tauri::test::{get_ipc_response, mock_context, noop_assets, MockRuntime, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use tauri::{WebviewWindow, WebviewWindowBuilder};

fn invoke(w: &WebviewWindow<MockRuntime>, cmd: &str, body: InvokeBody) -> Result<InvokeResponseBody, Value> {
    get_ipc_response(w, InvokeRequest { cmd: cmd.into(), callback: CallbackFn(0), error: CallbackFn(1), url: proto::APP_ORIGIN.parse().unwrap(), body, headers: Default::default(), invoke_key: INVOKE_KEY.into() })
}

fn gl(w: &WebviewWindow<MockRuntime>, env: Value) -> Value {
    let what = env.to_string();
    let InvokeResponseBody::Raw(b) = invoke(w, "gl", InvokeBody::Raw(serde_json::to_vec(&env).unwrap())).expect("gl") else { panic!("raw") };
    let a: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(a["ok"], true, "{what} → {a}");
    a["result"].clone()
}

fn shell_op(w: &WebviewWindow<MockRuntime>, op: &str, args: Value) -> Result<Value, Value> {
    match invoke(w, "shell", InvokeBody::Json(json!({"op": op, "args": args})))? {
        InvokeResponseBody::Json(j) => Ok(serde_json::from_str(&j).unwrap()),
        _ => panic!("json"),
    }
}

fn png(r: u8, w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([r, (x * 3) as u8, (y * 5) as u8]));
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

#[test]
fn the_promises_of_a_drag_are_written_by_a_receiver_under_their_names_with_their_bytes() {
    let root: PathBuf = std::env::temp_dir().join("gl-shell-tests").join(format!("macdrag-{}", gleanash_store::new_id()));
    let (profile, lib, input, out) = (root.join("profile"), root.join("lib"), root.join("in"), root.join("receiver"));
    for d in [&profile, &root.join("app"), &input] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::env::set_var("GLEANASH_APPDATA", &profile);
    std::env::set_var("GLEANASH_TEST_CONTROL", "1");
    let shell = Shell::new(root.join("app"), Args::default(), false, false);
    assert!(shell.test, "a test run");
    let pool = Pool::start(shell.clone());
    let app = app::builder(tauri::test::mock_builder(), shell.clone(), pool).build(mock_context(noop_assets())).unwrap();
    let w = WebviewWindowBuilder::new(&app, app::MAIN, Default::default()).build().unwrap();
    shell.grants.grant(&lib);
    shell.grants.grant(&root);
    gl(&w, json!({"v": 1, "id": 1, "cmd": "create", "dir": lib, "name": "Drag", "password": "correct horse battery"}));

    // A picture, a 3 MB file in many segments with a name that takes care (space, Hangul), and a text file.
    let big: Vec<u8> = (0..3_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    let files: [(&str, Vec<u8>); 3] = [("cat.png", png(40, 300, 200)), ("큰 파일 final.bin", big), ("note.txt", "hello 안녕\n".as_bytes().to_vec())];
    let ids: Vec<String> = files
        .iter()
        .map(|(name, bytes)| {
            let p: &Path = &input.join(name);
            std::fs::write(p, bytes).unwrap();
            gl(&w, json!({"cmd": "add", "path": p})).as_str().unwrap().to_string()
        })
        .collect();
    // A link: an address only, no file.
    let link = shell.control.session().unwrap().add_address("https://example.com/post?a=1&b=2", None).unwrap();
    let mut all = ids.clone();
    all.push(link.id.clone());

    // Pointer down: nothing is decrypted ahead (file promises), but the page is told how many files go.
    assert_eq!(shell_op(&w, "prepare_drag", json!({"ids": all})).unwrap(), json!(4));
    assert_eq!(gl(&w, json!({"cmd": "plain_copies"}))["copies"], json!([]), "no copy before the receiver asks");

    // The receiver chooses `out` and asks for every file.
    let r = shell_op(&w, "test_drag_drop", json!({"ids": all, "dir": out})).unwrap();
    let rows = r["files"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{r}");
    let mut names: Vec<String> = rows.iter().map(|f| Path::new(f["path"].as_str().unwrap()).file_name().unwrap().to_string_lossy().into_owned()).collect();
    names.sort();
    let webloc = names.iter().find(|n| n.ends_with(".webloc")).cloned().expect("the link is a .webloc");
    let mut want: Vec<String> = files.iter().map(|(n, _)| n.to_string()).chain([webloc.clone()]).collect();
    want.sort();
    assert_eq!(names, want, "the original names (the link's with .webloc)");
    for (name, bytes) in &files {
        assert!(std::fs::read(out.join(name)).unwrap() == *bytes, "{name}: the original's bytes");
    }
    // What a receiver sees: the promise on the pasteboard (every item), and for the link also its address as `public.url`.
    for f in rows {
        let types: Vec<&str> = f["types"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        assert!(types.iter().any(|t| t.contains("promise")), "a file promise type: {types:?}");
        let is_link = f["path"].as_str().unwrap().ends_with(".webloc");
        assert_eq!(types.contains(&"public.url"), is_link, "{types:?}");
        assert_eq!(f["url"], if is_link { json!("https://example.com/post?a=1&b=2") } else { Value::Null });
    }
    let text = std::fs::read_to_string(out.join(&webloc)).unwrap();
    assert!(text.contains("<key>URL</key>") && text.contains("<string>https://example.com/post?a=1&amp;b=2</string>"), "{text}");
    // And still no copy of ours: the files went straight to the receiver.
    assert_eq!(gl(&w, json!({"cmd": "plain_copies"}))["copies"], json!([]));

    // A second drop of the same items into the same folder: the names are taken, so the receiver's rule numbers them.
    let again = shell_op(&w, "test_drag_drop", json!({"ids": ids, "dir": out})).unwrap();
    assert_eq!(again["files"].as_array().unwrap().len(), 3, "{again}");
    for (name, bytes) in &files {
        let (stem, ext) = name.rsplit_once('.').unwrap();
        assert!(std::fs::read(out.join(format!("{stem} 2.{ext}"))).unwrap() == *bytes, "{name} 2: written again under the next free name");
    }
    shell.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
