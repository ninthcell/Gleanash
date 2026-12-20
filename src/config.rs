//! The app's settings (`config.json` in the app data folder): what the
//! window remembers and the sync settings. Used by the command dispatcher (`settings` / `set_settings`).

use crate::listing::SortBy;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// The library folder opened last (opened again at the next start).
    pub last_library: String,
    /// Keep the library key for this Windows account (DPAPI), so a start
    /// with Windows can open the library without the password (dpapi.rs).
    pub remember_key: bool,
    pub zoom: f32,
    pub sort: SortBy,
    pub desc: bool,
    pub show_inspector: bool,
    pub show_sidebar: bool,
    pub expanded: Vec<String>,
    /// Interface language ("ko", "en", "ja", "zh"); empty = the computer's language.
    pub lang: String,
    /// Closing the window keeps the app running in the tray (so other devices can sync).
    pub keep_running: bool,
    /// Start with Windows (in the tray). Only written to Windows once `autostart_armed`.
    pub autostart: bool,
    /// A library was opened once (or the person chose): the Run entry may follow `autostart`.
    pub autostart_armed: bool,
    /// The "still running in the tray" notice was shown once.
    pub tray_hint_shown: bool,
    /// Relay for pairing and for libraries without their own (None: the
    /// build-time default, `sync::default_relay`). Empty: offline.
    pub relay: Option<String>,
    /// Origin of the web app in pairing links (None: the build-time default).
    pub web_origin: Option<String>,
    /// Legacy setting, kept so old config files still load. The direct-only
    /// policy is fixed in `gleanash_sync`; changing this has no effect.
    pub tunnel_mb: u64,
    /// Try direct connections (LAN, NAT traversal) before the relay tunnel.
    pub direct: bool,
    /// A library on a relay other than the build's also gets its pairing room on the build
    /// relay, so a device that only types the code finds it.
    /// Off: the official relay never sees a pairing room of this library.
    pub pair_build_relay: bool,
    /// "Check for new versions automatically" (docs/DESKTOP_UPDATE.md §4-1). Off: no automatic
    /// check and no download; "check now" still works.
    pub update_auto: bool,
    /// "Find open copies": for a paper with a DOI whose page and address rules gave no PDF,
    /// send the DOI to OpenAlex and try its open-copy PDFs. Off: no OpenAlex request.
    pub open_copy: bool,
    /// Folder where dragged-out files are kept for apps that may reference them (Windows; `None`: off:
    /// drag copies go to the temp folder and expire as usual).
    pub drag_keep_dir: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            last_library: String::new(),
            remember_key: crate::dpapi::AVAILABLE,
            zoom: 200.0,
            sort: SortBy::Added,
            desc: true,
            show_inspector: true,
            show_sidebar: true,
            expanded: vec![],
            lang: String::new(),
            keep_running: true,
            autostart: true,
            autostart_armed: false,
            tray_hint_shown: false,
            relay: None,
            web_origin: None,
            tunnel_mb: crate::sync::DEFAULT_TUNNEL_MB,
            direct: true,
            pair_build_relay: true,
            update_auto: true,
            open_copy: true,
            drag_keep_dir: None,
        }
    }
}

impl Config {
    pub fn relay(&self) -> String {
        self.relay.clone().unwrap_or_else(crate::sync::default_relay)
    }
    pub fn web_origin(&self) -> String {
        self.web_origin.clone().filter(|w| !w.trim().is_empty()).unwrap_or_else(crate::sync::default_web_origin)
    }
    fn path() -> Option<PathBuf> {
        Some(crate::dpapi::app_dir()?.join("config.json"))
    }
    pub fn load() -> Config {
        Self::path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        if let Some(p) = Self::path() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if let Ok(b) = serde_json::to_vec_pretty(self) {
                let _ = std::fs::write(p, b);
            }
        }
    }
    /// How to sync the library open in `s` (its own relay, else the setting).
    pub fn sync_opts(&self, app: &std::path::Path, s: &crate::session::Session) -> crate::sync::SyncOpts {
        crate::sync::SyncOpts::for_library(app, &s.dir(), &self.relay(), s.library_relay(), self.direct, self.tunnel_mb)
    }
}

/// Check the sync settings as the settings dialog does: (relay, web origin, MB).
/// The relay comes back cleaned (spaces and
/// the trailing `/` gone, host in lower case; `ws://` for loopback only).
/// The pre-check of the address itself (`relaymove::precheck`) is the caller's:
/// it needs the network, and only a changed address needs it.
pub fn check_sync_settings(relay: &str, web: &str, mb: &str) -> Result<(String, String, u64), String> {
    use crate::i18n::tr;
    let Ok(n) = mb.trim().parse::<u64>() else {
        return Err(tr("크기 한도는 MB 단위 숫자로 넣어 주세요").into());
    };
    let r = crate::relaymove::normalize(relay).map_err(|e| e.message())?;
    let w = web.trim().trim_end_matches('/').to_string();
    if !w.is_empty() && !w.starts_with("https://") && !w.starts_with("http://") {
        return Err(tr("웹 앱 주소는 https:// 로 시작해야 합니다").into());
    }
    Ok((r, w, n.max(1)))
}

/// Save the sync settings into `cfg` and, with a library open, into its
/// per-folder settings and its library record, then restart its engine.
pub fn apply_sync_settings(cfg: &mut Config, s: Option<&std::sync::Arc<crate::session::Session>>, relay: String, web: String, mb: u64, direct: bool) -> Result<(), String> {
    match crate::open::app_data() {
        Ok(app) => apply_sync_settings_in(&app, cfg, s, relay, web, mb, direct),
        Err(_) => apply_sync_settings_in(std::path::Path::new(""), cfg, None, relay, web, mb, direct),
    }
}

/// `apply_sync_settings` with the app data folder `app`.
///
/// A relay that differs from the one the library uses now is a move
/// the library record gets `relay` and
/// `relay_old`, the local cache and the setting the new address, and the engine
/// restarts on it once the record had its moment to reach the connected devices.
/// The caller has run the pre-check. Anything else that changed restarts the engine as before.
pub fn apply_sync_settings_in(app: &std::path::Path, cfg: &mut Config, s: Option<&std::sync::Arc<crate::session::Session>>, relay: String, web: String, mb: u64, direct: bool) -> Result<(), String> {
    cfg.web_origin = Some(web).filter(|w| !w.is_empty() && *w != crate::sync::default_web_origin());
    cfg.tunnel_mb = mb;
    cfg.direct = direct;
    let Some(s) = s.cloned() else {
        cfg.relay = Some(relay);
        return Ok(());
    };
    // The relay this library uses now: the engine's, else the record's, else the setting.
    let cur = s.sync_opts().map(|o| o.relay).filter(|r| !r.trim().is_empty()).or_else(|| s.library_relay()).unwrap_or_else(|| cfg.relay());
    let moving = !relay.is_empty() && !crate::relaymove::same_relay(&relay, &cur);
    cfg.relay = Some(relay.clone());
    if moving {
        s.record_relay_move(app, &relay, &cur)?;
    } else {
        if !relay.is_empty() {
            crate::sync::LibSync::update(app, &s.dir(), |l| l.relay = Some(relay.clone()));
        }
    }
    // Run as before (the engine's own tuning is kept), on the library's relay.
    let mut o = s.sync_opts().unwrap_or_else(|| cfg.sync_opts(app, &s));
    o.relay = if moving { relay } else { cfg.sync_opts(app, &s).relay };
    o.direct = direct;
    std::thread::spawn(move || s.move_engine_to(o, moving));
    Ok(())
}
