//! `codexbar hooks` — list / enable / disable / test / watch external hook rules.

use super::fetch_context::effective_web_timeout;
use super::print_json;
use super::usage::{
    LoadedAccounts, ProviderSelection, apply_stored_credentials, load_cli_accounts,
    scope_key_lane_to,
};
use clap::{Args, Subcommand};
use serde::Serialize;
use std::time::Duration;

use crate::core::{
    FetchContext, HookEvent, HookEventType, HookProviderObservation, HookProviderStatus,
    HookQuotaLaneKey, HookQuotaLaneObservation, HookQuotaWindow, HookRateLimiter, HookRunner,
    HookTransitionDetector, HooksConfig, ProviderError, ProviderId, RateWindow, SourceMode,
    TokenAccountKind, TokenAccountSupport,
};
use crate::providers::{
    close_unknown_account_lanes, instantiate_provider, token_account_session_is_passive,
};
use crate::settings::{ApiKeys, ManualCookies, Settings};
use crate::status::{StatusIndicator, fetch_provider_status};

#[derive(Args, Debug, Clone)]
pub struct HooksArgs {
    #[command(subcommand)]
    pub command: HooksCommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum HooksCommand {
    /// Print configured hook rules
    List(HooksOutputArgs),
    /// Enable hooks in hooks.json (master switch)
    Enable(HooksOutputArgs),
    /// Disable hooks in hooks.json (master switch)
    Disable(HooksOutputArgs),
    /// Run matching rules for a sample event
    Test(HooksTestArgs),
    /// Continuously poll providers and fire hooks on real transitions
    Watch(HooksWatchArgs),
}

/// `--json` / `--pretty`, shared by `hooks list|enable|disable|test`.
#[derive(Args, Debug, Clone)]
pub struct HooksOutputArgs {
    /// Emit JSON
    #[arg(long)]
    pub json: bool,
    /// Pretty-print JSON
    #[arg(long)]
    pub pretty: bool,
}

#[derive(Args, Debug, Clone)]
pub struct HooksTestArgs {
    /// Event name (quota_low, quota_reached, quota_reset, usage_updated, provider_unavailable, provider_recovered, refresh_failed)
    pub event: String,
    /// Provider CLI name
    #[arg(long)]
    pub provider: String,
    #[command(flatten)]
    pub output: HooksOutputArgs,
}

/// Default poll period (seconds). Longer than serve cache TTL — watch originates
/// traffic against every enabled provider on every tick.
pub const HOOKS_WATCH_DEFAULT_INTERVAL: u64 = 300;
/// Floor for `--interval`. Rejected rather than clamped.
pub const HOOKS_WATCH_MINIMUM_INTERVAL: u64 = 60;

#[derive(Args, Debug, Clone)]
pub struct HooksWatchArgs {
    /// Poll period in seconds (default 300, minimum 60)
    #[arg(long, default_value_t = HOOKS_WATCH_DEFAULT_INTERVAL)]
    pub interval: u64,

    /// Provider CLI name(s), `both` (codex + claude) or `all`; comma-separated or repeated. Default: enabled providers.
    #[arg(long, value_delimiter = ',')]
    pub provider: Vec<String>,

    /// Emit JSON hook events
    #[arg(long)]
    pub json: bool,

    /// Pretty-print JSON
    #[arg(long)]
    pub pretty: bool,

    /// Print fetch diagnostics
    #[arg(long)]
    pub verbose: bool,

    /// Web fetch timeout in seconds (default 60)
    #[arg(long = "web-timeout", default_value_t = 60)]
    pub web_timeout: u64,

    /// Data source: auto, web, cli, oauth (auto follows a saved Mistral usage source)
    #[arg(long, default_value = "auto", value_parser = ["auto", "web", "cli", "oauth"])]
    pub source: String,
}

#[derive(Debug, Serialize)]
struct HooksListJson {
    enabled: bool,
    settings_hooks_enabled: bool,
    path: Option<String>,
    rules: Vec<HookRuleListItem>,
}

#[derive(Debug, Serialize)]
struct HookRuleListItem {
    enabled: bool,
    event: Option<String>,
    events: Vec<String>,
    provider: Option<String>,
    executable: String,
    arguments: Vec<String>,
    timeout_secs: u64,
}

#[derive(Debug, Serialize)]
struct HookTestResult {
    executable: String,
    event: String,
    provider: String,
    ok: bool,
    error: Option<String>,
}

pub async fn run(args: HooksArgs) -> anyhow::Result<()> {
    match args.command {
        HooksCommand::List(a) => run_list(a),
        HooksCommand::Enable(a) => run_set_enabled(true, a),
        HooksCommand::Disable(a) => run_set_enabled(false, a),
        HooksCommand::Test(a) => run_test(a),
        HooksCommand::Watch(a) => run_watch(a).await,
    }
}

/// Continuously poll providers and dispatch hooks on real quota/status transitions.
async fn run_watch(args: HooksWatchArgs) -> anyhow::Result<()> {
    // Validate command-only args before reading config (upstream ordering).
    let interval = decode_hooks_watch_interval(args.interval)?;
    let explicit = decode_hooks_watch_providers(&args.provider)?;

    let hooks = HooksConfig::load();
    let settings = Settings::load();
    let providers = resolve_hooks_watch_providers(explicit, &settings)?;

    if !hooks.enabled {
        anyhow::bail!("Hooks are disabled. Run `codexbar hooks enable` first.");
    }
    if hooks.events.is_empty() {
        anyhow::bail!("No hook rules configured. See `codexbar hooks list`.");
    }

    let (stop_tx, mut stop) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        // Best-effort signal wait; no signal just means the loop stops when hooks finish.
        let _signal = tokio::signal::ctrl_c().await;
        stop_tx.send_replace(true);
    });

    let mut detector = HookTransitionDetector::new();
    let rate_limiter = HookRateLimiter::default();
    let source_mode = SourceMode::parse(&args.source).unwrap_or(SourceMode::Auto);

    if !args.json {
        let names = providers
            .iter()
            .map(|p| p.cli_name())
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "Watching {} provider(s) every {}s: {}",
            providers.len(),
            interval.as_secs(),
            names
        );
        println!("Press Ctrl-C to stop.");
    }

    while !*stop.borrow() {
        for provider in &providers {
            if *stop.borrow() {
                break;
            }
            let observation = hooks_watch_observation(
                *provider,
                &settings,
                source_mode,
                effective_web_timeout(args.web_timeout),
                args.verbose,
            )
            .await;

            let dispatches = detector.evaluate(&observation, &hooks);
            for dispatch in dispatches {
                report_hook_event(&dispatch.event, args.json, args.pretty)?;
                let dispatch_config = match &dispatch.rules {
                    Some(rules) => HooksConfig {
                        enabled: true,
                        events: rules.clone(),
                    },
                    None => hooks.clone(),
                };
                HookRunner::dispatch(
                    &dispatch.event,
                    &dispatch_config,
                    &rate_limiter,
                    dispatch.rate_limit_scope.as_deref(),
                );
            }
        }

        if *stop.borrow() {
            break;
        }
        sleep_interruptibly(interval, &mut stop).await;
    }

    Ok(())
}

fn decode_hooks_watch_interval(raw: u64) -> anyhow::Result<Duration> {
    if raw < HOOKS_WATCH_MINIMUM_INTERVAL {
        anyhow::bail!(
            "--interval must be at least {} seconds.",
            HOOKS_WATCH_MINIMUM_INTERVAL
        );
    }
    Ok(Duration::from_secs(raw))
}

fn decode_hooks_watch_providers(names: &[String]) -> anyhow::Result<Option<Vec<ProviderId>>> {
    if names.is_empty() {
        return Ok(None);
    }
    let mut selected = Vec::new();
    for name in names {
        let ids = match name.to_ascii_lowercase().as_str() {
            "both" => ProviderSelection::Both.as_list(),
            "all" => ProviderSelection::All.as_list(),
            other => vec![
                ProviderId::from_cli_name(other)
                    .ok_or_else(|| anyhow::anyhow!("Unknown provider: {name}"))?,
            ],
        };
        for id in ids {
            if !selected.contains(&id) {
                selected.push(id);
            }
        }
    }
    Ok(Some(selected))
}

fn resolve_hooks_watch_providers(
    explicit: Option<Vec<ProviderId>>,
    settings: &Settings,
) -> anyhow::Result<Vec<ProviderId>> {
    if let Some(list) = explicit {
        return Ok(list);
    }
    let enabled = settings.get_enabled_provider_ids();
    if enabled.is_empty() {
        anyhow::bail!("No providers are enabled.");
    }
    Ok(enabled)
}

/// The hook watcher's fetch settings, read from saved settings the same way as
/// the app, before the saved cookie step.
fn base_hooks_context(
    provider_id: ProviderId,
    settings: &Settings,
    api_key: Option<String>,
    source_mode: SourceMode,
    web_timeout: u64,
    verbose: bool,
) -> FetchContext {
    let workspace = settings.workspace_id(provider_id);
    let organization = settings.organization_id(provider_id);
    let region = settings.api_region(provider_id);
    let gateway = settings.gateway_url(provider_id);

    FetchContext {
        source_mode,
        include_credits: false,
        web_timeout,
        verbose,
        api_key,
        workspace_id: (!workspace.is_empty()).then(|| workspace.to_string()),
        organization_id: (!organization.is_empty()).then(|| organization.to_string()),
        seat_credit_entitlement: settings.seat_credit_entitlement(provider_id),
        api_region: (!region.is_empty()).then(|| region.to_string()),
        gateway_url: (!gateway.is_empty()).then(|| gateway.to_string()),
        // Hook watches keep the short optional-join grace.
        requires_optional_usage_completeness: false,
        optional_details_enabled: settings.optional_details_enabled(provider_id),
        ..FetchContext::default()
    }
}

/// The hook watcher's fetch settings, read from saved settings the same way as the app.
#[cfg(test)]
fn hooks_fetch_context(
    provider_id: ProviderId,
    settings: &Settings,
    api_key: Option<String>,
    source_mode: SourceMode,
    web_timeout: u64,
    verbose: bool,
    load_cookies: impl FnOnce() -> ManualCookies,
) -> FetchContext {
    let mut ctx = base_hooks_context(
        provider_id,
        settings,
        api_key,
        source_mode,
        web_timeout,
        verbose,
    );
    super::fetch_context::populate_saved_cookie(provider_id, settings, load_cookies, &mut ctx);
    ctx
}

fn source_mode_label(mode: SourceMode) -> &'static str {
    match mode {
        SourceMode::Auto => "auto",
        SourceMode::OAuth => "oauth",
        SourceMode::Web => "web",
        SourceMode::Cli => "cli",
    }
}

/// The context of the selected saved session account alone, isolated so no other login answers for it. None when no such account is active, or when its session may not be sent.
fn selected_session_context(
    provider_id: ProviderId,
    settings: &Settings,
    accounts: &LoadedAccounts,
    api_key: Option<&str>,
    source_mode: SourceMode,
) -> Result<Option<FetchContext>, ProviderError> {
    let provider = instantiate_provider(provider_id);
    let Some(account) = settings
        .selected_token_account(provider_id, accounts.as_ref().ok().and_then(Option::as_ref))
    else {
        return Ok(None);
    };
    if provider.cookies_off_keeps_key_lane()
        || TokenAccountSupport::account_kind(provider_id, &account.token)
            != TokenAccountKind::Cookie
    {
        return Ok(None);
    }
    let has_env_override = TokenAccountSupport::env_override(provider_id, &account.token).is_some();
    let mut settings = settings.clone();
    let name = match source_mode {
        SourceMode::OAuth => Some("oauth"),
        SourceMode::Web => Some("web"),
        SourceMode::Cli => Some("cli"),
        SourceMode::Auto => None,
    };
    if let Some(name) = name {
        settings.set_usage_source(provider_id, name);
    }
    if token_account_session_is_passive(provider_id, &settings) {
        return Ok(None);
    }
    let compatible = match source_mode {
        SourceMode::Auto => true,
        SourceMode::Web => !has_env_override,
        SourceMode::OAuth => {
            has_env_override || provider.api_key_lane_precedes_cookies() || provider.web_is_opt_in()
        }
        SourceMode::Cli => provider.web_is_opt_in(),
    };
    if !compatible {
        return Err(ProviderError::Other(format!(
            "Selected {} account cannot be used with --source {}",
            provider_id.display_name(),
            source_mode_label(source_mode)
        )));
    }
    if settings.cookie_source(provider_id) == "off" && !has_env_override {
        return Ok(None);
    }
    let effective_source =
        SourceMode::parse(settings.usage_source(provider_id)).unwrap_or_default();
    let mut api_keys = ApiKeys::default();
    if (provider.api_key_lane_precedes_cookies() || provider.web_is_opt_in())
        && effective_source != SourceMode::Web
        && let Some(key) = api_key.filter(|key| !key.trim().is_empty())
    {
        api_keys.set(provider_id.cli_name(), key, None);
    }
    let own = crate::cli::serve::dashboard::source::account_fetch_context(
        provider_id,
        &settings,
        &ManualCookies::default(),
        &api_keys,
        account,
    );
    if source_mode != SourceMode::Auto && own.source_mode != source_mode {
        return Err(ProviderError::Other(format!(
            "Selected {} account cannot be used with --source {}",
            provider_id.display_name(),
            source_mode_label(source_mode)
        )));
    }
    Ok(Some(own))
}

/// The hook watcher's fetch settings with the rules of `codexbar usage`
/// applied, both from at most one read of the saved cookies.
fn scoped_hooks_context(
    provider_id: ProviderId,
    settings: &Settings,
    api_key: Option<String>,
    source_mode: SourceMode,
    web_timeout: u64,
    verbose: bool,
    load_cookies: impl FnOnce() -> ManualCookies,
) -> Result<FetchContext, ProviderError> {
    let cookies = std::cell::LazyCell::new(load_cookies);
    let accounts = load_cli_accounts(provider_id, settings, None);
    let mut ctx = base_hooks_context(
        provider_id,
        settings,
        api_key,
        source_mode,
        web_timeout,
        verbose,
    );
    if !instantiate_provider(provider_id).cookies_off_keeps_key_lane()
        && let Err(error) = apply_stored_credentials(provider_id, settings, &accounts, &mut ctx)
    {
        tracing::warn!(provider = provider_id.cli_name(), %error, "selected account unavailable");
        close_unknown_account_lanes(&mut ctx);
        return Ok(ctx);
    }
    let accounts_ref = accounts.as_ref().ok().and_then(Option::as_ref);
    let selected = settings
        .selected_token_account(provider_id, accounts_ref)
        .is_some();
    if source_mode != SourceMode::Auto && selected && ctx.source_mode != source_mode {
        return Err(ProviderError::Other(format!(
            "Selected {} account cannot be used with --source {}",
            provider_id.display_name(),
            source_mode_label(source_mode)
        )));
    }
    if !ctx.token_account_isolated
        && let Some(mut own) = selected_session_context(
            provider_id,
            settings,
            &accounts,
            ctx.api_key.as_deref(),
            source_mode,
        )?
    {
        own.include_credits = false;
        own.web_timeout = web_timeout;
        own.verbose = verbose;
        own.requires_optional_usage_completeness = false;
        own.organization_id = None;
        return Ok(own);
    }
    scope_key_lane_to(
        provider_id,
        settings,
        &accounts,
        || ManualCookies::clone(&cookies),
        &mut ctx,
    );
    let selected = ctx.token_account_isolated
        || settings
            .selected_token_account(provider_id, accounts.as_ref().ok().and_then(Option::as_ref))
            .is_some();
    if selected {
        ctx.organization_id = None;
    }
    Ok(ctx)
}

async fn hooks_watch_observation(
    provider_id: ProviderId,
    settings: &Settings,
    source_mode: SourceMode,
    web_timeout: u64,
    verbose: bool,
) -> HookProviderObservation {
    let status = match fetch_provider_status(provider_id).await {
        Some(s) => map_status_indicator(s.indicator),
        None => HookProviderStatus::Unknown,
    };

    let ctx = match scoped_hooks_context(
        provider_id,
        settings,
        None,
        source_mode,
        web_timeout,
        verbose,
        ManualCookies::load,
    ) {
        Ok(ctx) => ctx,
        Err(err) => {
            tracing::warn!(
                provider = provider_id.cli_name(),
                source = ?source_mode,
                error = %err,
                "selected saved account incompatible with requested source"
            );
            return HookProviderObservation {
                provider: provider_id.cli_name().to_string(),
                lanes: Vec::new(),
                status,
                refresh_failure_status: Some(hook_refresh_failure_status(&err)),
                account_display_name: None,
                successful_usage: None,
                account_discriminator: None,
            };
        }
    };

    let provider = instantiate_provider(provider_id);
    match crate::browser::choice::scoped_for(provider_id, provider.fetch_usage(&ctx)).await {
        Ok(result) => {
            let usage = &result.usage;
            let account = hook_account_display_name(settings, usage);
            let account_discriminator = result
                .account_identity()
                .map(str::trim)
                .filter(|identity| !identity.is_empty())
                .map(|identity| format!("provider-account:{}", identity.to_ascii_lowercase()));
            HookProviderObservation {
                provider: provider_id.cli_name().to_string(),
                lanes: hooks_watch_lanes(provider_id, usage, settings, account.as_deref()),
                status,
                refresh_failure_status: None,
                account_display_name: account,
                successful_usage: Some(usage.clone()),
                account_discriminator,
            }
        }
        Err(err) => HookProviderObservation {
            provider: provider_id.cli_name().to_string(),
            lanes: Vec::new(),
            status,
            refresh_failure_status: Some(hook_refresh_failure_status(&err)),
            account_display_name: None,
            successful_usage: None,
            account_discriminator: None,
        },
    }
}

/// Account shown in hook payloads; `None` when personal info is hidden,
/// matching the desktop hook dispatchers.
fn hook_account_display_name(
    settings: &Settings,
    usage: &crate::core::UsageSnapshot,
) -> Option<String> {
    if settings.hide_personal_info {
        return None;
    }
    usage
        .account_email
        .as_deref()
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_string)
}

fn hooks_watch_lanes(
    provider_id: ProviderId,
    usage: &crate::core::UsageSnapshot,
    settings: &Settings,
    account: Option<&str>,
) -> Vec<HookQuotaLaneObservation> {
    // Each candidate: window kind, window id (None for the aggregate lanes), label, reading.
    let candidates: Vec<(HookQuotaWindow, Option<String>, String, Option<&RateWindow>)> =
        match crate::providers::antigravity::family_quota_lanes(provider_id, usage) {
            Some(families) => families
                .into_iter()
                .map(|(window, named)| {
                    (
                        window,
                        Some(named.id.clone()),
                        named.title.clone(),
                        Some(&named.window),
                    )
                })
                .collect(),
            None => vec![
                (
                    HookQuotaWindow::Session,
                    None,
                    HookQuotaWindow::Session.display_name().to_string(),
                    Some(&usage.primary),
                ),
                (
                    HookQuotaWindow::Weekly,
                    None,
                    HookQuotaWindow::Weekly.display_name().to_string(),
                    usage.secondary.as_ref(),
                ),
            ],
        };
    let mut lanes = Vec::new();
    for (window, window_id, label, rate_window) in candidates {
        let Some(rate_window) = rate_window else {
            continue;
        };
        if rate_window.is_informational {
            continue;
        }
        let thresholds = settings.usage_thresholds(provider_id, window.as_str());
        // Settings store *used* percentages; detector math uses used fractions.
        let fallback = [thresholds.high / 100.0, thresholds.critical / 100.0];
        lanes.push(HookQuotaLaneObservation {
            key: HookQuotaLaneKey::new(
                provider_id.cli_name(),
                window,
                account.map(str::to_string),
                window_id,
            ),
            label,
            rate_window: Some(rate_window.clone()),
            fallback_thresholds: fallback.to_vec(),
            account_display_name: account.map(str::to_string),
        });
    }
    lanes
}

fn map_status_indicator(indicator: StatusIndicator) -> HookProviderStatus {
    match indicator {
        StatusIndicator::Operational => HookProviderStatus::None,
        StatusIndicator::Minor => HookProviderStatus::Minor,
        StatusIndicator::Major => HookProviderStatus::Major,
        StatusIndicator::Critical => HookProviderStatus::Critical,
        StatusIndicator::Maintenance => HookProviderStatus::Maintenance,
        StatusIndicator::Unknown => HookProviderStatus::Unknown,
    }
}

/// Coarse, non-secret category for a refresh failure. Never forwards raw errors.
fn hook_refresh_failure_status(error: &ProviderError) -> String {
    match error {
        ProviderError::AuthRequired
        | ProviderError::SignInRequired(_)
        | ProviderError::NoCookies
        | ProviderError::OAuth(_)
        | ProviderError::OAuthExpired(_)
        | ProviderError::OAuthRevoked(_)
        | ProviderError::BrowserSignInRequired { .. } => "auth_required".into(),
        ProviderError::OAuthTransient(_) => "rate_limited".into(),
        ProviderError::Timeout => "timeout".into(),
        ProviderError::Network(err) => {
            if err.is_timeout() {
                "timeout".into()
            } else if err.is_connect() {
                "offline".into()
            } else {
                "network_error".into()
            }
        }
        ProviderError::OwnedTransport { source, .. } => hook_refresh_failure_status(source),
        ProviderError::NotInstalled(_) => "error".into(),
        ProviderError::Parse(_) | ProviderError::UnsupportedSource(_) | ProviderError::Other(_) => {
            "error".into()
        }
    }
}

async fn sleep_interruptibly(interval: Duration, stop: &mut tokio::sync::watch::Receiver<bool>) {
    tokio::select! {
        biased;
        _ = stop.wait_for(|requested| *requested) => {}
        _ = tokio::time::sleep(interval) => {}
    }
}

fn report_hook_event(event: &HookEvent, json: bool, pretty: bool) -> anyhow::Result<()> {
    if json {
        print_json(event, pretty)?;
        return Ok(());
    }
    let mut line = format!("{} {}", event.event.as_str(), event.provider);
    if let Some(window) = &event.window {
        line.push_str(&format!(" window={window}"));
    }
    if let Some(usage) = event.usage_percent {
        line.push_str(&format!(" usage={:.0}%", usage * 100.0));
    }
    if let Some(status) = &event.status {
        line.push_str(&format!(" status={status}"));
    }
    println!("{line}");
    Ok(())
}

fn run_list(args: HooksOutputArgs) -> anyhow::Result<()> {
    let config = HooksConfig::load();
    let settings = Settings::load();
    let path = HooksConfig::path().map(|p| p.display().to_string());

    if args.json {
        let payload = HooksListJson {
            enabled: config.enabled,
            settings_hooks_enabled: settings.hooks_enabled,
            path,
            rules: config
                .events
                .iter()
                .map(|r| HookRuleListItem {
                    enabled: r.enabled,
                    event: r.event.map(|e| e.as_str().to_string()),
                    events: r.events.iter().map(|e| e.as_str().to_string()).collect(),
                    provider: r.provider.clone(),
                    executable: r.executable.display().to_string(),
                    arguments: r.arguments.clone(),
                    timeout_secs: r.timeout_secs,
                })
                .collect(),
        };
        print_json(&payload, args.pretty)?;
        return Ok(());
    }

    println!(
        "Hooks: {} (settings toggle: {})",
        if config.enabled {
            "enabled"
        } else {
            "disabled"
        },
        if settings.hooks_enabled { "on" } else { "off" }
    );
    if let Some(path) = path {
        println!("Config: {path}");
    }
    if config.events.is_empty() {
        println!("No rules configured.");
        return Ok(());
    }
    for rule in &config.events {
        let state = if rule.enabled { "on" } else { "off" };
        let event = rule
            .event
            .map(|e| e.as_str().to_string())
            .or_else(|| {
                (!rule.events.is_empty()).then(|| {
                    rule.events
                        .iter()
                        .map(|e| e.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                })
            })
            .unwrap_or_else(|| "any".into());
        let provider = rule.provider.as_deref().unwrap_or("any");
        let command = std::iter::once(rule.executable.display().to_string())
            .chain(rule.arguments.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        println!("[{state}] {event} provider={provider}: {command}");
    }
    Ok(())
}

fn run_set_enabled(enabled: bool, args: HooksOutputArgs) -> anyhow::Result<()> {
    let mut config = HooksConfig::load();
    config.enabled = enabled;
    let path = config.save().map_err(anyhow::Error::msg)?;
    if args.json {
        print_json(
            &serde_json::json!({
                "enabled": config.enabled,
                "path": path.display().to_string(),
            }),
            args.pretty,
        )?;
    } else {
        println!(
            "Hooks: {} ({})",
            if enabled { "enabled" } else { "disabled" },
            path.display()
        );
    }
    Ok(())
}

fn run_test(args: HooksTestArgs) -> anyhow::Result<()> {
    let event_type = parse_event(&args.event)?;
    let provider = ProviderId::from_cli_name(&args.provider).ok_or_else(|| {
        anyhow::anyhow!(
            "Unknown provider '{}'. Use a CLI name such as codex or claude.",
            args.provider
        )
    })?;

    let event = sample_event(event_type, provider.cli_name());
    let config = HooksConfig::load();
    if !config.enabled {
        anyhow::bail!("Hooks are disabled. Run `codexbar hooks enable` first.");
    }
    let settings = Settings::load();
    if !settings.hooks_enabled {
        anyhow::bail!(
            "Hooks are disabled in Settings (hooks_enabled=false). Enable them in Settings > Hooks."
        );
    }

    let rules = config.matching_rules(&event);
    if rules.is_empty() {
        anyhow::bail!(
            "No hook rule matches {} for {}.",
            event_type.as_str(),
            provider.cli_name()
        );
    }

    let base_env = crate::process_environment::unicode_vars().collect();
    let mut results = Vec::new();
    for rule in rules {
        let error = HookRunner::run(rule, &event, &base_env).err();
        results.push(HookTestResult {
            executable: rule.executable.display().to_string(),
            event: event_type.as_str().into(),
            provider: provider.cli_name().into(),
            ok: error.is_none(),
            error,
        });
    }

    if args.output.json {
        print_json(&results, args.output.pretty)?;
    } else {
        for r in &results {
            if r.ok {
                println!("ok  {} ({})", r.executable, r.event);
            } else {
                println!(
                    "err {} ({}) — {}",
                    r.executable,
                    r.event,
                    r.error.as_deref().unwrap_or("error")
                );
            }
        }
    }

    if results.iter().any(|r| !r.ok) {
        anyhow::bail!("one or more hooks failed");
    }
    Ok(())
}

fn sample_event(event: HookEventType, provider: &str) -> HookEvent {
    let mut e = HookEvent::new(event, provider).with_window("session");
    match event {
        HookEventType::QuotaLow => e = e.with_used_percent(85.0),
        HookEventType::QuotaReached => e = e.with_used_percent(100.0),
        HookEventType::QuotaReset => e = e.with_used_percent(5.0),
        HookEventType::UsageUpdated => {
            e = e
                .with_used_percent(25.0)
                .with_window_minutes(Some(300))
                .with_secondary_usage_fraction(0.1)
                .with_secondary_window_minutes(Some(10080));
        }
        HookEventType::ProviderUnavailable => e = e.with_status("unavailable"),
        HookEventType::ProviderRecovered => e = e.with_status("ok"),
        HookEventType::RefreshFailed => e = e.with_status("refresh_failed"),
    }
    e
}

fn parse_event(raw: &str) -> anyhow::Result<HookEventType> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "quota_low" => Ok(HookEventType::QuotaLow),
        "quota_reached" => Ok(HookEventType::QuotaReached),
        "quota_reset" => Ok(HookEventType::QuotaReset),
        "usage_updated" => Ok(HookEventType::UsageUpdated),
        "provider_unavailable" => Ok(HookEventType::ProviderUnavailable),
        "provider_recovered" => Ok(HookEventType::ProviderRecovered),
        "refresh_failed" => Ok(HookEventType::RefreshFailed),
        other => anyhow::bail!(
            "Unknown event '{other}'. Use one of: quota_low, quota_reached, quota_reset, usage_updated, provider_unavailable, provider_recovered, refresh_failed."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_context_carries_the_saved_openai_organization() {
        let mut settings = Settings::default();
        settings.set_organization_id(ProviderId::OpenAIApi, " org-fixture ");
        let ctx = hooks_fetch_context(
            ProviderId::OpenAIApi,
            &settings,
            None,
            SourceMode::Auto,
            30,
            false,
            ManualCookies::default,
        );
        assert_eq!(ctx.organization_id.as_deref(), Some("org-fixture"));

        let unset = hooks_fetch_context(
            ProviderId::OpenAIApi,
            &Settings::default(),
            None,
            SourceMode::Auto,
            30,
            false,
            ManualCookies::default,
        );
        assert_eq!(unset.organization_id, None);
    }

    #[test]
    fn hooks_context_sends_the_saved_manual_cookie_and_fails_closed_without_one() {
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::WorkBuddy, "manual");
        settings.set_manual_user_agent(ProviderId::WorkBuddy, "Mozilla/5.0 Edge fixture");
        let context = |cookie: Option<&str>| {
            hooks_fetch_context(
                ProviderId::WorkBuddy,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                || {
                    let mut cookies = ManualCookies::default();
                    if let Some(cookie) = cookie {
                        cookies.set("workbuddy", cookie);
                    }
                    cookies
                },
            )
        };

        let saved = context(Some("synthetic-workbuddy-cookie"));
        assert_eq!(
            saved.manual_cookie_header.as_deref(),
            Some("synthetic-workbuddy-cookie")
        );
        assert_eq!(
            saved.manual_user_agent.as_deref(),
            Some("Mozilla/5.0 Edge fixture")
        );
        assert!(!saved.manual_cookie_missing);

        let missing = context(None);
        assert_eq!(missing.manual_cookie_header, None);
        assert_eq!(missing.manual_user_agent, None);
        assert!(missing.manual_cookie_missing);
    }

    #[test]
    fn hooks_workbuddy_cookies_off_reads_no_browser() {
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::WorkBuddy, "off");
        settings.set_manual_user_agent(ProviderId::WorkBuddy, "Mozilla/5.0 Edge fixture");
        for saved in [Some("synthetic-workbuddy-cookie"), None] {
            for requested in [SourceMode::Auto, SourceMode::Web] {
                let ctx = hooks_fetch_context(
                    ProviderId::WorkBuddy,
                    &settings,
                    None,
                    requested,
                    30,
                    false,
                    || {
                        let mut cookies = ManualCookies::default();
                        if let Some(cookie) = saved {
                            cookies.set("workbuddy", cookie);
                        }
                        cookies
                    },
                );
                assert_eq!(ctx.source_mode, requested, "{saved:?}");
                assert_eq!(ctx.manual_cookie_header, None, "{saved:?} {requested:?}");
                assert_eq!(ctx.manual_user_agent, None, "{saved:?} {requested:?}");
                assert!(ctx.manual_cookie_missing, "{saved:?} {requested:?}");
            }
        }
    }

    #[test]
    fn hooks_claude_auto_without_a_saved_cookie_reads_no_browser() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let id = ProviderId::Claude;
            let settings = Settings::default();
            for (source, no_browser) in [(SourceMode::Auto, true), (SourceMode::OAuth, false)] {
                let ctx = scoped_hooks_context(id, &settings, None, source, 30, false, || {
                    crate::cli::fetch_context::test_support::cookies_then_save_one(id)
                })
                .expect("hooks context");
                assert_eq!(ctx.source_mode, source);
                assert_eq!(ctx.manual_cookie_header, None, "{source:?}");
                assert_eq!(ctx.manual_cookie_missing, no_browser, "{source:?}");
            }
        });
    }

    #[test]
    fn hooks_cookies_off_keeps_kimi_and_codex_key_lanes() {
        for provider in [ProviderId::Kimi, ProviderId::Codex] {
            let mut settings = Settings::default();
            settings.set_cookie_source(provider, "off");
            let ctx = hooks_fetch_context(
                provider,
                &settings,
                Some("synthetic-key".to_string()),
                SourceMode::Auto,
                30,
                false,
                ManualCookies::default,
            );
            assert_eq!(ctx.source_mode, SourceMode::Auto, "{provider:?}");
            assert_eq!(
                ctx.api_key.as_deref(),
                Some("synthetic-key"),
                "{provider:?}"
            );
            assert!(ctx.manual_cookie_missing, "{provider:?}");
        }
    }

    #[test]
    fn hooks_watch_context_uses_the_selected_saved_account() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let workbuddy = ProviderId::WorkBuddy;
            let mut settings = Settings::default();
            settings.set_cookie_source(workbuddy, "manual");
            let mut cookies = ManualCookies::default();
            cookies.set(workbuddy.cli_name(), "session=stored");
            cookies.save().expect("save cookies");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new("Work", "session=selected"));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(workbuddy, &data)
                .expect("save accounts");
            let ctx = scoped_hooks_context(
                workbuddy,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                Some("session=selected")
            );
            assert!(
                !ctx.manual_cookie_header
                    .unwrap_or_default()
                    .contains("stored")
            );
            assert!(!ctx.manual_cookie_missing);

            // With no saved manual cookie, the selected account still supplies
            // its cookie and never fails closed.
            let ctx = scoped_hooks_context(
                workbuddy,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::default,
            )
            .expect("hooks context");
            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                Some("session=selected")
            );
            assert!(!ctx.manual_cookie_missing);

            // An explicit Automatic cookie source leaves the saved cookie
            // account inactive.
            settings.set_cookie_source(workbuddy, "auto");
            let ctx = scoped_hooks_context(
                workbuddy,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert!(!ctx.token_account_isolated);
            assert_ne!(
                ctx.manual_cookie_header.as_deref(),
                Some("session=selected")
            );

            let openrouter = ProviderId::OpenRouter;
            let mut settings = Settings::default();
            settings.set_organization_id(openrouter, "org-fixture");
            let mut keys = crate::settings::ApiKeys::default();
            keys.set(openrouter.cli_name(), "sk-or-v1-stored", None);
            keys.save().expect("save api keys");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new("Work", "sk-or-v1-selected"));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(openrouter, &data)
                .expect("save accounts");
            let ctx = scoped_hooks_context(
                openrouter,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::default,
            )
            .expect("hooks context");
            assert_eq!(ctx.api_key.as_deref(), Some("sk-or-v1-selected"));
            assert_eq!(ctx.organization_id, None);

            // A corrupt account store fails closed for a key-lane provider,
            // even with a stored key.
            let mistral = ProviderId::Mistral;
            let mut settings = Settings::default();
            settings.set_cookie_source(mistral, "manual");
            let mut keys = crate::settings::ApiKeys::default();
            keys.set(mistral.cli_name(), "stored-mistral-key", None);
            keys.save().expect("save api keys");
            std::fs::write(crate::core::TokenAccountStore::default_path(), "{ not json")
                .expect("corrupt accounts");
            let ctx = scoped_hooks_context(
                mistral,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::default,
            )
            .expect("hooks context");
            assert!(!ctx.key_lane_allowed);
            assert_eq!(ctx.api_key, None);
            assert_eq!(ctx.manual_cookie_header, None);
            assert!(ctx.manual_cookie_missing);
            assert!(ctx.token_account_isolated);
        });
    }

    #[test]
    fn hooks_watch_keeps_stored_mimo_api_key_when_cookie_account_is_selected() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let mimo = ProviderId::MiMo;
            let selected_cookie = "mimo-mi-st_serviceToken=selected; userId=1";
            let mut keys = ApiKeys::default();
            keys.set(mimo.cli_name(), "tp-stored", None);
            keys.save().expect("save api keys");
            let mut cookies = ManualCookies::default();
            cookies.set(mimo.cli_name(), "mimo-mi-st_serviceToken=stored; userId=1");
            cookies.save().expect("save cookies");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new("Work", selected_cookie));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(mimo, &data)
                .expect("save accounts");

            let mut settings = Settings::default();
            settings.set_cookie_source(mimo, "manual");

            // Saved API source with CLI Auto uses the stored key, not a cookie.
            settings.set_usage_source(mimo, "oauth");
            let ctx = scoped_hooks_context(
                mimo,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.source_mode, SourceMode::OAuth);
            assert_eq!(ctx.api_key.as_deref(), Some("tp-stored"));
            assert_eq!(ctx.manual_cookie_header, None);

            // Saved Auto with CLI OAuth also uses the stored key.
            settings.set_usage_source(mimo, "auto");
            let ctx = scoped_hooks_context(
                mimo,
                &settings,
                None,
                SourceMode::OAuth,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.source_mode, SourceMode::OAuth);
            assert_eq!(ctx.api_key.as_deref(), Some("tp-stored"));
            assert_eq!(ctx.manual_cookie_header, None);

            // Saved Auto with CLI Auto keeps the key lane ahead of the cookie.
            let ctx = scoped_hooks_context(
                mimo,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.source_mode, SourceMode::Auto);
            assert_eq!(ctx.api_key.as_deref(), Some("tp-stored"));
            assert_eq!(ctx.manual_cookie_header, None);

            // Saved Web with CLI Auto sends the selected cookie account only.
            settings.set_usage_source(mimo, "web");
            let ctx = scoped_hooks_context(
                mimo,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.source_mode, SourceMode::Web);
            assert_eq!(ctx.manual_cookie_header.as_deref(), Some(selected_cookie));
            assert_eq!(ctx.api_key, None);
            assert!(ctx.token_account_isolated);

            // Saved Auto with CLI Web sends the selected cookie account only.
            settings.set_usage_source(mimo, "auto");
            let ctx = scoped_hooks_context(
                mimo,
                &settings,
                None,
                SourceMode::Web,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.source_mode, SourceMode::Web);
            assert_eq!(ctx.manual_cookie_header.as_deref(), Some(selected_cookie));
            assert_eq!(ctx.api_key, None);
            assert!(ctx.token_account_isolated);

            // Without a stored key, Auto uses the selected cookie account.
            let mut keys = ApiKeys::load();
            keys.keys.remove(mimo.cli_name());
            keys.save().expect("clear api key");
            let ctx = scoped_hooks_context(
                mimo,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.source_mode, SourceMode::Web);
            assert_eq!(ctx.manual_cookie_header.as_deref(), Some(selected_cookie));
            assert_eq!(ctx.api_key, None);
            assert!(ctx.token_account_isolated);

            // Without a stored key, an explicit API source still answers from
            // the API lane with no key or cookie.
            settings.set_usage_source(mimo, "oauth");
            let ctx = scoped_hooks_context(
                mimo,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.source_mode, SourceMode::OAuth);
            assert_eq!(ctx.api_key, None);
            assert_eq!(ctx.manual_cookie_header, None);
        });
    }

    #[test]
    fn hooks_watch_context_isolates_every_selected_session_account() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let claude = ProviderId::Claude;
            let settings = Settings::default();
            let mut cookies = ManualCookies::default();
            cookies.set(claude.cli_name(), "sessionKey=stored");
            cookies.save().expect("save cookies");
            let mut keys = ApiKeys::default();
            keys.set(claude.cli_name(), "sk-ant-oat01-stored", None);
            keys.save().expect("save api keys");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "sessionKey=selected",
            ));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(claude, &data)
                .expect("save accounts");
            let ctx = scoped_hooks_context(
                claude,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                Some("sessionKey=selected")
            );
            assert_eq!(ctx.api_key, None);
            assert!(ctx.token_account_isolated);
            assert_eq!(ctx.source_mode, SourceMode::Web);
            assert!(!ctx.include_credits);
            assert_eq!(ctx.web_timeout, 30);

            // An explicit OAuth account uses its own token as the key.
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "sk-ant-oat01-selected",
            ));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(claude, &data)
                .expect("save accounts");
            let ctx = scoped_hooks_context(
                claude,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.api_key.as_deref(), Some("sk-ant-oat01-selected"));
            assert_eq!(ctx.manual_cookie_header, None);
            assert!(ctx.token_account_isolated);
            assert_eq!(ctx.source_mode, SourceMode::OAuth);

            // A saved cookie account for another cookie provider is isolated too.
            let cursor = ProviderId::Cursor;
            let mut cursor_settings = Settings::default();
            cursor_settings.set_cookie_source(cursor, "manual");
            let mut cookies = ManualCookies::default();
            cookies.set(cursor.cli_name(), "WorkosCursorSessionToken=stored");
            cookies.save().expect("save cookies");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "WorkosCursorSessionToken=selected",
            ));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(cursor, &data)
                .expect("save accounts");
            let ctx = scoped_hooks_context(
                cursor,
                &cursor_settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                Some("WorkosCursorSessionToken=selected")
            );
            assert!(ctx.token_account_isolated);

            // A cookie source of Off does not send the saved cookie account.
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "sessionKey=selected",
            ));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(claude, &data)
                .expect("save accounts");
            let mut off_settings = Settings::default();
            off_settings.set_cookie_source(claude, "off");
            let ctx = scoped_hooks_context(
                claude,
                &off_settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert_eq!(ctx.manual_cookie_header, None);
            assert!(ctx.manual_cookie_missing);
            assert!(!ctx.token_account_isolated);

            // An explicit Automatic cookie source leaves the saved cookie
            // account inactive.
            let mut auto_settings = Settings::default();
            auto_settings.set_cookie_source(claude, "auto");
            let ctx = scoped_hooks_context(
                claude,
                &auto_settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::load,
            )
            .expect("hooks context");
            assert!(!ctx.token_account_isolated);
            assert_ne!(
                ctx.manual_cookie_header.as_deref(),
                Some("sessionKey=selected")
            );
        });
    }

    #[test]
    fn hooks_watch_rejects_explicit_source_incompatible_with_selected_claude_cookie_account() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let claude = ProviderId::Claude;
            let mut settings = Settings::default();
            settings.set_cookie_source(claude, "manual");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "sessionKey=selected",
            ));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(claude, &data)
                .expect("save accounts");

            for source in [SourceMode::OAuth, SourceMode::Cli] {
                let err = scoped_hooks_context(
                    claude,
                    &settings,
                    None,
                    source,
                    30,
                    false,
                    ManualCookies::default,
                )
                .expect_err("cookie account cannot satisfy explicit source");
                assert_eq!(hook_refresh_failure_status(&err), "error", "{source:?}");
            }

            for source in [SourceMode::Web, SourceMode::Auto] {
                let ctx = scoped_hooks_context(
                    claude,
                    &settings,
                    None,
                    source,
                    30,
                    false,
                    ManualCookies::default,
                )
                .expect("cookie account satisfies web and auto");
                assert_eq!(ctx.source_mode, SourceMode::Web, "{source:?}");
                assert_eq!(
                    ctx.manual_cookie_header.as_deref(),
                    Some("sessionKey=selected"),
                    "{source:?}"
                );
                assert!(ctx.token_account_isolated, "{source:?}");
            }
        });
    }

    #[test]
    fn hooks_watch_rejects_explicit_source_incompatible_with_selected_claude_oauth_account() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let claude = ProviderId::Claude;
            let mut settings = Settings::default();
            settings.set_cookie_source(claude, "manual");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "sk-ant-oat01-selected",
            ));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(claude, &data)
                .expect("save accounts");

            for source in [SourceMode::Web, SourceMode::Cli] {
                let err = scoped_hooks_context(
                    claude,
                    &settings,
                    None,
                    source,
                    30,
                    false,
                    ManualCookies::default,
                )
                .expect_err("oauth account cannot satisfy explicit source");
                assert_eq!(hook_refresh_failure_status(&err), "error", "{source:?}");
            }

            for source in [SourceMode::OAuth, SourceMode::Auto] {
                let ctx = scoped_hooks_context(
                    claude,
                    &settings,
                    None,
                    source,
                    30,
                    false,
                    ManualCookies::default,
                )
                .expect("oauth account satisfies oauth and auto");
                assert_eq!(ctx.source_mode, SourceMode::OAuth, "{source:?}");
                assert_eq!(
                    ctx.api_key.as_deref(),
                    Some("sk-ant-oat01-selected"),
                    "{source:?}"
                );
                assert_eq!(ctx.manual_cookie_header, None, "{source:?}");
                assert!(ctx.token_account_isolated, "{source:?}");
            }
        });
    }

    #[test]
    fn hooks_watch_rejects_oauth_source_for_selected_grok_cookie_account() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let grok = ProviderId::Grok;
            let mut settings = Settings::default();
            settings.set_cookie_source(grok, "manual");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "sso=fixture; session=selected",
            ));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(grok, &data)
                .expect("save accounts");

            let err = scoped_hooks_context(
                grok,
                &settings,
                None,
                SourceMode::OAuth,
                30,
                false,
                ManualCookies::default,
            )
            .expect_err("grok cookie account cannot satisfy oauth");
            assert_eq!(hook_refresh_failure_status(&err), "error");
        });
    }

    #[test]
    fn hooks_watch_rejects_explicit_source_incompatible_with_selected_kimi_cookie_account() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let kimi = ProviderId::Kimi;
            let mut settings = Settings::default();
            settings.set_cookie_source(kimi, "manual");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new("Work", "kimi-auth=selected"));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(kimi, &data)
                .expect("save accounts");

            for source in [SourceMode::OAuth, SourceMode::Cli] {
                let err = scoped_hooks_context(
                    kimi,
                    &settings,
                    None,
                    source,
                    30,
                    false,
                    ManualCookies::default,
                )
                .expect_err("cookie account cannot satisfy explicit source");
                assert_eq!(hook_refresh_failure_status(&err), "error", "{source:?}");
            }

            for source in [SourceMode::Web, SourceMode::Auto] {
                let ctx = scoped_hooks_context(
                    kimi,
                    &settings,
                    None,
                    source,
                    30,
                    false,
                    ManualCookies::default,
                )
                .expect("cookie account satisfies web and auto");
                assert_eq!(
                    ctx.manual_cookie_header.as_deref(),
                    Some("kimi-auth=selected"),
                    "{source:?}"
                );
                assert!(ctx.token_account_isolated, "{source:?}");
            }
        });
    }

    #[test]
    fn hooks_watch_rejects_explicit_source_incompatible_with_selected_doubao_api_key_account() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let doubao = ProviderId::Doubao;
            let settings = Settings::default();
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new("Work", "ark-fixture-key"));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(doubao, &data)
                .expect("save accounts");

            for source in [SourceMode::Web, SourceMode::Cli] {
                let err = scoped_hooks_context(
                    doubao,
                    &settings,
                    None,
                    source,
                    30,
                    false,
                    ManualCookies::default,
                )
                .expect_err("api-key account cannot satisfy explicit source");
                assert_eq!(hook_refresh_failure_status(&err), "error", "{source:?}");
            }

            let ctx = scoped_hooks_context(
                doubao,
                &settings,
                None,
                SourceMode::OAuth,
                30,
                false,
                ManualCookies::default,
            )
            .expect("api-key account satisfies oauth");
            assert_eq!(ctx.api_key.as_deref(), Some("ark-fixture-key"));
        });
    }

    #[test]
    fn hooks_watch_rejects_explicit_source_for_claude_cookie_account_with_cookie_source_off() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let claude = ProviderId::Claude;
            let mut settings = Settings::default();
            settings.set_cookie_source(claude, "off");
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "sessionKey=selected",
            ));
            data.set_active(0);
            crate::core::TokenAccountStore::new()
                .save_provider(claude, &data)
                .expect("save accounts");

            for source in [SourceMode::OAuth, SourceMode::Cli] {
                let err = scoped_hooks_context(
                    claude,
                    &settings,
                    None,
                    source,
                    30,
                    false,
                    ManualCookies::default,
                )
                .expect_err("cookie-off account cannot satisfy explicit source");
                assert_eq!(hook_refresh_failure_status(&err), "error", "{source:?}");
            }

            let ctx = scoped_hooks_context(
                claude,
                &settings,
                None,
                SourceMode::Auto,
                30,
                false,
                ManualCookies::default,
            )
            .expect("auto stays allowed with cookie source off");
            assert_eq!(ctx.manual_cookie_header, None);
            assert!(ctx.manual_cookie_missing);
        });
    }

    #[test]
    fn browser_sign_in_failures_report_auth_required() {
        let error = ProviderError::BrowserSignInRequired {
            message: "Sign in at the provider page in your browser.".to_string(),
            sign_in_url: "https://example.test/login".to_string(),
        };
        assert_eq!(hook_refresh_failure_status(&error), "auth_required");
    }

    #[test]
    fn parses_event_names() {
        assert!(matches!(
            parse_event("quota_low").unwrap(),
            HookEventType::QuotaLow
        ));
        assert!(parse_event("nope").is_err());
    }

    #[test]
    fn sample_quota_low_has_remaining() {
        let e = sample_event(HookEventType::QuotaLow, "claude");
        assert!(e.remaining_percent.unwrap() < 20.0);
        assert_eq!(e.provider, "claude");
        assert!(e.environment_variables().contains_key("CODEXBAR_PROVIDER"));
    }

    #[test]
    fn hide_personal_info_omits_the_hook_account() {
        let mut usage = crate::core::UsageSnapshot::new(RateWindow::new(40.0));
        usage.account_email = Some("person@example.com".to_string());
        let mut settings = Settings::default();

        assert_eq!(
            hook_account_display_name(&settings, &usage).as_deref(),
            Some("person@example.com")
        );
        let lanes = hooks_watch_lanes(
            ProviderId::Codex,
            &usage,
            &settings,
            hook_account_display_name(&settings, &usage).as_deref(),
        );
        assert_eq!(
            lanes[0].account_display_name.as_deref(),
            Some("person@example.com")
        );

        settings.hide_personal_info = true;
        assert_eq!(hook_account_display_name(&settings, &usage), None);
        let lanes = hooks_watch_lanes(
            ProviderId::Codex,
            &usage,
            &settings,
            hook_account_display_name(&settings, &usage).as_deref(),
        );
        assert!(lanes.iter().all(|lane| lane.account_display_name.is_none()));
    }

    #[test]
    fn antigravity_family_windows_replace_aggregate_hook_lanes() {
        let settings = Settings::default();
        let mut usage = crate::core::UsageSnapshot::new(RateWindow::new(40.0));
        // A snapshot cached before `quota_family_windows` existed carries the
        // families only in the extras; selection falls back to them.
        usage.extra_rate_windows = vec![
            crate::core::NamedRateWindow::new(
                "antigravity-quota-summary-gemini-weekly",
                "Gemini weekly",
                RateWindow::with_details(84.0, Some(10080), None, None),
            ),
            crate::core::NamedRateWindow::new(
                "antigravity-quota-summary-3p-5h",
                "Claude/GPT 5-hour",
                RateWindow::with_details(90.0, Some(300), None, None),
            )
            .with_usage_known(false),
            crate::core::NamedRateWindow::new(
                "antigravity-quota-summary-fable-5h",
                "Fable 5-hour",
                RateWindow::with_details(40.0, Some(300), None, None),
            ),
        ];

        let lanes = hooks_watch_lanes(ProviderId::Antigravity, &usage, &settings, Some("a"));
        let keys: Vec<(HookQuotaWindow, Option<&str>)> = lanes
            .iter()
            .map(|lane| (lane.key.window, lane.key.window_id.as_deref()))
            .collect();
        assert_eq!(
            keys,
            vec![
                (
                    HookQuotaWindow::Weekly,
                    Some("antigravity-quota-summary-gemini-weekly")
                ),
                (
                    HookQuotaWindow::Session,
                    Some("antigravity-quota-summary-fable-5h")
                ),
            ]
        );
        assert_eq!(lanes[1].label, "Fable 5-hour");

        let claude = hooks_watch_lanes(ProviderId::Claude, &usage, &settings, Some("a"));
        let claude_keys: Vec<(HookQuotaWindow, Option<&str>)> = claude
            .iter()
            .map(|lane| (lane.key.window, lane.key.window_id.as_deref()))
            .collect();
        assert_eq!(claude_keys, vec![(HookQuotaWindow::Session, None)]);
    }

    #[test]
    fn antigravity_promoted_gemini_lane_survives_claude_gpt_window() {
        let settings = Settings::default();
        let gemini_session = crate::core::NamedRateWindow::new(
            "antigravity-quota-summary-gemini-5h",
            "Gemini 5-hour",
            RateWindow::with_details(90.0, Some(300), None, None),
        );
        let claude_session = crate::core::NamedRateWindow::new(
            "antigravity-quota-summary-3p-5h",
            "Claude/GPT 5-hour",
            RateWindow::with_details(20.0, Some(300), None, None),
        );
        // The promoted Gemini session is the primary window and is not in extras.
        let mut usage = crate::core::UsageSnapshot::new(gemini_session.window.clone())
            .with_primary_label("Gemini 5h");
        usage.extra_rate_windows = vec![claude_session.clone()];
        usage.quota_family_windows = vec![gemini_session, claude_session];

        let lanes = hooks_watch_lanes(ProviderId::Antigravity, &usage, &settings, Some("a"));
        assert!(lanes.iter().any(|lane| {
            lane.key.window == HookQuotaWindow::Session
                && lane.key.window_id.as_deref() == Some("antigravity-quota-summary-gemini-5h")
        }));
        assert!(
            !lanes.iter().any(|lane| lane.key.window_id.is_none()),
            "aggregate lanes must stay out when family lanes exist"
        );
    }

    #[test]
    fn watch_interval_rejects_below_floor() {
        assert!(decode_hooks_watch_interval(59).is_err());
        assert!(decode_hooks_watch_interval(60).is_ok());
        assert_eq!(
            decode_hooks_watch_interval(300).unwrap(),
            Duration::from_secs(300)
        );
    }

    #[test]
    fn watch_providers_reject_unknown_and_dedupe() {
        assert!(decode_hooks_watch_providers(&["nosuch".into()]).is_err());
        let got = decode_hooks_watch_providers(&["codex".into(), "codex".into()])
            .unwrap()
            .unwrap();
        assert_eq!(got, vec![ProviderId::Codex]);
        assert!(decode_hooks_watch_providers(&[]).unwrap().is_none());
    }

    #[test]
    fn watch_providers_expand_both_and_all() {
        let both = decode_hooks_watch_providers(&["BOTH".into()])
            .unwrap()
            .unwrap();
        assert_eq!(both, vec![ProviderId::Codex, ProviderId::Claude]);

        let all = decode_hooks_watch_providers(&["all".into()])
            .unwrap()
            .unwrap();
        assert_eq!(all, ProviderId::all().to_vec());

        let mixed = decode_hooks_watch_providers(&["claude".into(), "both".into()])
            .unwrap()
            .unwrap();
        assert_eq!(mixed, vec![ProviderId::Claude, ProviderId::Codex]);
    }

    #[test]
    fn watch_provider_flag_accepts_aliases_in_lists() {
        use clap::Parser;
        let cli = crate::cli::Cli::try_parse_from([
            "codexbar",
            "hooks",
            "watch",
            "--provider",
            "both,cursor",
            "--provider",
            "all",
        ])
        .unwrap();
        let Some(crate::cli::Commands::Hooks(HooksArgs {
            command: HooksCommand::Watch(args),
        })) = cli.command
        else {
            panic!("expected hooks watch");
        };
        assert_eq!(args.provider, vec!["both", "cursor", "all"]);
    }

    #[tokio::test(start_paused = true)]
    async fn already_requested_stop_skips_sleep() {
        let (tx, mut stop) = tokio::sync::watch::channel(true);
        let started = tokio::time::Instant::now();
        sleep_interruptibly(Duration::from_secs(30), &mut stop).await;
        assert_eq!(started.elapsed(), Duration::ZERO);
        drop(tx);
    }

    #[tokio::test(start_paused = true)]
    async fn stop_signal_cancels_the_sleep() {
        let (tx, mut stop) = tokio::sync::watch::channel(false);
        let started = tokio::time::Instant::now();
        let sleeper = tokio::spawn(async move {
            sleep_interruptibly(Duration::from_secs(30), &mut stop).await;
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        tx.send_replace(true);
        sleeper.await.unwrap();
        assert_eq!(started.elapsed(), Duration::from_secs(1));
        drop(tx);
    }

    #[tokio::test(start_paused = true)]
    async fn idle_sleep_lasts_exactly_the_interval() {
        let (tx, mut stop) = tokio::sync::watch::channel(false);
        let started = tokio::time::Instant::now();
        sleep_interruptibly(Duration::from_secs(30), &mut stop).await;
        assert_eq!(started.elapsed(), Duration::from_secs(30));
        drop(tx);
    }
}
