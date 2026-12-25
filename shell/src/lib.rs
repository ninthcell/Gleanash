//! What the desktop and the mobile shell share: how the page is served and what it may reach.
//!
//! - [`proto`]: the `gl://` protocol (decrypted previews and originals with ranges, the envelope over `POST /ipc`),
//!   its worker pool and cancellation. It asks the shell around it through [`Host`].
//! - [`page`]: the page's origin, where it may navigate, which addresses go to the browser, and what it is told
//!   before its own scripts run.
//! - `webkit` (macOS and iOS): whose navigation that rule is about in a WKWebView.

pub mod page;
pub mod proto;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod webkit;

use gleanash::control::Control;
use std::sync::{Arc, Mutex, MutexGuard};

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The shell around the protocol.
pub trait Host: Send + Sync + 'static {
    /// The dispatcher whose library is served.
    fn control(&self) -> &Arc<Control>;
    /// `POST /ipc`: one envelope in, its answer out. The shell checks it as it checks its other transports, and does
    /// what follows the answer (`quit`, a library opened) itself.
    fn ipc(&self, body: &[u8]) -> Vec<u8>;
    /// `/ipc` was asked for by something other than the app's page, and refused.
    fn ipc_refused(&self, _origin: Option<&str>) {}
}

impl<H: Host> Host for Arc<H> {
    fn control(&self) -> &Arc<Control> {
        (**self).control()
    }
    fn ipc(&self, body: &[u8]) -> Vec<u8> {
        (**self).ipc(body)
    }
    fn ipc_refused(&self, origin: Option<&str>) {
        (**self).ipc_refused(origin)
    }
}
