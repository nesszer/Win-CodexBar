//! The native sign-in window.
//!
//! There is none yet. The window has to be a plain window with a raw `wry`
//! webview: a Tauri webview injects `__TAURI_INTERNALS__` and the invoke key
//! into every page, remote ones included. Tauri 2.10.3 re-exports `wry` only
//! on Android, so this needs a direct dependency that has not been approved.
//! Until then [`AVAILABLE`] keeps the button hidden and [`open`] fails.

use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use codexbar::core::SignInCookie;
use tauri::AppHandle;

use super::SignInSignals;

/// Whether this build can open a sign-in window.
pub(crate) const AVAILABLE: bool = false;

/// An open sign-in window.
pub(crate) trait SignInHost: Send + Sync {
    /// The cookies the browser would send to `url`, `HttpOnly` ones included.
    /// Called from a task, never from a WebView2 callback, and never while an
    /// earlier read is still running.
    fn read_cookies(
        &self,
        url: &str,
    ) -> impl Future<Output = Result<Vec<SignInCookie>, String>> + Send;

    /// Destroys the window and forgets its session.
    fn close(self) -> impl Future<Output = ()> + Send;
}

/// No value of this type exists while there is no window to open.
pub(crate) enum SignInWindow {}

impl SignInHost for SignInWindow {
    async fn read_cookies(&self, _url: &str) -> Result<Vec<SignInCookie>, String> {
        match *self {}
    }

    async fn close(self) {
        match self {}
    }
}

/// Opens `login_url` in an InPrivate window that keeps its files in `profile`
/// and reports finished page loads and closing to `signals`.
pub(crate) async fn open(
    _app: &AppHandle,
    _title: &str,
    _login_url: &str,
    _profile: &Path,
    _signals: &Arc<SignInSignals>,
) -> Result<SignInWindow, String> {
    Err("The sign-in window is not available in this build".to_string())
}
