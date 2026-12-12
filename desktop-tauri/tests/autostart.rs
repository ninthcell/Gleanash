//! Start with Windows follows the saved setting and current executable path.
//! The test writes and removes only `GleanashTest-<pid>`.
//! Own test binary: the environment variables are process-wide.

// Windows only: the Run key. (The Mac's login item is not covered here.)
#![cfg(windows)]

use glshell::{win, Args, Shell};

#[test]
fn run_entry_rules() {
    let base = std::env::temp_dir().join(format!("gl-shell-autostart-{}", std::process::id()));
    std::fs::create_dir_all(base.join("app")).unwrap();
    std::env::set_var("GLEANASH_APPDATA", &base);
    std::env::remove_var("GLEANASH_TEST_RUN_VALUE");
    assert_eq!(win::run_value(), None, "a separate profile never names the real value");
    assert!(!win::migrate_autostart().unwrap(), "a separate profile skips startup migration");
    std::env::set_var("GLEANASH_TEST_RUN_VALUE", "NotATestName");
    assert_eq!(win::run_value(), None);
    let name = format!("GleanashTest-{}", std::process::id());
    std::env::set_var("GLEANASH_TEST_RUN_VALUE", &name);
    assert_eq!(win::run_value().as_deref(), Some(name.as_str()));
    let want = win::run_command().unwrap();
    assert!(want.ends_with("\" --background"));

    let s = Shell::new(base.join("app"), Args::default(), false, false);
    // A fresh install: nothing written before a library was opened.
    s.autostart_follow(false);
    assert_eq!(win::run_entry(&name), None);
    // The person turns it on before any library: written (they chose).
    s.set_autostart(true).unwrap();
    assert_eq!(win::run_entry(&name), Some(want.clone()));
    // The program moved: the next start repairs the entry.
    win::autostart_apply(false).unwrap();
    assert_eq!(win::run_entry(&name), None);
    s.autostart_follow(false);
    assert_eq!(win::run_entry(&name), Some(want.clone()), "armed: follows the setting at start");
    // Off: removed. Settings survive a restart.
    s.set_autostart(false).unwrap();
    assert_eq!(win::run_entry(&name), None);
    let again = Shell::new(base.join("app"), Args::default(), false, false);
    let p = again.prefs.lock().unwrap().clone();
    assert!(p.autostart_armed && !p.autostart);
    // `set_settings {autostart}` updates the shell preferences.
    let (a, _) = again.call_value(serde_json::json!({"cmd": "set_settings", "autostart": true}));
    assert_eq!(a["result"]["autostart"], true, "{a}");
    assert_eq!(win::run_entry(&name), Some(want));
    let (a, _) = again.call_value(serde_json::json!({"cmd": "set_settings", "autostart": false}));
    assert_eq!(a["result"]["autostart"], false);
    assert_eq!(win::run_entry(&name), None);

    // A first library open arms a fresh profile's entry (here: off → stays absent).
    let base2 = base.join("fresh");
    std::fs::create_dir_all(&base2).unwrap();
    let f = Shell::new(base2.clone(), Args::default(), false, false);
    f.autostart_follow(true);
    assert!(f.prefs.lock().unwrap().autostart_armed);
    assert_eq!(win::run_entry(&name), None, "a clean profile starts with Windows only when the person turns it on");
    let _ = win::autostart_apply(false);
    let _ = std::fs::remove_dir_all(&base);
}
