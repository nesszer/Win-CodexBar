//! The native sign-in window.
//!
//! It is a plain window with a raw `wry` webview. A Tauri webview would inject
//! `__TAURI_INTERNALS__` and the invoke key into every page, remote ones
//! included; this one has no way to call the app.

use std::future::Future;

use codexbar::core::SignInCookie;

#[cfg(not(windows))]
mod unsupported;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub(crate) use unsupported::{open, shutdown};
#[cfg(windows)]
pub(crate) use windows::{open, shutdown};

/// Whether this build can open a sign-in window.
pub(crate) const AVAILABLE: bool = cfg!(windows);

/// Not one of the app windows `shell::ipc_gate` trusts.
pub(crate) const WINDOW_LABEL: &str = "provider-signin";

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
