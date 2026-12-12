//! Assembles the pages the program embeds (`dist/`, not in git) and runs
//! tauri-build (Windows resource with the icon, the capability file, the
//! app's command permissions).
//!
//! `dist/` = the web app as built by `node web/build.mjs` (`web/dist`, the real
//! UI, served at `/`) + this crate's diagnostic page (`dev/`, served at
//! `/dev/`). Without a web build there is a placeholder `index.html`, so the
//! shell always builds. Everything is embedded in the executable (see
//! README.md: one file, the pages always match the program).
use std::path::Path;

fn copy_dir(from: &Path, to: &Path) {
    let Ok(rd) = std::fs::read_dir(from) else { return };
    std::fs::create_dir_all(to).expect("dist folder");
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        // The service worker and the deploy headers belong to the hosted web
        // app; a page served by the shell must not register a worker.
        if name == "sw.js" || name == "_headers" {
            continue;
        }
        // The Go demo's pictures (`web/demo/`) are for the hosted web app; the desktop has its own demo (src/demo.rs).
        if name == "demo" && p.is_dir() {
            continue;
        }
        if p.is_dir() {
            copy_dir(&p, &to.join(&name));
        } else {
            std::fs::copy(&p, to.join(&name)).expect("copy page file");
        }
    }
}

fn main() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let web = here.join("../web/dist");
    let dev = here.join("dev");
    let dist = here.join("dist");
    println!("cargo:rerun-if-changed=../web/dist");
    println!("cargo:rerun-if-changed=dev");
    println!("cargo:rerun-if-changed=capabilities");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=windows-app-manifest.xml");
    println!("cargo:rerun-if-changed=../packaging/icon/icon.ico");
    let _ = std::fs::remove_dir_all(&dist);
    std::fs::create_dir_all(&dist).expect("dist folder");
    if web.join("index.html").exists() {
        copy_dir(&web, &dist);
    } else {
        std::fs::write(
            dist.join("index.html"),
            "<!doctype html><meta charset=utf-8><title>Gleanash</title><p>No web build (node web/build.mjs). <a href=\"/dev/index.html\">Diagnostic page</a>",
        )
        .expect("placeholder page");
    }
    copy_dir(&dev, &dist.join("dev"));

    let attrs = tauri_build::Attributes::new()
        .windows_attributes(tauri_build::WindowsAttributes::new().window_icon_path("../packaging/icon/icon.ico").app_manifest(include_str!("windows-app-manifest.xml")))
        // The only commands the page may call (capabilities/main.json).
        .app_manifest(tauri_build::AppManifest::new().commands(&["gl", "gl_json", "shell"]));
    tauri_build::try_build(attrs).expect("tauri-build");
}
