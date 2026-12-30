//! Tauri event emit helpers for the desktop shell.
//!
//! Every `emit_*` function here is fire-and-forget: emissions are non-fatal
//! and each call site discards the emit result. A failed emit leaves the UI
//! stale, but the next refresh corrects it.
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::commands::ProviderUsageSnapshot;
use crate::state::UpdateStatePayload;
use crate::surface::SurfaceMode;
use crate::surface_target::SurfaceTarget;

// ── Event name constants ─────────────────────────────────────────────

/// Declares every event name the shell emits, once. Each entry becomes a
/// `pub const`; tests also get `ALL`, which the `export_bindings` test writes
/// to the frontend's generated `bridgeNames.ts`.
macro_rules! event_names {
    ($($(#[$meta:meta])* $name:ident = $value:literal;)*) => {
        $($(#[$meta])* pub const $name: &str = $value;)*

        /// `(constant name, event name)` for every event, in declaration order.
        #[cfg(test)]
        pub const ALL: &[(&str, &str)] = &[$((stringify!($name), $name)),*];
    };
}

event_names! {
    SURFACE_MODE_CHANGED = "surface-mode-changed";
    PROVIDER_UPDATED = "provider-updated";
    REFRESH_STARTED = "refresh-started";
    REFRESH_COMPLETE = "refresh-complete";
    UPDATE_STATE_CHANGED = "update-state-changed";
    LOCALE_CHANGED = "locale-changed";
    SETTINGS_CHANGED = "settings-changed";
    STAY_AWAKE_CHANGED = "stay-awake-changed";
    CODEX_ACCOUNTS_UPDATED = "codex-accounts-updated";
    API_KEYS_UPDATED = "api-keys-updated";
    LOGIN_PHASE = "login-phase";
    PROVIDER_STATUSES_UPDATED = "provider-statuses-updated";
    CLAUDE_ACCOUNTS_UPDATED = "claude-accounts-updated";
    CLAUDE_RECONCILIATION_CHANGED = "claude-reconciliation-changed";
    /// Emitted after the claude-swap usage cache changes so an open Overview reloads its rows.
    CLAUDE_SWAP_USAGE_UPDATED = "claude-swap-usage-updated";
    GROK_ACCOUNTS_UPDATED = "grok-accounts-updated";
    GLOBAL_SHORTCUT_TRIGGERED = "global-shortcut-triggered";
    FLOAT_BAR_CONFIG_CHANGED = "float-bar-config-changed";
    /// Sent only to the Settings window when it is reopened on another tab.
    SETTINGS_CHANGE_TAB = "settings-change-tab";
    /// Sent only to the tray panel right after the shell shows it again, so a
    /// panel hidden since the last read re-reads the Windows theme.
    TRAY_PANEL_SHOWN = "tray-panel-shown";
    /// Sent only to the tray panel when the shell hides it.
    TRAY_PANEL_HIDDEN = "tray-panel-hidden";
    /// Emitted when the private cookie sign-in window starts or ends.
    COOKIE_SIGN_IN_CHANGED = "cookie-sign-in-changed";
}

// ── Payloads ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceModePayload {
    pub mode: &'static str,
    pub previous: &'static str,
    pub target: SurfaceTarget,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshCompletePayload {
    pub provider_count: usize,
    pub error_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshStartedPayload {
    pub provider_ids: Vec<String>,
}

/// Names only the provider whose stored API key changed. Never carries the key.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeysUpdatedPayload {
    pub provider_id: String,
}

/// Where a provider sign-in started from Settings has got to. The wire
/// strings are the kebab-case variant names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, export_to = "../../src/types/generated/")]
pub enum LoginPhase {
    Idle,
    Requesting,
    WaitingBrowser,
    Complete,
}

impl From<codexbar::login::LoginPhase> for LoginPhase {
    fn from(phase: codexbar::login::LoginPhase) -> Self {
        match phase {
            codexbar::login::LoginPhase::Idle => Self::Idle,
            codexbar::login::LoginPhase::Requesting => Self::Requesting,
            codexbar::login::LoginPhase::WaitingBrowser => Self::WaitingBrowser,
            codexbar::login::LoginPhase::Complete => Self::Complete,
        }
    }
}

/// `login-phase` payload. `authLink` is the page the user finishes signing in
/// on, when the flow knows it; it is `null` otherwise.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../src/types/generated/")]
pub struct LoginPhasePayload {
    pub provider_id: String,
    pub phase: LoginPhase,
    pub auth_link: Option<String>,
    /// The one-time code a device login asks the user to type at `authLink`
    /// (Copilot's `waiting-browser`). Left out of the JSON when there is none,
    /// so every other payload keeps its bytes. Short-lived and public, but
    /// still never logged.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_code: Option<String>,
    /// Whether the native side put `user_code` on the clipboard before the
    /// browser opened. Only set with a code; left out of the JSON otherwise.
    /// When `true`, the frontend skips its own clipboard write.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_code_copied: Option<bool>,
}

/// State update for the cookie sign-in window (#988). Never carries a cookie.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../src/types/generated/")]
pub struct CookieSignInStatePayload {
    pub active_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub finished_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome: Option<crate::commands::CookieSignInOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

// ── Emit helpers ─────────────────────────────────────────────────────

pub fn emit_surface_mode_changed(
    app: &AppHandle,
    from: SurfaceMode,
    to: SurfaceMode,
    target: SurfaceTarget,
) {
    let _emit_surface_mode = app.emit(
        SURFACE_MODE_CHANGED,
        SurfaceModePayload {
            mode: to.as_str(),
            previous: from.as_str(),
            target,
        },
    );
}

/// Callers hold the state lock, so they pass settings loaded before taking it.
pub fn emit_provider_updated(
    app: &AppHandle,
    snapshot: &ProviderUsageSnapshot,
    settings: &codexbar::settings::Settings,
) {
    let presentation =
        crate::commands::ProviderUsagePresentationSnapshot::new(snapshot.clone(), settings);
    let _emit_provider = app.emit(PROVIDER_UPDATED, presentation);
}

pub fn emit_refresh_started(app: &AppHandle, provider_ids: Vec<String>) {
    let _emit_refresh_started = app.emit(REFRESH_STARTED, RefreshStartedPayload { provider_ids });
}

pub fn emit_refresh_complete(app: &AppHandle, provider_count: usize, error_count: usize) {
    let _emit_refresh_complete = app.emit(
        REFRESH_COMPLETE,
        RefreshCompletePayload {
            provider_count,
            error_count,
        },
    );
}

/// Broadcast that the Codex account snapshot store was refreshed (ADR 0003
/// multi-account lanes). Payload-less; listeners re-fetch via
/// `get_codex_accounts_state`.
pub fn emit_codex_accounts_updated(app: &AppHandle) {
    let _emit_codex_accounts = app.emit(CODEX_ACCOUNTS_UPDATED, ());
}

/// Broadcast that a provider's stored API key was written or removed, so the
/// Settings API key section re-reads the key list in every window.
pub fn emit_api_keys_updated(app: &AppHandle, provider_id: &str) {
    let _emit_api_keys = app.emit(
        API_KEYS_UPDATED,
        ApiKeysUpdatedPayload {
            provider_id: provider_id.to_string(),
        },
    );
}

pub fn emit_update_state_changed(app: &AppHandle, payload: &UpdateStatePayload) {
    let _emit_update_state = app.emit(UPDATE_STATE_CHANGED, payload);
}

/// Broadcast to every window that persisted settings changed, so surfaces in
/// other windows (e.g. the PopOut dashboard) re-read settings and re-render —
/// the detached Settings window and the main window are separate webviews and
/// do not share React state. Payload-less; listeners re-fetch the snapshot.
pub fn emit_settings_changed(app: &AppHandle) {
    let _emit_settings = app.emit(SETTINGS_CHANGED, ());
}

pub fn emit_stay_awake_changed(app: &AppHandle, held: bool) {
    let _emit_stay_awake = app.emit(STAY_AWAKE_CHANGED, held);
}

pub fn emit_cookie_sign_in_changed(app: &AppHandle, payload: CookieSignInStatePayload) {
    let _emit_cookie_sign_in = app.emit(COOKIE_SIGN_IN_CHANGED, payload);
}

pub fn emit_login_phase(
    app: &AppHandle,
    provider_id: &str,
    phase: LoginPhase,
    auth_link: Option<&str>,
    user_code: Option<&str>,
) {
    emit_login_phase_with_copy(app, provider_id, phase, auth_link, user_code, None);
}

/// `emit_login_phase` for a device code the native side already tried to copy.
/// `user_code_copied` says whether that copy worked.
pub fn emit_login_phase_with_copy(
    app: &AppHandle,
    provider_id: &str,
    phase: LoginPhase,
    auth_link: Option<&str>,
    user_code: Option<&str>,
    user_code_copied: Option<bool>,
) {
    let _emit_login_phase = app.emit(
        LOGIN_PHASE,
        LoginPhasePayload {
            provider_id: provider_id.to_string(),
            phase,
            auth_link: auth_link.map(|s| s.to_string()),
            user_code: user_code.map(|s| s.to_string()),
            user_code_copied,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_keys_updated_payload_names_the_provider_and_never_a_key() {
        let json = serde_json::to_value(ApiKeysUpdatedPayload {
            provider_id: "openrouter".into(),
        })
        .expect("serialize");
        assert_eq!(json, serde_json::json!({ "providerId": "openrouter" }));
        assert_eq!(API_KEYS_UPDATED, "api-keys-updated");
    }

    #[test]
    fn login_phase_payload_wire_bytes_are_unchanged_for_every_phase() {
        let wire = |phase, auth_link: Option<&str>| {
            serde_json::to_string(&LoginPhasePayload {
                provider_id: "kiro".into(),
                phase,
                auth_link: auth_link.map(str::to_string),
                user_code: None,
                user_code_copied: None,
            })
            .expect("serialize")
        };
        assert_eq!(
            wire(LoginPhase::Idle, None),
            r#"{"providerId":"kiro","phase":"idle","authLink":null}"#
        );
        assert_eq!(
            wire(LoginPhase::Requesting, None),
            r#"{"providerId":"kiro","phase":"requesting","authLink":null}"#
        );
        assert_eq!(
            wire(
                LoginPhase::WaitingBrowser,
                Some("https://github.com/login/device")
            ),
            r#"{"providerId":"kiro","phase":"waiting-browser","authLink":"https://github.com/login/device"}"#
        );
        assert_eq!(
            wire(LoginPhase::Complete, None),
            r#"{"providerId":"kiro","phase":"complete","authLink":null}"#
        );
        assert_eq!(LOGIN_PHASE, "login-phase");
    }

    #[test]
    fn login_phase_payload_carries_a_device_code_only_when_set() {
        let with_code = serde_json::to_string(&LoginPhasePayload {
            provider_id: "copilot".into(),
            phase: LoginPhase::WaitingBrowser,
            auth_link: Some("https://github.com/login/device".into()),
            user_code: Some("ABCD-1234".into()),
            user_code_copied: None,
        })
        .expect("serialize");
        assert_eq!(
            with_code,
            r#"{"providerId":"copilot","phase":"waiting-browser","authLink":"https://github.com/login/device","userCode":"ABCD-1234"}"#
        );
        let without_code = serde_json::to_string(&LoginPhasePayload {
            provider_id: "copilot".into(),
            phase: LoginPhase::WaitingBrowser,
            auth_link: Some("https://github.com/login/device".into()),
            user_code: None,
            user_code_copied: None,
        })
        .expect("serialize");
        assert_eq!(
            without_code,
            r#"{"providerId":"copilot","phase":"waiting-browser","authLink":"https://github.com/login/device"}"#
        );
    }

    #[test]
    fn login_phase_payload_reports_a_native_code_copy_only_when_set() {
        let wire = |copied| {
            serde_json::to_string(&LoginPhasePayload {
                provider_id: "copilot".into(),
                phase: LoginPhase::WaitingBrowser,
                auth_link: Some("https://github.com/login/device".into()),
                user_code: Some("ABCD-1234".into()),
                user_code_copied: copied,
            })
            .expect("serialize")
        };
        assert_eq!(
            wire(Some(true)),
            r#"{"providerId":"copilot","phase":"waiting-browser","authLink":"https://github.com/login/device","userCode":"ABCD-1234","userCodeCopied":true}"#
        );
        assert_eq!(
            wire(Some(false)),
            r#"{"providerId":"copilot","phase":"waiting-browser","authLink":"https://github.com/login/device","userCode":"ABCD-1234","userCodeCopied":false}"#
        );
    }

    #[test]
    fn core_login_phases_map_to_the_same_wire_phase() {
        use codexbar::login::LoginPhase as Core;
        assert_eq!(LoginPhase::from(Core::Idle), LoginPhase::Idle);
        assert_eq!(LoginPhase::from(Core::Requesting), LoginPhase::Requesting);
        assert_eq!(
            LoginPhase::from(Core::WaitingBrowser),
            LoginPhase::WaitingBrowser
        );
        assert_eq!(LoginPhase::from(Core::Complete), LoginPhase::Complete);
    }
}
