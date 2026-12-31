//! The deleting of "erase Gleanash from this PC" (erase.rs) and the sweep of decrypted temp files
//! (`backend::sweep_plain_in`) on temporary folders. The whole flow (helper process, exe, app data) is
//! `web/tests/erase_e2e.mjs`.

use super::*;

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join("gleanash-erase-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    fn file(&self, rel: &str) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        p
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_file_a_folder_and_nothing_are_all_removed_without_complaint() {
    let t = Tmp::new("remove");
    let f = t.file("a.txt");
    let d = t.file("dir/sub/b.txt");
    assert!(remove_path(&f).is_ok() && !f.exists());
    assert!(remove_path(&t.0.join("dir")).is_ok() && !d.exists());
    assert!(remove_path(&t.0.join("never-there")).is_ok(), "a path that is not there is fine");
}

#[test]
fn run_deletes_every_part_of_the_plan() {
    let t = Tmp::new("run");
    let exe = t.0.join("bin").join("gleanash.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"exe").unwrap();
    for s in [".new", ".new.part", ".old", ".bad"] {
        std::fs::write(crate::update::suffixed(&exe, s), b"x").unwrap();
    }
    let plan = Plan {
        app_dir: t.0.join("app"),
        local_dir: Some(t.0.join("local")),
        temp_dirs: vec![t.0.join("tmp-open"), t.0.join("tmp-copy")],
        exe_files: exe_files(&exe),
    };
    t.file("app/config.json");
    t.file("app/keys/abc.bin");
    t.file("app/devices/d.json");
    t.file("local/WebView2-beta/Default/x");
    t.file("tmp-open/id/photo.png");
    t.file("tmp-copy/id/photo.png");
    let keep = t.file("library/library.json");
    let left = run(&plan);
    assert!(left.is_empty(), "{left:?}");
    for p in [&plan.app_dir, plan.local_dir.as_ref().unwrap(), &plan.temp_dirs[0], &plan.temp_dirs[1]] {
        assert!(!p.exists(), "{}", p.display());
    }
    for p in &plan.exe_files {
        assert!(!p.exists(), "{}", p.display());
    }
    assert!(keep.exists(), "the library folder is not part of the helper's plan");
    // A second run finds nothing and says nothing.
    assert!(run(&plan).is_empty());
}

#[test]
fn the_exe_files_are_the_exe_and_what_the_update_puts_next_to_it() {
    // (`\` is no separator off Windows: the path has to be of the platform's own form.)
    let exe = if cfg!(windows) { "C:\\x\\gleanash.exe" } else { "/x/gleanash.exe" };
    let names: Vec<String> = exe_files(Path::new(exe)).iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
    assert_eq!(names, ["gleanash.exe", "gleanash.exe.new", "gleanash.exe.new.part", "gleanash.exe.old", "gleanash.exe.bad"]);
}

// (There is no helper on the Mac.)
#[cfg(not(target_os = "macos"))]
#[test]
fn only_an_exe_of_this_program_is_deleted_on_the_command_line() {
    // A relative or foreign path is refused before anything is touched.
    let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(helper_main(&argv(&["--erase"])), 64, "no pid");
    assert_eq!(helper_main(&argv(&["--erase", "x"])), 64, "not a pid");
    assert_eq!(helper_main(&argv(&["--erase", "4294967295", "--erase-exe", "C:\\Windows\\System32\\cmd.exe"])), 64);
    assert_eq!(helper_main(&argv(&["--erase", "4294967295", "--erase-exe", "gleanash.exe"])), 64, "relative");
    assert!(looks_like_exe(Path::new(if cfg!(windows) { "C:\\Apps\\Gleanash.exe" } else { "/apps/gleanash.exe" })) || !cfg!(windows));
    assert!(!looks_like_exe(Path::new("C:\\Apps\\notes.txt")));
}

#[cfg(windows)]
#[test]
fn a_file_another_program_holds_open_is_reported_and_the_rest_still_goes() {
    use std::os::windows::fs::OpenOptionsExt;
    let t = Tmp::new("held");
    let held = t.file("app/held.bin");
    let other = t.file("local/other.bin");
    // share_mode(0): nobody may delete or open it while this handle lives (a window or a scanner would do the same).
    let _h = std::fs::OpenOptions::new().read(true).share_mode(0).open(&held).unwrap();
    let plan = Plan { app_dir: t.0.join("app"), local_dir: Some(t.0.join("local")), temp_dirs: vec![], exe_files: vec![] };
    let left = run(&plan);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("app"), "{left:?}");
    assert!(!other.exists(), "one stuck path does not stop the others");
}

#[test]
fn the_size_count_stops_at_its_budget() {
    let t = Tmp::new("size");
    for i in 0..10 {
        t.file(&format!("lib/f{i}"));
    }
    assert_eq!(dir_size(&t.0.join("lib"), 100), (10, true));
    let (_, complete) = dir_size(&t.0.join("lib"), 5);
    assert!(!complete);
}

/// "Erase from this PC" asks first what there is to delete: the library folder and its size,
/// and, without a sync engine, "unknown" for what the other devices hold (never "safe"). (Here, not in
/// `control_tests.rs`, which other work appends to.)
#[test]
fn erase_info_names_the_library_folder_and_its_size() {
    use crate::control::{Control, Options};
    use serde_json::json;
    let t = Tmp::new("erase-info");
    std::fs::create_dir_all(t.0.join("app")).unwrap();
    let c = Control::owned(Options { app: t.0.join("app"), sync: false, dpapi: false, relay: None, roles: false });
    let ask = |v: serde_json::Value| c.handle_value(v).unwrap_or_else(|e| panic!("{e:?}"));
    let none = ask(json!({"cmd": "erase_info"}));
    assert!(none["library_dir"].is_null() && none["open"] == false && none["items"] == 0, "{none}");
    let dir = t.0.join("lib");
    ask(json!({"cmd": "create", "dir": dir, "name": "Erase info", "password": "password1"}));
    let pic = t.0.join("a.png");
    let img = image::RgbImage::from_fn(200, 100, |x, y| image::Rgb([10, (x * 3) as u8, (y * 5) as u8]));
    img.save(&pic).unwrap();
    ask(json!({"cmd": "add", "path": pic}));
    let v = ask(json!({"cmd": "erase_info"}));
    assert_eq!(Path::new(v["library_dir"].as_str().unwrap()), dir.as_path(), "{v}");
    assert!(v["library_bytes"].as_u64().unwrap() > 0 && v["library_bytes_complete"] == true, "{v}");
    assert_eq!(v["library_name"], "Erase info");
    assert_eq!(v["open"], true);
    assert!(v["sole_archive"].is_null() && v["local_only"].is_null(), "no engine: unknown, not safe: {v}");
    c.shutdown();
}
