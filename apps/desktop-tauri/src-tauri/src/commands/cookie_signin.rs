use std::future::Future;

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

/// Returns the CLI id of the provider whose sign-in window is currently open,
/// or `None` when no sign-in is in progress.
#[tauri::command]
pub fn get_cookie_sign_in_state() -> Option<String> {
    window::active_provider().map(|id| id.cli_name().to_string())
}

/// Opens a private sign-in window for `provider_id` and waits for it. Once the
/// user is signed in, validates the new session cookie before replacing any
/// saved cookie, switches the provider to that cookie, and refreshes usage.
#[tauri::command]
pub async fn start_cookie_sign_in(
    app: tauri::AppHandle,
    provider_id: String,
) -> Result<CookieSignInOutcome, String> {
    let id = parse_provider_arg(&provider_id)?;
    let spec = id
        .cookie_sign_in()
        .ok_or_else(|| format!("Provider '{provider_id}' does not support the sign-in window"))?;
    window::ensure_available()?;
    let title = locale::get_text(
        Settings::load().ui_language,
        locale::LocaleKey::CookieSignInWindowTitle,
    )
    .replacen("{}", id.display_name(), 1);

    let active = window::ActiveSignIn::begin(id)?;
    events::emit_cookie_sign_in_changed(
        &app,
        events::CookieSignInStatePayload {
            active_provider_id: Some(id.cli_name().to_string()),
            finished_provider_id: None,
            outcome: None,
            error: None,
        },
    );

    let result = match window::run_active(&app, &active, spec, &title).await {
        Ok(SignInResult::SignedIn { cookie_header }) => {
            validate_and_persist_cookie(
                id,
                &cookie_header,
                validate_signed_in_cookie(id, &cookie_header),
                |id, header| {
                    if active.is_stopped() {
                        return Ok(CookieSignInOutcome::Cancelled);
                    }
                    save_signed_in_cookie(&app, id, header)?;
                    Ok(CookieSignInOutcome::Saved)
                },
            )
            .await
        }
        Ok(SignInResult::Cancelled) => Ok(CookieSignInOutcome::Cancelled),
        Ok(SignInResult::TimedOut) => Ok(CookieSignInOutcome::TimedOut),
        Err(error) => Err(error),
    };

    drop(active);
    let (outcome, error) = match &result {
        Ok(outcome) => (Some(*outcome), None),
        Err(message) => (None, Some(message.clone())),
    };
    events::emit_cookie_sign_in_changed(
        &app,
        events::CookieSignInStatePayload {
            active_provider_id: None,
            finished_provider_id: Some(id.cli_name().to_string()),
            outcome,
            error,
        },
    );
    result
}

/// Closes the open sign-in window without saving anything.
#[tauri::command]
pub fn cancel_cookie_sign_in() {
    window::cancel();
}

/// Builds a Web-only fetch context holding only the candidate cookie header so
/// validation tests the newly signed-in session without consulting browsers,
/// API keys, or previously active token accounts.
fn validation_fetch_context(
    id: ProviderId,
    cookie_header: &str,
    settings: &Settings,
) -> FetchContext {
    FetchContext {
        source_mode: SourceMode::Web,
        manual_cookie_header: Some(cookie_header.to_string()),
        manual_cookie_missing: false,
        automatic_cookie_source: false,
        optional_details_enabled: settings.optional_details_enabled(id),
        ..FetchContext::default()
    }
}

/// Tries fetching usage with `cookie_header` before replacing any saved cookie.
async fn validate_signed_in_cookie(id: ProviderId, cookie_header: &str) -> Result<(), String> {
    let settings = Settings::load();
    let ctx = validation_fetch_context(id, cookie_header, &settings);
    let timeout = super::providers::provider_fetch_timeout(id, &ctx);
    let provider = instantiate_provider(id);
    let had_existing_cookie = ManualCookies::load()
        .get(id.cli_name())
        .is_some_and(|existing| !existing.trim().is_empty());

    match tokio::time::timeout(timeout, provider.fetch_usage(&ctx)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => Err(validation_failure_message(
            id,
            &error.to_string(),
            cookie_header,
            had_existing_cookie,
        )),
        Err(_) => Err(validation_failure_message(
            id,
            "verification timed out",
            cookie_header,
            had_existing_cookie,
        )),
    }
}

/// Formats a user-facing validation failure while guaranteeing the candidate
/// cookie value never appears in the error text.
fn validation_failure_message(
    id: ProviderId,
    reason: &str,
    candidate_cookie: &str,
    had_existing_cookie: bool,
) -> String {
    let mut sanitized = codexbar::core::SecretRedactor::redact(reason);
    if !candidate_cookie.is_empty() {
        sanitized = sanitized.replace(candidate_cookie, "<redacted>");
        for part in candidate_cookie.split(';') {
            if let Some((_, value)) = part.split_once('=') {
                let value = value.trim();
                if !value.is_empty() {
                    sanitized = sanitized.replace(value, "<redacted>");
                }
            }
        }
    }
    if had_existing_cookie {
        format!(
            "Could not verify the new {} session ({sanitized}). Your existing cookie was kept.",
            id.display_name()
        )
    } else {
        format!(
            "Could not verify the new {} session ({sanitized}). Nothing was saved.",
            id.display_name()
        )
    }
}

/// Validates `cookie_header` first and calls `persist` only when validation
/// succeeds. Kept generic so tests can verify the keep-old-cookie guarantee
/// without network access or an `AppHandle`.
async fn validate_and_persist_cookie<F, P, T>(
    id: ProviderId,
    cookie_header: &str,
    validate: F,
    persist: P,
) -> Result<T, String>
where
    F: Future<Output = Result<(), String>>,
    P: FnOnce(ProviderId, &str) -> Result<T, String>,
{
    validate.await?;
    persist(id, cookie_header)
}

/// Updates settings so the newly signed-in manual cookie is used even when
/// cookies were off/automatic or a cookie token account was previously active.
fn apply_signed_in_settings(settings: &mut Settings, id: ProviderId) {
    settings.set_cookie_source(id, "manual");
    settings.set_prefer_manual_cookie(id, true);
}

/// Stores the cookie as the provider's manual cookie and makes it the one that
/// is used, even if cookies were off, automatic, or a token account was active.
fn save_signed_in_cookie(
    app: &tauri::AppHandle,
    id: ProviderId,
    cookie_header: &str,
) -> Result<(), String> {
    super::credentials::write_manual_cookie(id.cli_name(), cookie_header)?;
    let source_saved = Settings::update(|settings| apply_signed_in_settings(settings, id));
    // The new cookie is stored even if the source could not be saved. This also
    // tells every window that the settings changed.
    super::provider_refresh::credentials_changed(app, id);
    source_saved.map(|_| ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::core::TokenAccount;

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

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

    #[test]
    fn validation_context_tests_only_the_candidate_web_cookie() {
        let settings = Settings::default();
        let ctx = validation_fetch_context(ProviderId::Ollama, "__Secure-session=fresh", &settings);
        assert_eq!(ctx.source_mode, SourceMode::Web);
        assert_eq!(
            ctx.manual_cookie_header.as_deref(),
            Some("__Secure-session=fresh")
        );
        assert!(!ctx.manual_cookie_missing);
        assert!(!ctx.automatic_cookie_source);
        assert!(ctx.api_key.is_none());
    }

    #[test]
    fn failed_validation_keeps_the_existing_cookie_and_never_leaks_the_new_one() {
        let dir =
            std::env::temp_dir().join(format!("codexbar-signin-validate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cookies_path = dir.join("manual_cookies.json");
        let settings_path = dir.join("settings.json");

        let mut cookies = ManualCookies::default();
        cookies.set("ollama", "__Secure-session=working-old");
        cookies.save_to_path(&cookies_path).unwrap();

        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Ollama, "auto");
        settings.save_to_path(&settings_path).unwrap();

        let candidate = "__Secure-session=canary-secret-token";
        let result: Result<CookieSignInOutcome, String> = block_on(validate_and_persist_cookie(
            ProviderId::Ollama,
            candidate,
            async {
                Err(validation_failure_message(
                    ProviderId::Ollama,
                    &format!("rejected cookie {candidate}"),
                    candidate,
                    true,
                ))
            },
            |_id, _cookie| panic!("persist must not run when validation fails"),
        ));

        let error = result.unwrap_err();
        assert!(error.contains("existing cookie was kept"), "{error}");
        assert!(!error.contains("canary-secret-token"), "{error}");

        let reloaded_cookies = ManualCookies::load_from_path(&cookies_path);
        assert_eq!(
            reloaded_cookies.get("ollama"),
            Some("__Secure-session=working-old")
        );
        let reloaded_settings = Settings::load_from_path(Some(&settings_path));
        assert_eq!(reloaded_settings.cookie_source(ProviderId::Ollama), "auto");
        assert!(!reloaded_settings.prefer_manual_cookie(ProviderId::Ollama));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validated_sign_in_replaces_cookie_and_beats_an_active_ollama_token_account() {
        let dir =
            std::env::temp_dir().join(format!("codexbar-signin-replace-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cookies_path = dir.join("manual_cookies.json");
        let settings_path = dir.join("settings.json");

        let mut cookies = ManualCookies::default();
        cookies.set("ollama", "__Secure-session=old-manual");
        cookies.save_to_path(&cookies_path).unwrap();

        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Ollama, "manual");
        settings.save_to_path(&settings_path).unwrap();

        let mut token_accounts = HashMap::new();
        let mut ollama_accounts = ProviderAccountData::new();
        ollama_accounts.add_account(TokenAccount::new("Work", "__Secure-session=old-token-acct"));
        token_accounts.insert(ProviderId::Ollama, ollama_accounts);

        // Before sign-in, the active Ollama token account wins.
        let before_ctx = super::providers::build_fetch_context(
            ProviderId::Ollama,
            &settings,
            &cookies,
            &ApiKeys::default(),
            &token_accounts,
        );
        assert_eq!(
            before_ctx.manual_cookie_header.as_deref(),
            Some("__Secure-session=old-token-acct")
        );

        let result = block_on(validate_and_persist_cookie(
            ProviderId::Ollama,
            "__Secure-session=fresh-signed-in",
            async { Ok(()) },
            |id, header| {
                let mut stored = ManualCookies::load_from_path(&cookies_path);
                stored.set(id.cli_name(), header);
                stored
                    .save_to_path(&cookies_path)
                    .map_err(|e| e.to_string())?;
                let mut updated = Settings::load_from_path(Some(&settings_path));
                apply_signed_in_settings(&mut updated, id);
                updated
                    .save_to_path(&settings_path)
                    .map_err(|e| e.to_string())?;
                Ok(CookieSignInOutcome::Saved)
            },
        ));
        assert_eq!(result, Ok(CookieSignInOutcome::Saved));

        let reloaded_cookies = ManualCookies::load_from_path(&cookies_path);
        let reloaded_settings = Settings::load_from_path(Some(&settings_path));
        assert_eq!(
            reloaded_cookies.get("ollama"),
            Some("__Secure-session=fresh-signed-in")
        );
        assert_eq!(
            reloaded_settings.cookie_source(ProviderId::Ollama),
            "manual"
        );
        assert!(reloaded_settings.prefer_manual_cookie(ProviderId::Ollama));

        // After sign-in, the newly signed-in cookie wins over the saved token account.
        let after_ctx = super::providers::build_fetch_context(
            ProviderId::Ollama,
            &reloaded_settings,
            &reloaded_cookies,
            &ApiKeys::default(),
            &token_accounts,
        );
        assert_eq!(after_ctx.source_mode, SourceMode::Web);
        assert_eq!(
            after_ctx.manual_cookie_header.as_deref(),
            Some("__Secure-session=fresh-signed-in")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
