//! For iOS: assembles the page the app embeds (`dist/`, not in git: the web app as built by `node web/build.mjs`, without
//! what only the hosted one uses) and runs tauri-build (the capability file, the app's command permissions). For any
//! other target the crate has no Tauri in it and there is nothing to do.
use std::path::Path;

fn copy_dir(from: &Path, to: &Path) {
    let Ok(rd) = std::fs::read_dir(from) else { return };
    std::fs::create_dir_all(to).expect("dist folder");
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        // The service worker, the deploy headers and the install manifests belong to the hosted web app, and so do the
        // pictures of its demo (`demo/`: this app has the backend's own, src/demo.rs).
        let hosted = name.to_str().is_some_and(|n| n == "sw.js" || n == "_headers" || n == "robots.txt" || n.ends_with(".webmanifest") || (n == "demo" && p.is_dir()));
        if hosted {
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
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let web = here.join("../web/dist");
    let dist = here.join("dist");
    println!("cargo:rerun-if-changed=../web/dist");
    println!("cargo:rerun-if-changed=capabilities");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let _ = std::fs::remove_dir_all(&dist);
    std::fs::create_dir_all(&dist).expect("dist folder");
    if web.join("index.html").exists() {
        copy_dir(&web, &dist);
    } else {
        std::fs::write(dist.join("index.html"), "<!doctype html><meta charset=utf-8><title>Gleanash</title><p>No web build (node web/build.mjs).").expect("placeholder page");
    }
    // The only commands the page may call (capabilities/main.json).
    let attrs = tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&["gl", "shell", "stage"]));
    tauri_build::try_build(attrs).expect("tauri-build");
}
