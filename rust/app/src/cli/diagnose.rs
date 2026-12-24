//! Safe provider diagnostics export.
//!
//! This intentionally reports configuration shape and fetch outcomes without
//! printing cookies, tokens, account emails, or provider response bodies.

use super::fetch_context::effective_web_timeout;
use anyhow::Context;
use chrono::{DateTime, Utc};
use clap::Args;
use serde::Serialize;

use crate::core::{
    CostSnapshot, FetchContext, ProviderError, ProviderFetchResult, ProviderId, RateWindow,
    SourceMode,
};
use crate::providers::zai::ZaiRegion;
use crate::providers::zai::settings::ZaiSettingsReader;
use crate::providers::{instantiate_provider, manual_cookie_fails_closed};
use crate::settings::{ApiKeys, ManualCookies, Settings};

#[derive(Args, Debug, Clone)]
pub struct DiagnoseArgs {
    /// Provider to diagnose, or "all" for enabled providers
    #[arg(short, long, default_value = "all")]
    pub provider: String,

    /// Data source: auto, web, cli, oauth
    #[arg(long, default_value = "auto", value_parser = ["auto", "web", "cli", "oauth"])]
    pub source: String,

    /// Web fetch timeout in seconds
    #[arg(long = "web-timeout", default_value = "60")]
    pub web_timeout: u64,

    /// Pretty-print JSON output
    #[arg(long)]
    pub pretty: bool,
}

#[derive(Debug, Serialize)]
struct ProviderDiagnosticBatchExport {
    schema_version: u8,
    timestamp: DateTime<Utc>,
    diagnostics: Vec<ProviderDiagnosticExport>,
}

#[derive(Debug, Serialize)]
struct ProviderDiagnosticExport {
    schema_version: u8,
    timestamp: DateTime<Utc>,
    provider: String,
    display_name: String,
    source: Option<String>,
    source_mode: String,
    auth: ProviderDiagnosticAuthSummary,
    usage: Option<ProviderDiagnosticUsageSummary>,
    fetch_attempts: Vec<ProviderDiagnosticFetchAttempt>,
    error: Option<ProviderDiagnosticError>,
    settings: ProviderDiagnosticSettingsSummary,
}

#[derive(Debug, Serialize)]
struct ProviderDiagnosticAuthSummary {
    configured: bool,
    modes: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ProviderDiagnosticUsageSummary {
    windows: Vec<ProviderDiagnosticRateWindow>,
    provider_cost_present: bool,
    account_present: bool,
    login_method_present: bool,
}

#[derive(Debug, Serialize)]
struct ProviderDiagnosticRateWindow {
    label: String,
    used_percent: f64,
    window_minutes: Option<u32>,
    resets_at: Option<DateTime<Utc>>,
    has_reset_description: bool,
}

#[derive(Debug, Serialize)]
struct ProviderDiagnosticFetchAttempt {
    kind: String,
    was_available: bool,
    error_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    strategy_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    strategy_outcome: Option<String>,
}

#[derive(Debug, Serialize)]
struct ProviderDiagnosticError {
    category: String,
    message: String,
}

#[derive(Debug, Serialize)]
struct ProviderDiagnosticSettingsSummary {
    enabled: bool,
    source_mode: String,
    cookie_source: String,
    api_region: String,
    supported_sources: Vec<String>,
}

pub async fn run(args: DiagnoseArgs) -> anyhow::Result<()> {
    let settings = Settings::load();
    let api_keys = ApiKeys::load();
    let manual_cookies = ManualCookies::load();
    let source_mode = SourceMode::parse(&args.source).unwrap_or(SourceMode::Auto);
    let provider_ids = select_providers(&args.provider, &settings)?;

    let mut diagnostics = Vec::with_capacity(provider_ids.len());
    for provider_id in provider_ids {
        diagnostics.push(
            collect_provider_diagnostic(
                provider_id,
                &settings,
                &api_keys,
                &manual_cookies,
                source_mode,
                effective_web_timeout(args.web_timeout),
            )
            .await,
        );
    }

    let export = ProviderDiagnosticBatchExport {
        schema_version: 1,
        timestamp: Utc::now(),
        diagnostics,
    };

    let json = super::to_json(&export, args.pretty).context("failed to serialize diagnostics")?;

    println!("{json}");
    Ok(())
}

fn select_providers(provider: &str, settings: &Settings) -> anyhow::Result<Vec<ProviderId>> {
    if provider.eq_ignore_ascii_case("all") {
        let enabled = settings.get_enabled_provider_ids();
        if enabled.is_empty() {
            return Ok(ProviderId::all().to_vec());
        }
        return Ok(enabled);
    }

    let id = ProviderId::from_cli_name(provider)
        .ok_or_else(|| anyhow::anyhow!("Unknown provider: {}", provider))?;
    Ok(vec![id])
}

/// The diagnostic's fetch settings, read from saved settings the same way as the app.
fn diagnostic_fetch_context(
    provider_id: ProviderId,
    settings: &Settings,
    api_keys: &ApiKeys,
    manual_cookies: &ManualCookies,
    source_mode: SourceMode,
    web_timeout: u64,
) -> FetchContext {
    // The saved cookie is passed under every cookie source. Without one, Manual
    // and off fail closed by the provider's rule, so neither scans browsers.
    let manual_cookie_header = manual_cookies
        .get(provider_id.cli_name())
        .map(ToOwned::to_owned);
    let saved_cookie = manual_cookie_header
        .as_deref()
        .is_some_and(|cookie| !cookie.trim().is_empty());
    let cookie_source = settings.cookie_source(provider_id);
    let manual_source = cookie_source == "manual";
    let saved_manual_cookie = manual_source && saved_cookie;
    let manual_cookie_missing = (manual_source || cookie_source == "off")
        && !saved_cookie
        && manual_cookie_fails_closed(
            instantiate_provider(provider_id).as_ref(),
            "manual",
            None,
            source_mode,
        );
    FetchContext {
        source_mode,
        web_timeout,
        manual_cookie_header,
        manual_cookie_missing,
        api_key: api_keys.get(provider_id.cli_name()).map(ToOwned::to_owned),
        workspace_id: settings
            .provider_config(provider_id)
            .and_then(|config| config.workspace_id.clone()),
        organization_id: Some(settings.organization_id(provider_id))
            .filter(|id| !id.is_empty())
            .map(str::to_string),
        // The User-Agent saved with manual cookies goes only with that saved cookie.
        manual_user_agent: Some(settings.manual_user_agent(provider_id))
            .filter(|agent| saved_manual_cookie && !agent.is_empty())
            .map(str::to_string),
        seat_credit_entitlement: settings.seat_credit_entitlement(provider_id),
        api_region: settings
            .provider_config(provider_id)
            .and_then(|config| config.api_region.clone()),
        gateway_url: settings
            .provider_config(provider_id)
            .and_then(|config| config.gateway_url.clone()),
        // Diagnostics keep the short optional-join grace (upstream #2583 gate).
        requires_optional_usage_completeness: false,
        optional_details_enabled: settings.optional_details_enabled(provider_id),
        ..FetchContext::default()
    }
}

async fn collect_provider_diagnostic(
    provider_id: ProviderId,
    settings: &Settings,
    api_keys: &ApiKeys,
    manual_cookies: &ManualCookies,
    source_mode: SourceMode,
    web_timeout: u64,
) -> ProviderDiagnosticExport {
    let provider = instantiate_provider(provider_id);
    let source_mode = configured_source_mode(provider_id, settings, source_mode);
    let ctx = diagnostic_fetch_context(
        provider_id,
        settings,
        api_keys,
        manual_cookies,
        source_mode,
        web_timeout,
    );
    let fetch_result = provider.fetch_usage(&ctx).await;
    let (usage, source, error, fetch_attempts) = match fetch_result {
        Ok(result) => {
            let source = Some(result.source_label.clone());
            (
                Some(usage_summary(&result)),
                source,
                None,
                vec![ProviderDiagnosticFetchAttempt {
                    kind: source_mode_name(source_mode).to_string(),
                    was_available: true,
                    error_category: None,
                    strategy_id: final_strategy_id(provider_id, Some(&result.source_label)),
                    strategy_outcome: final_strategy_outcome(provider_id, true),
                }],
            )
        }
        Err(err) => {
            let category = error_category(&err);
            (
                None,
                None,
                Some(ProviderDiagnosticError {
                    category: category.to_string(),
                    message: safe_error_message(&err),
                }),
                vec![ProviderDiagnosticFetchAttempt {
                    kind: source_mode_name(source_mode).to_string(),
                    was_available: false,
                    error_category: Some(category.to_string()),
                    strategy_id: None,
                    strategy_outcome: final_strategy_outcome(provider_id, false),
                }],
            )
        }
    };

    let auth = auth_summary(
        provider_id,
        settings,
        api_keys,
        manual_cookies,
        source.as_deref(),
    );

    ProviderDiagnosticExport {
        schema_version: 1,
        timestamp: Utc::now(),
        provider: provider_id.cli_name().to_string(),
        display_name: provider.metadata().display_name.to_string(),
        source,
        source_mode: source_mode_name(source_mode).to_string(),
        auth,
        usage,
        fetch_attempts,
        error,
        settings: settings_summary(provider_id, settings),
    }
}

fn configured_source_mode(
    provider_id: ProviderId,
    settings: &Settings,
    requested: SourceMode,
) -> SourceMode {
    if requested != SourceMode::Auto {
        return requested;
    }

    SourceMode::parse(settings.usage_source(provider_id)).unwrap_or(SourceMode::Auto)
}

/// Environment variable names that show a credential is available for a provider.
/// Returns mode names only; never the values. Values count only when trimmed non-empty.
fn env_auth_modes(
    provider_id: ProviderId,
    env: &std::collections::HashMap<String, String>,
    settings: &Settings,
) -> Vec<&'static str> {
    let has_value = |name: &str| env.get(name).is_some_and(|value| !value.trim().is_empty());
    let mut modes = Vec::new();

    match provider_id {
        ProviderId::Zai => {
            let configured_region = settings
                .provider_config(provider_id)
                .and_then(|config| config.api_region.as_deref())
                .map(str::trim)
                .filter(|raw| !raw.is_empty());
            let region = match configured_region {
                Some(raw) => ZaiRegion::from_settings_value(Some(raw)),
                None => ZaiSettingsReader::inferred_region(env),
            };
            let home_value = ["USERPROFILE", "HOME"]
                .iter()
                .find_map(|name| env.get(*name).filter(|value| !value.trim().is_empty()));
            let home = home_value.map(std::path::PathBuf::from).unwrap_or_default();
            if ZaiSettingsReader::api_token(env, &home, region).is_some() {
                modes.push("api_key");
            }
        }
        ProviderId::Doubao => {
            let direct_key = ["ARK_API_KEY", "DOUBAO_API_KEY", "VOLCENGINE_API_KEY"]
                .iter()
                .any(|name| has_value(name));
            let access_pair = (has_value("VOLCENGINE_ACCESS_KEY_ID")
                || has_value("DOUBAO_ACCESS_KEY_ID"))
                && (has_value("VOLCENGINE_SECRET_ACCESS_KEY")
                    || has_value("DOUBAO_SECRET_ACCESS_KEY"));
            if direct_key || access_pair {
                modes.push("api_key");
            }
        }
        ProviderId::DeepSeek => {
            if has_value("DEEPSEEK_API_KEY") || has_value("DEEPSEEK_KEY") {
                modes.push("api_key");
            }
        }
        ProviderId::StepFun => {
            if has_value("STEPFUN_OASIS_TOKEN") || has_value("STEPFUN_TOKEN") {
                modes.push("manual_cookie");
            }
        }
        ProviderId::MiniMax => {
            if has_value("MINIMAX_API_KEY") {
                modes.push("api_key");
            }
            if (has_value("MINIMAX_COOKIE") || has_value("MINIMAX_COOKIE_HEADER"))
                && settings.cookie_source(ProviderId::MiniMax) == "auto"
            {
                modes.push("manual_cookie");
            }
        }
        _ => {}
    }

    modes
}

/// A Doubao saved key that looks like an access key id (AKLT...) without its
/// secret is not a usable API key on its own.
fn is_doubao_access_key_id_only(key: &str) -> bool {
    let key = key.trim();
    key.starts_with("AKLT") && !key.contains('|') && !key.starts_with('{')
}

fn auth_summary(
    provider_id: ProviderId,
    settings: &Settings,
    api_keys: &ApiKeys,
    manual_cookies: &ManualCookies,
    resolved_source: Option<&str>,
) -> ProviderDiagnosticAuthSummary {
    let mut modes = Vec::new();
    let cli_name = provider_id.cli_name();

    let saved_api_key = if provider_id == ProviderId::Doubao {
        [
            api_keys.get(cli_name),
            Some(settings.api_token(provider_id).trim()).filter(|token| !token.is_empty()),
        ]
        .into_iter()
        .flatten()
        .any(|key| !is_doubao_access_key_id_only(key))
    } else {
        api_keys.has_key(cli_name) || !settings.api_token(provider_id).trim().is_empty()
    };
    if saved_api_key {
        modes.push("api_key".to_string());
    }
    if manual_cookies.get(cli_name).is_some()
        || !settings.manual_cookie_header(provider_id).trim().is_empty()
    {
        modes.push("manual_cookie".to_string());
    }
    let env: std::collections::HashMap<String, String> = std::env::vars().collect();
    let env_modes = env_auth_modes(provider_id, &env, settings);
    for mode in &env_modes {
        if !modes.iter().any(|existing| existing.as_str() == *mode) {
            modes.push(mode.to_string());
        }
    }
    if instantiate_provider(provider_id).supports_oauth() {
        modes.push("oauth_supported".to_string());
    }
    if instantiate_provider(provider_id).supports_cli() {
        modes.push("cli_supported".to_string());
    }
    if instantiate_provider(provider_id).supports_web() {
        modes.push("web_supported".to_string());
    }

    modes.sort();
    modes.dedup();

    ProviderDiagnosticAuthSummary {
        configured: resolved_source.is_some()
            || !env_modes.is_empty()
            || modes
                .iter()
                .any(|mode| matches!(mode.as_str(), "api_key" | "manual_cookie")),
        modes,
    }
}

fn settings_summary(
    provider_id: ProviderId,
    settings: &Settings,
) -> ProviderDiagnosticSettingsSummary {
    let provider = instantiate_provider(provider_id);
    ProviderDiagnosticSettingsSummary {
        enabled: settings.is_provider_enabled(provider_id),
        source_mode: settings.usage_source(provider_id).to_string(),
        cookie_source: settings.cookie_source(provider_id).to_string(),
        api_region: settings.api_region(provider_id).to_string(),
        supported_sources: provider
            .available_sources()
            .into_iter()
            .map(source_mode_name)
            .map(ToOwned::to_owned)
            .collect(),
    }
}

fn usage_summary(result: &ProviderFetchResult) -> ProviderDiagnosticUsageSummary {
    let usage = &result.usage;
    let mut windows = vec![rate_window_summary("primary", &usage.primary)];
    push_optional_window(&mut windows, "secondary", usage.secondary.as_ref());
    push_optional_window(
        &mut windows,
        "model_specific",
        usage.model_specific.as_ref(),
    );
    push_optional_window(&mut windows, "tertiary", usage.tertiary.as_ref());
    for extra in &usage.extra_rate_windows {
        windows.push(rate_window_summary(&extra.id, &extra.window));
    }

    ProviderDiagnosticUsageSummary {
        windows,
        provider_cost_present: cost_present(result.cost.as_ref()),
        account_present: usage.account_email.is_some() || usage.account_organization.is_some(),
        login_method_present: usage.login_method.is_some(),
    }
}

fn push_optional_window(
    windows: &mut Vec<ProviderDiagnosticRateWindow>,
    label: &str,
    window: Option<&RateWindow>,
) {
    if let Some(window) = window {
        windows.push(rate_window_summary(label, window));
    }
}

fn rate_window_summary(label: &str, window: &RateWindow) -> ProviderDiagnosticRateWindow {
    ProviderDiagnosticRateWindow {
        label: label.to_string(),
        used_percent: window.used_percent,
        window_minutes: window.window_minutes,
        resets_at: window.resets_at,
        has_reset_description: window.reset_description.is_some(),
    }
}

fn cost_present(cost: Option<&CostSnapshot>) -> bool {
    cost.is_some()
}

fn final_strategy_id(provider_id: ProviderId, source_label: Option<&str>) -> Option<String> {
    (provider_id == ProviderId::Antigravity)
        .then_some(source_label)
        .flatten()
        .and_then(crate::providers::antigravity::strategy_from_source_label)
        .map(|strategy| strategy.as_str().to_owned())
}

fn final_strategy_outcome(provider_id: ProviderId, succeeded: bool) -> Option<String> {
    (provider_id == ProviderId::Antigravity)
        .then(|| if succeeded { "success" } else { "error" }.to_string())
}

fn source_mode_name(mode: SourceMode) -> &'static str {
    match mode {
        SourceMode::Auto => "auto",
        SourceMode::OAuth => "oauth",
        SourceMode::Web => "web",
        SourceMode::Cli => "cli",
    }
}

fn error_category(err: &ProviderError) -> &'static str {
    match err {
        ProviderError::AuthRequired
        | ProviderError::OAuth(_)
        | ProviderError::OAuthExpired(_)
        | ProviderError::OAuthRevoked(_)
        | ProviderError::NoCookies
        | ProviderError::BrowserSignInRequired { .. } => "auth",
        ProviderError::OAuthTransient(_) => "api",
        ProviderError::Network(_) | ProviderError::Timeout => "network",
        ProviderError::OwnedTransport { source, .. } => error_category(source),
        ProviderError::NotInstalled(_) | ProviderError::UnsupportedSource(_) => "config",
        ProviderError::Parse(_) => "parse",
        ProviderError::Other(message) => {
            let lower = message.to_lowercase();
            if lower.contains("rate limit") || lower.contains("429") {
                "api"
            } else {
                "unknown"
            }
        }
    }
}

fn safe_error_message(err: &ProviderError) -> String {
    let message = err.to_string();
    if message.len() > 240 {
        format!("{}...", message.chars().take(237).collect::<String>())
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{RateWindow, UsageSnapshot};

    #[test]
    fn browser_sign_in_failures_count_as_auth() {
        let error = ProviderError::BrowserSignInRequired {
            message: "Sign in at the provider page in your browser.".to_string(),
            sign_in_url: "https://example.test/login".to_string(),
        };
        assert_eq!(error_category(&error), "auth");
    }

    #[test]
    fn diagnostic_context_carries_the_saved_openai_organization() {
        let mut settings = Settings::default();
        settings.set_organization_id(ProviderId::OpenAIApi, " org-fixture ");
        let ctx = diagnostic_fetch_context(
            ProviderId::OpenAIApi,
            &settings,
            &ApiKeys::default(),
            &ManualCookies::default(),
            SourceMode::Auto,
            30,
        );
        assert_eq!(ctx.organization_id.as_deref(), Some("org-fixture"));

        let unset = diagnostic_fetch_context(
            ProviderId::OpenAIApi,
            &Settings::default(),
            &ApiKeys::default(),
            &ManualCookies::default(),
            SourceMode::Auto,
            30,
        );
        assert_eq!(unset.organization_id, None);
    }

    fn manual_cookie_context(
        provider_id: ProviderId,
        cookie_source: &str,
        saved_cookie: Option<&str>,
        source_mode: SourceMode,
    ) -> FetchContext {
        let mut settings = Settings::default();
        settings.set_manual_user_agent(provider_id, " Mozilla/5.0 Edge fixture ");
        settings.set_cookie_source(provider_id, cookie_source);
        let mut cookies = ManualCookies::default();
        if let Some(cookie) = saved_cookie {
            cookies.set(provider_id.cli_name(), cookie);
        }
        diagnostic_fetch_context(
            provider_id,
            &settings,
            &ApiKeys::default(),
            &cookies,
            source_mode,
            30,
        )
    }

    /// Cookies off: diagnose keeps the requested source and sends no saved
    /// User-Agent. A saved cookie is passed, so WorkBuddy reads only that
    /// header; without one the gate is set. Either way it never scans browsers.
    fn assert_workbuddy_cookies_off_reads_no_browser(saved: Option<&str>, requested: SourceMode) {
        let ctx = manual_cookie_context(ProviderId::WorkBuddy, "off", saved, requested);
        assert_eq!(ctx.source_mode, requested);
        assert_eq!(ctx.manual_user_agent, None);
        assert_eq!(ctx.manual_cookie_header.as_deref(), saved);
        assert_eq!(ctx.manual_cookie_missing, saved.is_none());
        assert!(ctx.manual_cookie_header.is_some() || ctx.manual_cookie_missing);
    }

    #[test]
    fn diagnose_workbuddy_cookies_off_auto_with_a_saved_cookie_reads_no_browser() {
        assert_workbuddy_cookies_off_reads_no_browser(
            Some("synthetic-workbuddy-cookie"),
            SourceMode::Auto,
        );
    }

    #[test]
    fn diagnose_workbuddy_cookies_off_auto_without_a_saved_cookie_reads_no_browser() {
        assert_workbuddy_cookies_off_reads_no_browser(None, SourceMode::Auto);
    }

    #[test]
    fn diagnose_workbuddy_cookies_off_web_with_a_saved_cookie_reads_no_browser() {
        assert_workbuddy_cookies_off_reads_no_browser(
            Some("synthetic-workbuddy-cookie"),
            SourceMode::Web,
        );
    }

    #[test]
    fn diagnose_workbuddy_cookies_off_web_without_a_saved_cookie_reads_no_browser() {
        assert_workbuddy_cookies_off_reads_no_browser(None, SourceMode::Web);
    }

    /// Under cookies off, both CLI fetch contexts (diagnose, and usage/hooks via
    /// populate_saved_cookie) leave WorkBuddy no browser session to read, with
    /// or without a saved cookie, for Auto and Web.
    #[tokio::test]
    async fn cookies_off_cli_contexts_read_no_workbuddy_browser_session() {
        for requested in [SourceMode::Auto, SourceMode::Web] {
            for saved in [None, Some("synthetic-workbuddy-cookie")] {
                let ctx = manual_cookie_context(ProviderId::WorkBuddy, "off", saved, requested);
                assert_eq!(
                    crate::providers::workbuddy::test_support::browser_session_reads(&ctx).await,
                    0,
                    "diagnose {requested:?} saved={}",
                    saved.is_some()
                );

                let mut settings = Settings::default();
                settings.set_cookie_source(ProviderId::WorkBuddy, "off");
                let mut cookies = ManualCookies::default();
                if let Some(cookie) = saved {
                    cookies.set(ProviderId::WorkBuddy.cli_name(), cookie);
                }
                let mut usage_ctx = FetchContext {
                    source_mode: requested,
                    ..FetchContext::default()
                };
                crate::cli::fetch_context::populate_saved_cookie(
                    ProviderId::WorkBuddy,
                    &settings,
                    || cookies,
                    &mut usage_ctx,
                );
                assert_eq!(
                    crate::providers::workbuddy::test_support::browser_session_reads(&usage_ctx)
                        .await,
                    0,
                    "usage {requested:?} saved={}",
                    saved.is_some()
                );
            }
        }
    }

    #[test]
    fn diagnose_cookies_off_keeps_kimi_and_codex_key_lanes() {
        for provider in [ProviderId::Kimi, ProviderId::Codex] {
            let mut settings = Settings::default();
            settings.set_cookie_source(provider, "off");
            let mut keys = ApiKeys::default();
            keys.set(provider.cli_name(), "synthetic-key", None);
            let ctx = diagnostic_fetch_context(
                provider,
                &settings,
                &keys,
                &ManualCookies::default(),
                SourceMode::Auto,
                30,
            );
            assert_eq!(ctx.source_mode, SourceMode::Auto, "{provider:?}");
            assert_eq!(
                ctx.api_key.as_deref(),
                Some("synthetic-key"),
                "{provider:?}"
            );
            assert!(!ctx.manual_cookie_missing, "{provider:?}");
        }
    }

    #[test]
    fn diagnostic_context_sends_the_user_agent_only_with_the_saved_manual_cookie() {
        let manual = manual_cookie_context(
            ProviderId::WorkBuddy,
            "manual",
            Some("synthetic-workbuddy-cookie"),
            SourceMode::Web,
        );
        assert_eq!(
            manual.manual_user_agent.as_deref(),
            Some(" Mozilla/5.0 Edge fixture ")
        );
        assert!(!manual.manual_cookie_missing);

        let automatic = manual_cookie_context(
            ProviderId::WorkBuddy,
            "auto",
            Some("synthetic-workbuddy-cookie"),
            SourceMode::Web,
        );
        assert_eq!(automatic.manual_user_agent, None);
    }

    #[test]
    fn diagnostic_context_passes_the_saved_cookie_under_every_source() {
        for (cookie_source, expected) in [
            ("manual", Some("synthetic-workbuddy-cookie")),
            ("auto", Some("synthetic-workbuddy-cookie")),
            ("browser", Some("synthetic-workbuddy-cookie")),
            ("web", Some("synthetic-workbuddy-cookie")),
            ("off", Some("synthetic-workbuddy-cookie")),
        ] {
            let ctx = manual_cookie_context(
                ProviderId::WorkBuddy,
                cookie_source,
                Some("synthetic-workbuddy-cookie"),
                SourceMode::Web,
            );
            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                expected,
                "{cookie_source}"
            );
        }
    }

    #[test]
    fn diagnostic_context_fails_closed_without_a_saved_manual_cookie() {
        let missing = manual_cookie_context(ProviderId::WorkBuddy, "manual", None, SourceMode::Web);
        assert!(missing.manual_cookie_missing);
        assert_eq!(missing.manual_user_agent, None);

        // Automatic keeps its browser fallback.
        let automatic = manual_cookie_context(ProviderId::WorkBuddy, "auto", None, SourceMode::Web);
        assert!(!automatic.manual_cookie_missing);

        // As in the app, an opt-in web provider fails closed only when Web is selected.
        let opt_in_auto = manual_cookie_context(ProviderId::Zed, "manual", None, SourceMode::Auto);
        assert!(!opt_in_auto.manual_cookie_missing);
        let opt_in_web = manual_cookie_context(ProviderId::Zed, "manual", None, SourceMode::Web);
        assert!(opt_in_web.manual_cookie_missing);
    }

    #[test]
    fn source_mode_names_are_stable() {
        assert_eq!(source_mode_name(SourceMode::Auto), "auto");
        assert_eq!(source_mode_name(SourceMode::OAuth), "oauth");
        assert_eq!(source_mode_name(SourceMode::Web), "web");
        assert_eq!(source_mode_name(SourceMode::Cli), "cli");
    }

    #[test]
    fn antigravity_diagnostics_report_only_the_final_strategy() {
        assert_eq!(
            final_strategy_id(ProviderId::Antigravity, Some("cli")),
            Some("cli".to_string())
        );
        assert_eq!(
            final_strategy_outcome(ProviderId::Antigravity, true),
            Some("success".to_string())
        );
        assert_eq!(
            final_strategy_outcome(ProviderId::Antigravity, false),
            Some("error".to_string())
        );
        assert_eq!(
            final_strategy_id(ProviderId::Antigravity, Some("unknown")),
            None
        );
        assert_eq!(final_strategy_id(ProviderId::Grok, Some("cli")), None);
        assert_eq!(final_strategy_outcome(ProviderId::Grok, true), None);
    }

    #[test]
    fn diagnostic_usage_summary_does_not_export_identity_values() {
        let usage = UsageSnapshot::new(RateWindow::new(42.0))
            .with_email("person@example.com")
            .with_login_method("Team");
        let result = ProviderFetchResult::new(usage, "test");

        let value = serde_json::to_value(usage_summary(&result)).unwrap();
        let text = value.to_string();

        assert!(value["account_present"].as_bool().unwrap());
        assert!(value["login_method_present"].as_bool().unwrap());
        assert!(!text.contains("person@example.com"));
        assert!(!text.contains("Team"));
    }

    #[test]
    fn provider_selection_accepts_aliases() {
        let settings = Settings::default();
        assert_eq!(
            select_providers("anthropic", &settings).unwrap(),
            vec![ProviderId::Claude]
        );
    }

    #[test]
    fn provider_selection_defaults_to_enabled_providers() {
        let settings = Settings::default();
        let selected = select_providers("all", &settings).unwrap();
        assert!(!selected.is_empty());
    }

    fn env_map(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn env_auth_modes_zai_region_selects_bigmodel_key() {
        let env = env_map(&[("BIGMODEL_API_KEY", "fixture")]);
        let mut settings = Settings::default();
        settings.set_api_region(ProviderId::Zai, "bigmodel-cn");
        assert_eq!(
            env_auth_modes(ProviderId::Zai, &env, &settings),
            vec!["api_key"]
        );

        settings.set_api_region(ProviderId::Zai, "global");
        assert!(env_auth_modes(ProviderId::Zai, &env, &settings).is_empty());
    }

    #[test]
    fn env_auth_modes_zai_infers_region_from_host() {
        let env = env_map(&[
            ("Z_AI_API_HOST", "open.bigmodel.cn"),
            ("BIGMODEL_API_KEY", "fixture"),
        ]);
        let settings = Settings::default();
        assert_eq!(
            env_auth_modes(ProviderId::Zai, &env, &settings),
            vec!["api_key"]
        );
    }

    #[test]
    fn env_auth_modes_deepseek_and_stepfun() {
        let settings = Settings::default();
        let deepseek = env_map(&[("DEEPSEEK_API_KEY", "fixture")]);
        assert_eq!(
            env_auth_modes(ProviderId::DeepSeek, &deepseek, &settings),
            vec!["api_key"]
        );

        let stepfun = env_map(&[("STEPFUN_TOKEN", "fixture")]);
        assert_eq!(
            env_auth_modes(ProviderId::StepFun, &stepfun, &settings),
            vec!["manual_cookie"]
        );

        let stepfun_username = env_map(&[("STEPFUN_USERNAME", "fixture")]);
        assert!(env_auth_modes(ProviderId::StepFun, &stepfun_username, &settings).is_empty());
    }

    #[test]
    fn env_auth_modes_doubao_needs_key_or_access_pair() {
        let settings = Settings::default();
        let pair = env_map(&[
            ("VOLCENGINE_ACCESS_KEY_ID", "fixture"),
            ("VOLCENGINE_SECRET_ACCESS_KEY", "fixture"),
        ]);
        assert_eq!(
            env_auth_modes(ProviderId::Doubao, &pair, &settings),
            vec!["api_key"]
        );

        let access_id_only = env_map(&[("VOLCENGINE_ACCESS_KEY_ID", "fixture")]);
        assert!(env_auth_modes(ProviderId::Doubao, &access_id_only, &settings).is_empty());
    }

    #[test]
    fn env_auth_modes_minimax_cookie_needs_auto_source() {
        let env = env_map(&[("MINIMAX_COOKIE", "fixture")]);
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::MiniMax, "auto");
        assert_eq!(
            env_auth_modes(ProviderId::MiniMax, &env, &settings),
            vec!["manual_cookie"]
        );

        settings.set_cookie_source(ProviderId::MiniMax, "manual");
        assert!(env_auth_modes(ProviderId::MiniMax, &env, &settings).is_empty());
    }

    #[test]
    fn doubao_saved_access_key_id_is_not_configured() {
        let mut keys = ApiKeys::default();
        keys.set(ProviderId::Doubao.cli_name(), "AKLT-fixture", None);
        let summary = auth_summary(
            ProviderId::Doubao,
            &Settings::default(),
            &keys,
            &ManualCookies::default(),
            None,
        );
        assert!(!summary.modes.iter().any(|mode| mode == "api_key"));
        assert!(!summary.configured);
    }

    #[test]
    fn serialized_auth_summary_never_contains_secret_values() {
        let mut keys = ApiKeys::default();
        keys.set(ProviderId::DeepSeek.cli_name(), "fixture", None);
        let summary = auth_summary(
            ProviderId::DeepSeek,
            &Settings::default(),
            &keys,
            &ManualCookies::default(),
            None,
        );
        let serialized = serde_json::to_string(&summary).unwrap();
        assert!(!serialized.contains("fixture"));
    }
}
