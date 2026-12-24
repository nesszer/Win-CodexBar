use super::*;
use crate::cookie_signin::{self as window, SignInResult};

// ── Sign-in window commands (#988) ───────────────────────────────────

/// How a sign-in window ended. Never carries the cookie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "kebab-case")]
pub enum CookieSignInOutcome {
    Saved,
    Cancelled,
    TimedOut,
}

/// Whether Settings offers the sign-in window for `id`.
pub(crate) fn cookie_sign_in_supported(id: ProviderId) -> bool {
    window::host::AVAILABLE && id.cookie_sign_in().is_some()
}

/// Opens a private sign-in window for `provider_id` and waits for it. Once the
/// user is signed in, saves the session cookie and refreshes the provider.
#[tauri::command]
pub async fn start_cookie_sign_in(
    app: tauri::AppHandle,
    provider_id: String,
) -> Result<CookieSignInOutcome, String> {
    let id = parse_provider_arg(&provider_id)?;
    let spec = id
        .cookie_sign_in()
        .ok_or_else(|| format!("Provider '{provider_id}' does not support the sign-in window"))?;
    let title = locale::get_text(
        Settings::load().ui_language,
        locale::LocaleKey::CookieSignInWindowTitle,
    )
    .replacen("{}", id.display_name(), 1);

    match window::run(&app, spec, &title).await? {
        SignInResult::SignedIn { cookie_header } => {
            save_signed_in_cookie(&app, id, &cookie_header)?;
            Ok(CookieSignInOutcome::Saved)
        }
        SignInResult::Cancelled => Ok(CookieSignInOutcome::Cancelled),
        SignInResult::TimedOut => Ok(CookieSignInOutcome::TimedOut),
    }
}

/// Closes the open sign-in window without saving anything.
#[tauri::command]
pub fn cancel_cookie_sign_in() {
    window::cancel();
}

/// Stores the cookie as the provider's manual cookie and makes it the one that
/// is used, even if cookies were off or automatic before.
fn save_signed_in_cookie(
    app: &tauri::AppHandle,
    id: ProviderId,
    cookie_header: &str,
) -> Result<(), String> {
    super::credentials::write_manual_cookie(id.cli_name(), cookie_header)?;
    let source_saved = Settings::update(|settings| settings.set_cookie_source(id, "manual"));
    // The new cookie is stored even if the source could not be saved. This also
    // tells every window that the settings changed.
    super::provider_refresh::credentials_changed(app, id);
    source_saved.map(|_| ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_are_plain_words_on_the_wire() {
        let wire = |outcome| serde_json::to_string(&outcome).unwrap();
        assert_eq!(wire(CookieSignInOutcome::Saved), r#""saved""#);
        assert_eq!(wire(CookieSignInOutcome::Cancelled), r#""cancelled""#);
        assert_eq!(wire(CookieSignInOutcome::TimedOut), r#""timed-out""#);
    }

    #[test]
    fn a_provider_without_a_spec_never_offers_the_window() {
        assert!(!cookie_sign_in_supported(ProviderId::MuseAI));
        assert!(!cookie_sign_in_supported(ProviderId::Codex));
    }
}
