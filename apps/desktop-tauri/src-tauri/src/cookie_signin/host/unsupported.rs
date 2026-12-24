//! Platforms without WebView2 have no sign-in window.

use std::path::Path;
use std::sync::Arc;

use codexbar::core::SignInCookie;
use tauri::AppHandle;

use super::SignInHost;
use crate::cookie_signin::SignInSignals;

/// No value of this type exists.
pub(crate) enum SignInWindow {}

impl SignInHost for SignInWindow {
    async fn read_cookies(&self, _url: &str) -> Result<Vec<SignInCookie>, String> {
        match *self {}
    }

    async fn close(self) {
        match self {}
    }
}

pub(crate) async fn open(
    _app: &AppHandle,
    _title: &str,
    _login_url: &str,
    _profile: &Path,
    _signals: &Arc<SignInSignals>,
) -> Result<SignInWindow, String> {
    Err("The sign-in window is not available on this system".to_string())
}

pub(crate) fn shutdown() {}
