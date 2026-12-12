//! Gleanash desktop: the web UI in a WebView2 window over the Rust backend.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use glshell::{app, proto::Pool, Args, Shell};

fn main() {
    // The owner's check of a published release (docs/DESKTOP_UPDATE.md §5-1): prints and ends, opens no window and no profile.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // (None of the three helpers below exists in the Mac build: the App Store updates the app, and the erase needs no
    // helper there)
    #[cfg(not(target_os = "macos"))]
    if let Some(i) = argv.iter().position(|a| a == "--check-update") {
        gleanash::update::attach_parent_console();
        let Some(url) = argv.get(i + 1) else {
            eprintln!("Gleanash --check-update <manifest address>");
            std::process::exit(64);
        };
        std::process::exit(gleanash::update::check_url_cli(url, &mut std::io::stdout()));
    }
    // The watcher of an exe swap (docs/DESKTOP_UPDATE.md §3 B step 4): runs as `<exe>.old`, before Tauri, the
    // single-instance check and the profile, so it cannot collide with the new copy it starts.
    #[cfg(not(target_os = "macos"))]
    if argv.iter().any(|a| a == "--update-watch") {
        std::process::exit(gleanash::update_swap::watch_main(&argv));
    }
    // The helper of "erase Gleanash from this PC": same place, same reasons.
    #[cfg(not(target_os = "macos"))]
    if argv.iter().any(|a| a == gleanash::erase::ARG) {
        std::process::exit(gleanash::erase::helper_main(&argv));
    }
    gleanash::update::set_exe_version(env!("CARGO_PKG_VERSION"));
    let mut args = Args::parse(std::env::args().skip(1));
    args.test_defaults();
    // macOS: `SMAppService` starts the app without `--background`; a start right after the log-in with the login item on is taken
    // as the login item's (src/mac.rs "was this start the login item's?"): no window, the menu bar icon. The second-start
    // forwarding below says `--background` too, so a login item that meets a running app does not raise its window.
    #[cfg(target_os = "macos")]
    let argv = if !args.background && !args.quit && glshell::mac::started_at_login() {
        args.background = true;
        argv.iter().cloned().chain(["--background".to_string()]).collect()
    } else {
        argv
    };
    if std::env::args().any(|a| a == "-h" || a == "--help") {
        println!("Gleanash [--background] [--library DIR [--password PW] [--create NAME | --join CODE]] [--relay URL] [--demo] [--page dev|app] [--no-sync] [--quit]");
        return;
    }
    let Some(app_dir) = gleanash::dpapi::app_dir() else {
        eprintln!("no app data folder");
        std::process::exit(2);
    };
    // Use the profile's language, falling back to the system language.
    let lang = std::fs::read(app_dir.join("config.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["lang"].as_str().map(String::from)).unwrap_or_default();
    gleanash::i18n::set_lang(gleanash::i18n::Lang::from_code(&lang).unwrap_or_else(gleanash::i18n::system_lang));

    // No WebView2 Runtime (some Windows 10 PCs): say so and offer Microsoft's download instead of a start
    // that sits in the tray with no window. Before the profile is touched; a sign-in start (tray only) goes on.
    let window_wanted = !args.background && !args.quit;
    if glshell::runtime::at_start(glshell::runtime::webview2_version().as_deref(), window_wanted) == glshell::runtime::Start::TellAndExit {
        glshell::runtime::tell_missing();
        std::process::exit(3);
    }

    // One running copy per profile. The Mac does it itself (the sandbox refuses the plugin's socket: src/instance.rs).
    // This is the ONE entry: The `--mcp` start (an agent's own start next to the running app) must
    // skip this call (`if argv.iter().any(|a| a == "--mcp") { None } else { … }`), nothing else changes. Before
    // `Shell::new`, so a second start ends before it touches the profile.
    #[cfg(target_os = "macos")]
    let mut mac_first = match glshell::instance::gate(&app_dir, &argv) {
        glshell::instance::Gate::First(f) => f,
        glshell::instance::Gate::Forwarded => std::process::exit(0),
        glshell::instance::Gate::Busy(m) => {
            eprintln!("gleanash-desktop: {m}");
            std::process::exit(75);
        }
    };

    let shell = Shell::new(app_dir, args.clone(), !args.no_sync, true);
    shell.mark("process_start", serde_json::json!({}));
    let pool = Pool::start(shell.clone());

    let mut ctx = tauri::generate_context!();
    // One running copy per profile, including isolated test profiles.
    if let Some(p) = glshell::profile() {
        let mut h: u64 = 1469598103934665603;
        for b in p.to_string_lossy().to_lowercase().bytes() {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
        ctx.config_mut().identifier = format!("{}.p{h:016x}", ctx.config().identifier);
    }

    let builder = app::builder(tauri::Builder::default(), shell.clone(), pool);
    // Windows: the plugin, first, so a second copy exits before doing anything else. The Mac: `instance::gate` above.
    #[cfg(not(target_os = "macos"))]
    let builder = {
        let s2 = shell.clone();
        builder.plugin(tauri_plugin_single_instance::init(move |app, argv, _cwd| on_second_start(&s2, app, &argv)))
    };
    let built = builder
        .setup(|app| {
            app::setup(app.handle())?;
            Ok(())
        })
        .build(ctx);
    let app = match built {
        Ok(a) => a,
        Err(e) => {
            eprintln!("gleanash-desktop: {e}");
            shell.shutdown();
            std::process::exit(1);
        }
    };
    // The first copy on the Mac now answers second starts (`--quit`, `--background`, a plain start).
    #[cfg(target_os = "macos")]
    if let Some(l) = mac_first.listener.take() {
        let (s2, h) = (shell.clone(), app.handle().clone());
        l.serve(move |argv| on_second_start(&s2, &h, &argv));
    }
    let s3 = shell.clone();
    app.run(move |app, ev| {
        // (only the Windows exit path and the Mac's Dock click below use the handle)
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = app;
        match ev {
            // macOS, after "erase from this Mac": the window is gone but its website data is still to be removed (that needs this
            // loop, `app::exit_clean`); the program ends by its own `exit(0)` after that.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::ExitRequested { code: None, api, .. } if s3.erased.load(std::sync::atomic::Ordering::SeqCst) && !s3.is_shut() => api.prevent_exit(),
            // The last window went (closed to the tray): keep running.
            tauri::RunEvent::ExitRequested { code: None, api, .. } if !s3.quitting.load(std::sync::atomic::Ordering::SeqCst) => api.prevent_exit(),
            // The Windows tray-only runtime can accept an explicit exit request
            // without delivering Exit. Close the library and release the Tauri
            // resources on the event-loop thread before ending the process.
            #[cfg(windows)]
            tauri::RunEvent::ExitRequested { code: Some(code), .. } if s3.quitting.load(std::sync::atomic::Ordering::SeqCst) => {
                s3.shutdown();
                app.cleanup_before_exit();
                std::process::exit(code);
            }
            // macOS: a click on the Dock icon (and a start of the app from Finder or Launchpad) with no window shows it again.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { has_visible_windows: false, .. } if !s3.quitting.load(std::sync::atomic::Ordering::SeqCst) => app::show_window(app),
            // Whatever way the loop ends, the library is closed cleanly (and a Mac erase finishes: nothing wrote the profile again).
            tauri::RunEvent::Exit => {
                s3.shutdown();
                s3.finish_erase();
            }
            _ => {}
        }
    });
}

/// What a second start asks of the running copy: `--quit` ends it cleanly, otherwise the window comes forward
/// (`--background`, a login start, leaves it as it is).
fn on_second_start<R: tauri::Runtime>(shell: &glshell::Shell, app: &tauri::AppHandle<R>, argv: &[String]) {
    shell.mark("second_instance", serde_json::json!({}));
    if argv.iter().any(|a| a == "--quit") {
        app::exit_clean(app);
    } else if !argv.iter().any(|a| a == "--background") {
        app::show_window(app);
    }
}
