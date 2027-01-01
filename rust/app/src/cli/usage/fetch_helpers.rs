//! Fetch plumbing shared by the text, JSON, and toon output paths.

use super::UsageCommand;
use super::render::{
    render_brief_text, render_json_result, render_text_error, render_text_with_status,
};
pub(super) use crate::cli::fetch_context::populate_saved_cookie;
use crate::cli::fetch_context::{
    populate_api_region_from_settings, skip_browser_without_saved_cookie,
};
use crate::cli_usage_cache;
use crate::core::{
    ProviderFetchResult, ProviderId, TokenAccountKind, TokenAccountOverride, TokenAccountStore,
    TokenAccountSupport,
};
use crate::providers::{
    close_unknown_account_lanes, instantiate_provider, manual_cookie_keeps_auto,
    unreadable_accounts_fail_closed,
};
use crate::settings::{ApiKeys, ManualCookies, Settings};
use crate::status::{ProviderStatus as StatusInfo, fetch_provider_status};

/// `source_label_suffix` is appended to the source label of the usage that
/// answers (for example ` (claude-swap fallback)`); pass `""` for none.
pub async fn fetch_provider_text_output(
    provider_id: ProviderId,
    command: &UsageCommand,
    source_label_suffix: &str,
) -> String {
    match fetch_provider_result(provider_id, command, source_label_suffix).await {
        Ok((result, status)) => {
            if command.brief {
                render_brief_text(provider_id, &result)
            } else {
                render_text_with_status(
                    provider_id,
                    &result,
                    status.as_ref(),
                    command.use_color,
                    command.weekly_work_days,
                )
            }
        }
        Err(e) => match app_cache_fallback(provider_id, command, &e).await {
            Some(mut fallback) => {
                fallback.result.source_label.push_str(source_label_suffix);
                render_app_cache_text(provider_id, command, &fallback)
            }
            None => render_text_error(provider_id, &e.to_string(), command.use_color),
        },
    }
}

pub async fn fetch_provider_json_output(
    provider_id: ProviderId,
    command: &UsageCommand,
    source_label_suffix: &str,
) -> serde_json::Value {
    match fetch_provider_result(provider_id, command, source_label_suffix).await {
        Ok((result, status)) => render_json_result(
            provider_id,
            result,
            status.as_ref(),
            command.weekly_work_days,
        ),
        Err(e) => match app_cache_fallback(provider_id, command, &e).await {
            Some(mut fallback) => {
                fallback.result.source_label.push_str(source_label_suffix);
                render_app_cache_json(provider_id, command, fallback)
            }
            None => crate::cli::error_kind::usage_error_row(provider_id, &e),
        },
    }
}

/// Usage served from the desktop app's cache after a failed fetch.
pub(super) struct AppCacheFallback {
    pub(super) result: ProviderFetchResult,
    pub(super) age_seconds: i64,
    pub(super) status: Option<StatusInfo>,
}

/// The app-cache answer for a failed default-account fetch (upstream
/// `CLIUsageCache.fallbackReader`), or `None` to report the error.
pub(super) async fn app_cache_fallback(
    provider_id: ProviderId,
    command: &UsageCommand,
    error: &anyhow::Error,
) -> Option<AppCacheFallback> {
    let provider_error = error.downcast_ref::<crate::core::ProviderError>()?;
    let hit = cli_usage_cache::fallback_hit(
        command.app_cache_gate(),
        provider_id,
        provider_error,
        command.app_cache_path.as_deref(),
        chrono::Utc::now(),
    )?;
    let status = if command.fetch_status {
        fetch_provider_status(provider_id).await
    } else {
        None
    };
    Some(AppCacheFallback {
        // Cached rows can be up to MAXIMUM_AGE_SECONDS old, so they must not
        // feed pace or run-out advice.
        result: ProviderFetchResult::new(hit.usage, cli_usage_cache::SOURCE_LABEL)
            .with_non_authoritative_pace(),
        age_seconds: hit.age_seconds,
        status,
    })
}

pub(super) fn render_app_cache_json(
    provider_id: ProviderId,
    command: &UsageCommand,
    fallback: AppCacheFallback,
) -> serde_json::Value {
    let mut row = render_json_result(
        provider_id,
        fallback.result,
        fallback.status.as_ref(),
        command.weekly_work_days,
    );
    row["ageSeconds"] = serde_json::json!(fallback.age_seconds);
    row
}

pub(super) fn render_app_cache_text(
    provider_id: ProviderId,
    command: &UsageCommand,
    fallback: &AppCacheFallback,
) -> String {
    let note = app_cache_note(fallback.age_seconds);
    if command.brief {
        return format!(
            "{} ({note})",
            render_brief_text(provider_id, &fallback.result)
        );
    }
    let mut text = render_text_with_status(
        provider_id,
        &fallback.result,
        fallback.status.as_ref(),
        command.use_color,
        command.weekly_work_days,
    );
    text.push_str(&format!("\n  {note}"));
    text
}

fn app_cache_note(age_seconds: i64) -> String {
    let age = if age_seconds < 60 {
        format!("{age_seconds}s")
    } else {
        format!("{}m", age_seconds / 60)
    };
    format!(
        "Cached by the CodexBar app {age} ago (credentials could not be decrypted in this session)."
    )
}

pub async fn fetch_provider_result(
    provider_id: ProviderId,
    command: &UsageCommand,
    source_label_suffix: &str,
) -> anyhow::Result<(ProviderFetchResult, Option<StatusInfo>)> {
    let provider = instantiate_provider(provider_id);
    let status_future = command
        .fetch_status
        .then(|| fetch_provider_status(provider_id));
    let settings = Settings::load();
    let accounts = load_cli_accounts(provider_id, &settings, command.account.as_deref())?;
    let ctx = usage_fetch_context(
        provider_id,
        command,
        &settings,
        accounts.as_ref(),
        || {
            ApiKeys::load()
                .get(provider_id.cli_name())
                .map(str::to_string)
        },
        ManualCookies::load,
    )?;
    let mut result =
        crate::browser::choice::scoped_for(provider_id, provider.fetch_usage(&ctx)).await?;
    result.source_label.push_str(source_label_suffix);
    let status = if let Some(fut) = status_future {
        fut.await
    } else {
        None
    };
    Ok((result, status))
}

/// The context `codexbar usage` fetches with, from the command, saved
/// settings, the provider's token accounts, the stored API key and the saved
/// manual cookies.
pub(super) fn usage_fetch_context(
    provider_id: ProviderId,
    command: &UsageCommand,
    settings: &Settings,
    accounts: Option<&crate::core::ProviderAccountData>,
    stored_key: impl FnOnce() -> Option<String>,
    saved_cookies: impl FnOnce() -> ManualCookies,
) -> anyhow::Result<crate::core::FetchContext> {
    let mut ctx = command.ctx.clone();
    apply_saved_source(provider_id, settings, &mut ctx);
    let account_ref = command.account.as_deref();
    let account_projected =
        project_cli_account(provider_id, settings, accounts, account_ref, &mut ctx)?;
    populate_api_region_from_settings(provider_id, settings, &mut ctx);
    let mut account_supplied_key = false;
    if !account_projected && ctx.api_key.is_none() {
        let (api_key, account_kind) = cli_api_key(provider_id, accounts, account_ref, stored_key)?;
        ctx.api_key = api_key;
        account_supplied_key = account_kind.is_some();
    }
    // After the account step, so a selected account's credential is known.
    // Every selection runs the same cookie step; only a plain fetch may use
    // the saved manual cookie.
    let saved_cookie_allowed =
        !account_projected && command.account.is_none() && !command.all_accounts;
    // One read, so the header and the no-browser step agree. A saved cookie
    // this fetch may not use counts as none in both.
    let saved_cookies = std::cell::LazyCell::new(|| {
        if saved_cookie_allowed {
            saved_cookies()
        } else {
            ManualCookies::default()
        }
    });
    populate_saved_cookie(
        provider_id,
        settings,
        || ManualCookies::clone(&saved_cookies),
        &mut ctx,
    );
    let account_selected = account_ref.is_some()
        || settings
            .selected_token_account(provider_id, accounts)
            .is_some();
    skip_browser_without_saved_cookie(
        provider_id,
        settings,
        account_selected,
        || ManualCookies::clone(&saved_cookies),
        &mut ctx,
    );
    populate_saved_organization(
        provider_id,
        settings,
        account_projected || account_supplied_key,
        &mut ctx,
    );
    // An unreadable account store already failed the command.
    ctx.key_lane_allowed = true;
    Ok(ctx)
}

/// One read of a provider's token accounts, or why it failed.
pub(crate) type LoadedAccounts = anyhow::Result<Option<crate::core::ProviderAccountData>>;

/// The token account and stored API key a plain fetch of one provider runs
/// with, as `codexbar usage` applies them. `serve` `/usage` calls this too, so a
/// login saved by `config login` (Copilot) or a stored key reaches the provider
/// on the poll path as well.
pub(crate) fn apply_stored_credentials(
    provider_id: ProviderId,
    settings: &Settings,
    accounts: &LoadedAccounts,
    ctx: &mut crate::core::FetchContext,
) -> anyhow::Result<()> {
    let accounts = accounts
        .as_ref()
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    apply_credentials(
        provider_id,
        settings,
        accounts.as_ref(),
        || {
            ApiKeys::load()
                .get(provider_id.cli_name())
                .map(str::to_string)
        },
        ctx,
    )
}

/// A request without its own source follows the saved usage source, for a
/// provider that keeps its key lane with cookies off: a saved API source reads
/// no browser and a saved Web source sends no key.
fn apply_saved_source(
    provider_id: ProviderId,
    settings: &Settings,
    ctx: &mut crate::core::FetchContext,
) {
    let provider = instantiate_provider(provider_id);
    if ctx.source_mode == crate::core::SourceMode::Auto
        && provider.cookies_off_keeps_key_lane()
        && let Some(saved) = crate::core::SourceMode::parse(settings.usage_source(provider_id))
        && provider.available_sources().contains(&saved)
    {
        ctx.source_mode = saved;
    }
}

/// Give `serve`, `guard`, `hooks` and `diagnose` the source, account, key and
/// cookie rules of `codexbar usage` for a provider that keeps its key lane with
/// cookies off: a selected account is the only one read, and Off reads no
/// browser. Every other cookie provider gets its saved cookie under a Manual
/// source, or fails closed under an empty Manual source. A provider that keeps
/// Auto under Manual without a saved cookie reads no browser either. A selected
/// session account is applied before the saved cookie, as in `codexbar usage`.
/// `load_cookies` gives the saved cookies, or a caller's own read of them, and
/// runs at most once.
pub(crate) fn scope_key_lane(
    provider_id: ProviderId,
    settings: &Settings,
    load_cookies: impl FnOnce() -> ManualCookies,
    ctx: &mut crate::core::FetchContext,
) {
    let provider = instantiate_provider(provider_id);
    let projects_account = !provider.cookies_off_keeps_key_lane()
        && ctx.manual_cookie_header.is_none()
        && !ctx.manual_cookie_missing
        && !ctx.token_account_isolated;
    let accounts = if provider.cookies_off_keeps_key_lane()
        || projects_account
        || manual_cookie_keeps_auto(
            provider.as_ref(),
            settings.cookie_source(provider_id),
            ctx.manual_cookie_header.as_deref(),
            ctx.source_mode,
        ) {
        load_cli_accounts(provider_id, settings, None)
    } else {
        Ok(None)
    };
    if projects_account
        && let Err(error) = project_cli_account(
            provider_id,
            settings,
            accounts.as_ref().ok().and_then(Option::as_ref),
            None,
            ctx,
        )
    {
        tracing::warn!(provider = provider_id.cli_name(), %error, "selected account unavailable");
        close_unknown_account_lanes(ctx);
        return;
    }
    scope_key_lane_to(provider_id, settings, &accounts, load_cookies, ctx);
}

/// [`scope_key_lane`] with accounts the caller already read, so the account
/// it names elsewhere is the one fetched. Only a provider that keeps its key
/// lane, or keeps Auto under Manual without a saved cookie, uses them.
pub(crate) fn scope_key_lane_to(
    provider_id: ProviderId,
    settings: &Settings,
    accounts: &LoadedAccounts,
    load_cookies: impl FnOnce() -> ManualCookies,
    ctx: &mut crate::core::FetchContext,
) {
    let provider = instantiate_provider(provider_id);
    if !provider.cookies_off_keeps_key_lane() {
        let saved_cookies = std::cell::LazyCell::new(load_cookies);
        populate_saved_cookie(
            provider_id,
            settings,
            || ManualCookies::clone(&saved_cookies),
            ctx,
        );
        let accounts = accounts.as_ref().ok().and_then(Option::as_ref);
        skip_browser_without_saved_cookie(
            provider_id,
            settings,
            settings
                .selected_token_account(provider_id, accounts)
                .is_some(),
            || ManualCookies::clone(&saved_cookies),
            ctx,
        );
        return;
    }
    apply_saved_source(provider_id, settings, ctx);
    if let Err(error) = apply_stored_credentials(provider_id, settings, accounts, ctx) {
        tracing::warn!(provider = provider_id.cli_name(), %error, "selected account unavailable");
        close_unknown_account_lanes(ctx);
        return;
    }
    populate_saved_cookie(provider_id, settings, load_cookies, ctx);
    ctx.key_lane_allowed = true;
}

pub(super) fn apply_credentials(
    provider_id: ProviderId,
    settings: &Settings,
    accounts: Option<&crate::core::ProviderAccountData>,
    stored_key: impl FnOnce() -> Option<String>,
    ctx: &mut crate::core::FetchContext,
) -> anyhow::Result<()> {
    let account_projected = project_cli_account(provider_id, settings, accounts, None, ctx)?;
    populate_api_region_from_settings(provider_id, settings, ctx);
    if !account_projected && ctx.api_key.is_none() {
        ctx.api_key = cli_api_key(provider_id, accounts, None, stored_key)?.0;
    }
    Ok(())
}

/// The provider's token accounts, when it supports them.
pub(crate) fn load_cli_accounts(
    provider_id: ProviderId,
    settings: &Settings,
    account_ref: Option<&str>,
) -> LoadedAccounts {
    if !TokenAccountSupport::is_supported(provider_id) {
        return Ok(None);
    }
    accounts_or_error(
        provider_id,
        settings,
        account_ref,
        TokenAccountStore::new().load_provider(provider_id),
    )
}

/// An unreadable store fails a fetch that names an account, and one whose
/// provider could answer with a key in place of the account selected there. It
/// is skipped otherwise.
pub(super) fn accounts_or_error(
    provider_id: ProviderId,
    settings: &Settings,
    account_ref: Option<&str>,
    loaded: Result<crate::core::ProviderAccountData, crate::core::TokenAccountError>,
) -> LoadedAccounts {
    match loaded {
        Ok(data) => Ok(Some(data)),
        Err(error)
            if account_ref.is_some() || unreadable_accounts_fail_closed(provider_id, settings) =>
        {
            Err(error.into())
        }
        Err(_) => Ok(None),
    }
}

/// The saved organization, trimmed, as the app sends it. A selected token
/// account clears it (upstream: an account never inherits an organization).
pub(super) fn populate_saved_organization(
    provider: ProviderId,
    settings: &Settings,
    account_selected: bool,
    ctx: &mut crate::core::FetchContext,
) {
    let organization = settings.organization_id(provider).trim();
    ctx.organization_id =
        (!account_selected && !organization.is_empty()).then(|| organization.to_owned());
}

/// Apply the selected labeled account to the same route used by the desktop
/// shell. The three v0.65 account-source ports require provider-specific route
/// selection in addition to the shared credential injection.
fn project_cli_account(
    provider: ProviderId,
    settings: &Settings,
    accounts: Option<&crate::core::ProviderAccountData>,
    account_ref: Option<&str>,
    ctx: &mut crate::core::FetchContext,
) -> anyhow::Result<bool> {
    let flagged = TokenAccountSupport::for_provider(provider)
        .is_some_and(|support| support.cli_projects_account);
    if !matches!(
        provider,
        ProviderId::Kimi | ProviderId::Doubao | ProviderId::OpenCodeGo
    ) && !flagged
    {
        return Ok(false);
    }
    // With cookies off the account's session is not sent. A provider with a key
    // lane still learns that an account is selected, so it never answers with a
    // key that may belong to another one.
    let cookies_off = flagged && settings.cookie_source(provider) == "off";
    if cookies_off && !instantiate_provider(provider).cookies_off_keeps_key_lane() {
        return Ok(false);
    }
    let Some(data) = accounts else {
        return Ok(false);
    };
    if data.accounts.is_empty() {
        if account_ref.is_some() {
            anyhow::bail!(
                "No token accounts configured for {}",
                provider.display_name()
            );
        }
        return Ok(false);
    }
    let account = if let Some(account_ref) = account_ref {
        find_token_account(data, account_ref)?
    } else {
        let active = data.active_account().ok_or_else(|| {
            anyhow::anyhow!("No active token account for {}", provider.display_name())
        })?;
        if settings.token_account_is_inactive(provider, active) {
            return Ok(false);
        }
        active
    }
    .clone();
    project_token_account(provider, &account, ctx);
    if cookies_off {
        ctx.manual_cookie_header = None;
        ctx.manual_cookie_missing = true;
    }
    if flagged && instantiate_provider(provider).accepts_manual_user_agent() {
        ctx.manual_user_agent = Some(settings.manual_user_agent(provider))
            .filter(|agent| !agent.is_empty())
            .map(str::to_owned);
    }
    Ok(true)
}

pub(super) fn project_token_account(
    provider: ProviderId,
    account: &crate::core::TokenAccount,
    ctx: &mut crate::core::FetchContext,
) {
    let projected = TokenAccountOverride::from_account(provider, account.clone());
    let effective_source_mode = projected.effective_source_mode(ctx.source_mode);
    ctx.token_account_kind = Some(projected.kind);
    ctx.token_account_isolated = true;
    ctx.api_key = projected
        .env_override
        .as_ref()
        .and_then(|env| env.values().next().cloned());
    ctx.manual_cookie_header = projected.cookie_header;
    ctx.auto_prefer_web = projected.kind == TokenAccountKind::Cookie;

    if let Some(source_mode) = effective_source_mode {
        ctx.source_mode = source_mode;
    }
}

/// Resolve an API key from token accounts (active or `--account`) then stored
/// keys, with the selected account's kind when the account supplied the key.
///
/// Token-account env injection takes precedence over `api_keys.json` so multi-key
/// providers (OpenRouter, z.ai, ...) honor the selected labeled account.
pub(super) fn cli_api_key(
    provider_id: ProviderId,
    accounts: Option<&crate::core::ProviderAccountData>,
    account_ref: Option<&str>,
    stored_key: impl FnOnce() -> Option<String>,
) -> anyhow::Result<(Option<String>, Option<TokenAccountKind>)> {
    let Some(data) = accounts.filter(|data| !data.accounts.is_empty()) else {
        return Ok((stored_key(), None));
    };
    let account = if let Some(account_ref) = account_ref {
        find_token_account(data, account_ref)?
    } else {
        data.active_account().ok_or_else(|| {
            anyhow::anyhow!("No active token account for {}", provider_id.display_name())
        })?
    };
    let key = TokenAccountSupport::env_override(provider_id, &account.token)
        .and_then(|env| env.into_values().next());
    // The account's kind goes along only when its key is the one used.
    match key {
        Some(key) => Ok((
            Some(key),
            Some(TokenAccountSupport::account_kind(
                provider_id,
                &account.token,
            )),
        )),
        None => Ok((stored_key(), None)),
    }
}

pub(super) fn find_token_account<'a>(
    data: &'a crate::core::ProviderAccountData,
    account_ref: &str,
) -> anyhow::Result<&'a crate::core::TokenAccount> {
    if let Ok(idx) = account_ref.parse::<usize>()
        && idx > 0
        && idx <= data.accounts.len()
    {
        return Ok(&data.accounts[idx - 1]);
    }
    if let Some(account) = data
        .accounts
        .iter()
        .find(|a| a.label.eq_ignore_ascii_case(account_ref))
    {
        return Ok(account);
    }
    anyhow::bail!(
        "Account '{}' not found. Use 'codexbar account list <provider>' to see accounts.",
        account_ref
    )
}
