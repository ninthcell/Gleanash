//! The page: where it is served from, where it may go, and what the shell tells it first.

/// Where the page is served from: the protocol's CORS answer names it, `/ipc`
/// asks for it as the `Origin`, and the window navigates nowhere else.
/// WebView2 serves custom protocols as `http://<scheme>.localhost`, WKWebView as `<scheme>://localhost`.
#[cfg(windows)]
pub const APP_ORIGIN: &str = "http://tauri.localhost";
#[cfg(not(windows))]
pub const APP_ORIGIN: &str = "tauri://localhost";
/// The scheme and host of [`APP_ORIGIN`] (the origin of a non-`http` scheme is opaque to `url`, so the window's
/// navigation check compares the two parts).
#[cfg(windows)]
pub const APP_SCHEME: &str = "http";
#[cfg(not(windows))]
pub const APP_SCHEME: &str = "tauri";
#[cfg(windows)]
pub const APP_HOST: &str = "tauri.localhost";
#[cfg(not(windows))]
pub const APP_HOST: &str = "localhost";
/// How the page names the protocol (previews `/p/<id>`, originals `/o/<id>`, `/ipc`); the shell hands this to the page
/// (`window.__GL_BASE__`, [`init_script`]).
#[cfg(windows)]
pub const BASE: &str = "http://gl.localhost";
#[cfg(not(windows))]
pub const BASE: &str = "gl://localhost";

/// Where the app window may navigate: the origin of the embedded pages
/// ([`APP_ORIGIN`]), scheme, host and port exactly. Tauri's own check of
/// who may call a command (`is_local_url`, 2.13) compares scheme and domain
/// only: a page at `http://tauri.localhost:<port>` is trusted like the app's.
/// Today the embedded pages answer there too (wry serves every `http://tauri.*`
/// URL itself), not a server on this computer; this check does not rest on that.
/// (macOS and iOS: `tauri://localhost`, no port.)
pub fn may_navigate(u: &url::Url) -> bool {
    // Scheme, host and port (none: the default one is dropped by the parser). Not `Url::origin`: a non-`http` scheme
    // (`tauri://` on macOS) has an opaque one, and a `blob:` URL has the origin of the URL inside it.
    u.scheme() == APP_SCHEME && u.host_str() == Some(APP_HOST) && u.port().is_none()
}

/// The address of a new-window request that may go to the default browser: `https://`, and what a record's address
/// must be (`backend::check_web`).
pub fn browser_address(url: &str) -> Option<&str> {
    (url.starts_with("https://") && gleanash::backend::check_web(url).is_ok()).then_some(url)
}

/// Tauri's `freezePrototype` for the app's own page only. The webview runs initialization scripts in every frame, and a
/// frozen `Object.prototype` breaks the other sites' players of link items (a black YouTube player, an X post that
/// never says its height), so the setting is off in tauri.conf.json and the top frame freezes here.
pub const FREEZE_PROTOTYPE: &str = "if (window === window.top) Object.freeze(Object.prototype);";

/// The platform the page is told it runs on (`window.__GL_PLATFORM__`; web/js/1g-tauri.js `GL_PLATFORM`): the page lays out
/// its window frame and writes its shortcuts by it, and on a phone it takes the phone layout.
pub const PLATFORM: &str = if cfg!(target_os = "macos") {
    "mac"
} else if cfg!(windows) {
    "win"
} else if cfg!(target_os = "ios") {
    "ios"
} else {
    "other"
};

/// What the shell tells the page before its own scripts run: where the protocol is (`http://gl.localhost` on Windows,
/// `gl://localhost` on macOS and iOS; web/js/1g-tauri.js `GL_BASE`) and which platform it is ([`PLATFORM`]). Run before
/// [`FREEZE_PROTOTYPE`].
pub fn init_script() -> String {
    format!(
        "if (window === window.top) {{ window.__GL_BASE__ = {}; window.__GL_PLATFORM__ = {}; }}",
        serde_json::to_string(BASE).unwrap(),
        serde_json::to_string(PLATFORM).unwrap()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_told_where_the_protocol_is() {
        let s = init_script();
        assert!(s.contains(&format!("window.__GL_BASE__ = \"{BASE}\";")), "{s}");
        assert!(s.contains(&format!("window.__GL_PLATFORM__ = \"{PLATFORM}\";")), "{s}");
        #[cfg(windows)]
        assert_eq!(PLATFORM, "win");
        #[cfg(target_os = "macos")]
        assert_eq!(PLATFORM, "mac");
        // The two values the page and the origin check rest on.
        #[cfg(windows)]
        assert_eq!((APP_ORIGIN, BASE), ("http://tauri.localhost", "http://gl.localhost"));
        #[cfg(not(windows))]
        assert_eq!((APP_ORIGIN, BASE), ("tauri://localhost", "gl://localhost"));
    }

    #[test]
    fn the_window_navigates_only_within_the_app_origin() {
        let may = |u: &str| may_navigate(&u.parse().unwrap());
        #[cfg(windows)]
        for u in ["http://tauri.localhost/", "http://tauri.localhost/index.html", "http://tauri.localhost/dev/index.html?x=1#y", "http://tauri.localhost:80/", "HTTP://TAURI.LOCALHOST/"] {
            assert!(may(u), "{u}");
        }
        // WKWebView serves the page from `tauri://localhost`.
        #[cfg(not(windows))]
        for u in ["tauri://localhost/", "tauri://localhost/index.html", "tauri://localhost/dev/index.html?x=1#y"] {
            assert!(may(u), "{u}");
        }
        // The other platform's origin is no origin of this one.
        assert!(!may(if cfg!(windows) { "tauri://localhost/" } else { "http://tauri.localhost/" }));
        for u in [
            // Another port or scheme of the same host.
            "http://tauri.localhost:8080/",
            "http://tauri.localhost:443/",
            "https://tauri.localhost/",
            "ws://tauri.localhost/",
            "ftp://tauri.localhost/",
            "tauri://tauri.localhost/",
            // Other hosts, the protocol's own origin among them.
            "http://gl.localhost/o/x",
            "gl://localhost/o/x",
            "http://ipc.localhost/",
            "http://localhost/",
            "http://tauri.localhost./",
            "http://tauri.localhost.example.com/",
            "http://tauri.localhost@example.com/",
            "tauri://localhost:8080/",
            "tauri://localhost.example.com/",
            "tauri://localhost@example.com/",
            "tauri+x://localhost/",
            "https://example.com/",
            // No origin of their own.
            "blob:http://tauri.localhost/4b0c",
            "blob:tauri://localhost/4b0c",
            "data:text/html,x",
            "about:blank",
            "file:///C:/x.html",
        ] {
            assert!(!may(u), "{u}");
        }
    }
}
