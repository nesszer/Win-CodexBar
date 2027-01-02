//! Signs in to a cookie provider in a private window and hands back only its
//! session cookie (#988).
//!
//! [`watch`] decides when the user is signed in, [`host`] owns the native
//! window, and `commands::cookie_signin` saves the result.

pub(crate) mod host;
mod private_profile;
mod watch;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use codexbar::core::{CookieSignInSpec, ProviderId};
use tauri::{AppHandle, RunEvent, WindowEvent};

use host::SignInHost;
use private_profile::PrivateProfile;
pub(crate) use private_profile::remove_abandoned as remove_abandoned_profiles;
pub(crate) use watch::{SignInResult, SignInSignals};

/// Long enough for an emailed code or a second factor.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// First WebView2 with InPrivate profiles. wry opens a normal, saved profile
/// on anything older without reporting it.
const FIRST_IN_PRIVATE_WEBVIEW2: [u32; 4] = [101, 0, 1210, 39];

struct ActiveState {
    provider_id: ProviderId,
    signals: Arc<SignInSignals>,
}

/// The sign-in in progress; only one window is open at a time.
static ACTIVE: Mutex<Option<ActiveState>> = Mutex::new(None);

/// Holds the only sign-in slot until dropped.
pub(crate) struct ActiveSignIn {
    signals: Arc<SignInSignals>,
}

impl ActiveSignIn {
    pub(crate) fn begin(provider_id: ProviderId) -> Result<Self, String> {
        let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
        if active.is_some() {
            return Err("A sign-in window is already open".to_string());
        }
        let signals = Arc::new(SignInSignals::default());
        *active = Some(ActiveState {
            provider_id,
            signals: Arc::clone(&signals),
        });
        Ok(Self { signals })
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.signals.is_stopped()
    }
}

impl Drop for ActiveSignIn {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// The provider whose sign-in is currently in progress, if any.
pub(crate) fn active_provider() -> Option<ProviderId> {
    ACTIVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|state| state.provider_id)
}

/// Verifies this build and WebView2 runtime support InPrivate sign-in.
pub(crate) fn ensure_available() -> Result<(), String> {
    if !host::AVAILABLE {
        return Err("The sign-in window is not available in this build".to_string());
    }
    let version = tauri::webview_version().map_err(|error| error.to_string())?;
    if !has_in_private(&version) {
        return Err(
            "Private sign-in needs Microsoft Edge WebView2 101 or newer. Update WebView2 and try again."
                .to_string(),
        );
    }
    Ok(())
}

/// Opens the window for an already-claimed [`ActiveSignIn`] slot and waits
/// until the user signs in, closes it, cancels, or runs out of time.
pub(crate) async fn run_active(
    app: &AppHandle,
    active: &ActiveSignIn,
    spec: &CookieSignInSpec,
    title: &str,
) -> Result<SignInResult, String> {
    let signals = &active.signals;
    let profile = PrivateProfile::create()?;
    let opened = host::open(app, title, spec.login_url, profile.path(), signals).await;
    let result = wait_and_close(spec, signals, opened).await;
    // WebView2 holds the files briefly after its window closes, so the caller
    // does not wait for this.
    tauri::async_runtime::spawn(profile.remove());
    result
}

/// Convenience entry point for tests that run the sign-in window directly.
#[cfg(test)]
pub(crate) async fn run(
    app: &AppHandle,
    spec: &CookieSignInSpec,
    title: &str,
) -> Result<SignInResult, String> {
    ensure_available()?;
    let active = ActiveSignIn::begin(ProviderId::Ollama)?;
    run_active(app, &active, spec, title).await
}

/// Closes the window however the wait ends, errors included.
async fn wait_and_close<H: SignInHost>(
    spec: &CookieSignInSpec,
    signals: &SignInSignals,
    opened: Result<H, String>,
) -> Result<SignInResult, String> {
    let window = opened?;
    let result = watch::until_signed_in(spec, signals, &window, SIGN_IN_TIMEOUT).await;
    window.close().await;
    result
}

/// Cancels the sign-in in progress, if there is one.
pub(crate) fn cancel() {
    let active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(state) = active.as_ref() {
        state.signals.stop();
    }
}

/// Handles the sign-in window's part of the app's event loop. The window is
/// not a Tauri window, so `on_window_event` never sees it.
pub(crate) fn handle_run_event(event: &RunEvent) {
    match event {
        // Closing goes through `run`, which drops the webview before its window.
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if label == host::WINDOW_LABEL => {
            api.prevent_close();
            cancel();
        }
        RunEvent::Exit => host::shutdown(),
        _ => {}
    }
}

/// Whether a WebView2 version string (`131.0.2903.86`, or `132.0.1.2 beta`)
/// supports InPrivate. A string that can't be read counts as too old.
fn has_in_private(version: &str) -> bool {
    let Some(number) = version.split_whitespace().next() else {
        return false;
    };
    let parts: Result<Vec<u32>, _> = number.split('.').map(str::parse).collect();
    parts.is_ok_and(|parts| parts.len() == 4 && parts[..] >= FIRST_IN_PRIVATE_WEBVIEW2[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_private_needs_webview2_101_and_a_readable_version() {
        for version in ["101.0.1210.39", "131.0.2903.86", "132.0.1.2 beta"] {
            assert!(has_in_private(version), "{version}");
        }
        for version in [
            "100.0.1185.50",
            "101.0.1210.38",
            "",
            "131",
            "131.0.2903",
            "131.0.2903.86.1",
            "newest",
        ] {
            assert!(!has_in_private(version), "{version:?}");
        }
    }

    #[test]
    fn one_sign_in_at_a_time_and_cancel_stops_it() {
        assert_eq!(active_provider(), None);
        let first = ActiveSignIn::begin(ProviderId::Ollama).unwrap();
        assert_eq!(active_provider(), Some(ProviderId::Ollama));
        assert!(ActiveSignIn::begin(ProviderId::Perplexity).is_err());
        assert!(!first.signals.is_stopped());
        cancel();
        assert!(first.signals.is_stopped());
        drop(first);
        assert_eq!(active_provider(), None);

        cancel();
        let second = ActiveSignIn::begin(ProviderId::Perplexity).unwrap();
        assert_eq!(active_provider(), Some(ProviderId::Perplexity));
        assert!(
            !second.signals.is_stopped(),
            "an old cancel must not carry over"
        );
        drop(second);
        assert_eq!(active_provider(), None);
    }
}
