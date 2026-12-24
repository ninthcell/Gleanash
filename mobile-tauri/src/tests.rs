use super::*;
use std::sync::atomic::AtomicBool;

pub(crate) struct Tmp(pub PathBuf);

impl Tmp {
    pub fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join("gl-mobile-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        for _ in 0..30 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

pub(crate) const PASSWORD: &str = "correct horse battery";

/// The shell of a phone whose files are under `t` (no sync, no Keychain).
pub(crate) fn phone(t: &Tmp) -> Arc<Shell> {
    Shell::new(t.0.join("app"), &t.0.join("tmp"), false, false)
}

pub(crate) fn ask(s: &Shell, v: Value) -> Result<Value, String> {
    let a: Value = serde_json::from_slice(&s.call(&serde_json::to_vec(&v).unwrap())).unwrap();
    if a["ok"] == true {
        Ok(a["result"].clone())
    } else {
        Err(a["code"].as_str().unwrap_or_default().to_string())
    }
}

pub(crate) fn ok(s: &Shell, v: Value) -> Value {
    ask(s, v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"))
}

pub(crate) fn create(s: &Shell) {
    ok(s, json!({"cmd": "create", "name": "Phone", "password": PASSWORD}));
}

/// A small picture no other `n` gives.
pub(crate) fn bmp(n: u8) -> Vec<u8> {
    let (w, h) = (8u32, 8u32);
    let mut b = b"BM".to_vec();
    let size = 54 + w * h * 3;
    b.extend(size.to_le_bytes());
    b.extend([0; 4]);
    b.extend(54u32.to_le_bytes());
    b.extend(40u32.to_le_bytes());
    b.extend(w.to_le_bytes());
    b.extend(h.to_le_bytes());
    b.extend([1, 0, 24, 0]);
    b.extend([0; 24]);
    b.extend((0..w * h).flat_map(|i| [n, i as u8, (i * 3) as u8]));
    b
}

pub(crate) fn list(s: &Shell) -> Vec<Value> {
    ok(s, json!({"cmd": "list", "query": {"view": "all"}}))["items"].as_array().unwrap().clone()
}

#[test]
fn the_page_may_use_the_phones_commands_and_no_others() {
    let t = Tmp::new("commands");
    let s = phone(&t);
    // Every name on the list is one of the dispatcher's (a wrong one would answer `unknown_command` for good).
    for c in COMMANDS.iter().filter(|c| !matches!(**c, "forget" | "demo" | "create" | "join" | "open")) {
        assert_ne!(ask(&s, json!({"cmd": c})), Err("unknown_command".into()), "{c}");
    }
    let file = t.0.join("a.bmp");
    std::fs::write(&file, bmp(1)).unwrap();
    create(&s);
    for v in [
        json!({"cmd": "add", "path": file}),
        json!({"cmd": "export", "ids": [], "dir": t.0}),
        json!({"cmd": "set_backup", "dest": t.0, "every": "day"}),
        json!({"cmd": "eagle_probe", "path": t.0}),
        json!({"cmd": "folder_import", "path": t.0}),
        json!({"cmd": "read", "item": "x", "which": "original"}),
        json!({"cmd": "copy", "ids": []}),
        json!({"cmd": "erase"}),
        json!({"cmd": "quit"}),
        json!({"cmd": "update_check"}),
        json!({}),
        json!([]),
    ] {
        assert_eq!(ask(&s, v.clone()), Err("unknown_command".into()), "{v}");
    }
    // `upload` takes tokens: a path of the page's is not looked at.
    let r = ok(&s, json!({"cmd": "upload", "paths": [file]}));
    assert!(r["ids"].is_null() && list(&s).is_empty(), "{r}");
    assert_eq!(ask(&s, json!({"cmd": "upload", "files": [file]})), Err("not_chosen".into()));
    // A desktop's settings are left alone, the phone's are set.
    let r = ok(&s, json!({"cmd": "set_settings", "lang": "ja", "keep_running": false, "autostart": true, "drag_keep_dir": t.0}));
    assert_eq!((&r["lang"], &r["keep_running"], &r["drag_keep_dir"]), (&json!("ja"), &json!(true), &Value::Null), "{r}");
}

#[test]
fn a_scrapbook_is_made_opened_and_taken_off_without_naming_a_folder() {
    let t = Tmp::new("life");
    let s = phone(&t);
    assert_eq!(ok(&s, json!({"cmd": "status"}))["exists"], false);
    assert_eq!(ask(&s, json!({"cmd": "open"})), Err("no_library".into()));
    // What an attempt that was cut short left is no obstacle.
    std::fs::create_dir_all(t.0.join("app").join(LIBRARY).join("half")).unwrap();
    // A folder the page names is not used.
    ok(&s, json!({"cmd": "create", "dir": t.0.join("elsewhere"), "name": "Phone", "password": PASSWORD, "role": "cache"}));
    assert!(!t.0.join("elsewhere").exists() && !t.0.join("app").join(LIBRARY).join("half").exists());
    let st = ok(&s, json!({"cmd": "status"}));
    assert_eq!((&st["exists"], &st["state"]), (&json!(true), &json!("open")));
    let devices = ok(&s, json!({"cmd": "devices"}));
    assert_eq!(devices[0]["role"], "cache", "{devices}");
    // The start has opened it already when the page asks.
    ok(&s, json!({"cmd": "open"}));
    s.shutdown();

    let s = phone(&t);
    assert_eq!(ok(&s, json!({"cmd": "status"}))["exists"], true);
    // (no Keychain in this test: the password is asked)
    assert_eq!(ask(&s, json!({"cmd": "open"})), Err("password_needed".into()));
    assert_eq!(ask(&s, json!({"cmd": "open", "password": "wrong password"})), Err("wrong_password".into()));
    assert_eq!(ask(&s, json!({"cmd": "create", "name": "Other", "password": PASSWORD})), Err("bad_request".into()), "one scrapbook per device");
    ok(&s, json!({"cmd": "open", "password": PASSWORD}));
    ok(&s, json!({"cmd": "forget"}));
    let st = ok(&s, json!({"cmd": "status"}));
    assert_eq!((&st["exists"], &st["state"]), (&json!(false), &json!("closed")));
    create(&s);
    s.shutdown();
}

#[test]
fn a_scrapbook_that_waits_for_its_password_can_be_taken_off() {
    let t = Tmp::new("locked");
    let s = phone(&t);
    create(&s);
    s.shutdown();
    let s = phone(&t);
    assert_eq!(ask(&s, json!({"cmd": "open"})), Err("password_needed".into()));
    ok(&s, json!({"cmd": "forget"}));
    let st = ok(&s, json!({"cmd": "status"}));
    assert_eq!((&st["exists"], &st["state"]), (&json!(false), &json!("closed")));
    create(&s);
    s.shutdown();
}

#[test]
fn a_file_of_the_page_is_added_by_its_token_and_leaves_no_copy() {
    let t = Tmp::new("upload");
    let s = phone(&t);
    create(&s);
    let b = bmp(7);
    let token = s.stage.begin("고양이.bmp").unwrap();
    s.stage.append(&token, 0, &b[..100]).unwrap();
    s.stage.append(&token, 100, &b[100..]).unwrap();
    let path = s.stage.take(&token).unwrap();
    let r = ok(&s, json!({"cmd": "upload", "files": [token]}));
    assert_eq!(r["ids"].as_array().unwrap().len(), 1, "{r}");
    assert!(!path.exists());
    let items = list(&s);
    assert_eq!((items.len(), &items[0]["name"], &items[0]["width"]), (1, &json!("고양이"), &json!(8)));
    s.shutdown();
}

#[test]
fn the_background_puts_the_scrapbook_down_and_the_way_back_cuts_it_short() {
    let t = Tmp::new("rest");
    let s = phone(&t);
    // With no scrapbook open there is nothing to do.
    s.rest(Duration::from_secs(20), &|| false);
    create(&s);
    let resting = || s.control.session().unwrap().store().is_resting();
    s.rest(Duration::from_secs(20), &|| false);
    assert!(resting());
    s.wake();
    ok(&s, json!({"cmd": "folder", "name": "after"}));
    assert!(!resting(), "a change takes the mark back");
    // `hurry`: the system gives no more time.
    let t0 = Instant::now();
    s.rest(Duration::from_secs(20), &|| true);
    assert!(resting() && t0.elapsed() < QUIET);
    s.wake();
    ok(&s, json!({"cmd": "folder", "name": "again"}));
    // The app comes back while the other devices are still served.
    let left = Arc::new(AtomicBool::new(false));
    let (s2, l2) = (s.clone(), left.clone());
    let h = std::thread::spawn(move || {
        s2.rest(Duration::from_secs(60), &|| false);
        l2.store(true, Ordering::SeqCst);
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(!left.load(Ordering::SeqCst));
    s.wake();
    h.join().unwrap();
    assert!(!resting(), "the way back wins");
    s.shutdown();
}
