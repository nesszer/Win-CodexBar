//! Codex (OpenAI/ChatGPT) provider implementation
//!
//! Fetches usage data from ChatGPT's backend API using OAuth credentials
//! stored by the Codex CLI in ~/.codex/auth.json

mod api;
mod pat;
pub mod reset_observations;
mod weekly_reset;

use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;

use crate::agent_sessions::AgentSessionProvider;
use crate::core::{
    AccountList, AutoResumeRules, FetchContext, Provider, ProviderDisplayDetail, ProviderError,
    ProviderFetchResult, ProviderId, ResetCreditsObservation, ResumeSource, SourceMode,
    UpcomingResetWeekly,
};

use crate::host::{CommandOptions, CommandRunner};

pub use api::CodexApi;

/// Account lists the Overview expands Codex over.
pub const ACCOUNT_LISTS: &[AccountList] = &[AccountList::CodexManaged];

/// Auto-resume rules for the Codex CLI session: PAT and OAuth snapshots
/// reopen the Codex CLI with `codex resume <id>`.
pub static AUTO_RESUME_RULES: AutoResumeRules = AutoResumeRules {
    quota_source: auto_resume_quota_source,
    session_provider: AgentSessionProvider::Codex,
    locate_cli: crate::codex_cli::locate_codex_binary,
    resume_arg: "resume",
    current_identity: None,
    resumes_from_transcript: false,
};

fn auto_resume_quota_source(source_label: &str, _has_cli_quota: bool) -> Option<ResumeSource> {
    match source_label.trim().to_ascii_lowercase().as_str() {
        "pat" => Some(ResumeSource::CodexPat),
        "oauth" => Some(ResumeSource::CodexOAuth),
        _ => None,
    }
}

/// Codex provider for fetching AI usage limits
pub struct CodexProvider {
    api: CodexApi,
}

impl CodexProvider {
    pub fn new() -> Self {
        Self {
            api: CodexApi::new(),
        }
    }

    #[cfg(test)]
    fn with_api(api: CodexApi) -> Self {
        Self { api }
    }
}

/// Weekly lane fields for the upcoming-reset notifier: the 7-day window
/// picked by length, secondary preferred and primary fallback. A lane whose
/// usage the provider never reported parses as 0% used, which would read as
/// a full quota; only a known usage may feed the warning.
fn upcoming_reset_weekly(usage: &crate::core::UsageSnapshot) -> Option<UpcomingResetWeekly> {
    let lane = usage
        .secondary
        .as_ref()
        .filter(|lane| {
            !lane.is_informational && lane.window_minutes == Some(10_080) && lane.usage_known()
        })
        .or_else(|| {
            Some(&usage.primary).filter(|lane| {
                !lane.is_informational && lane.window_minutes == Some(10_080) && lane.usage_known()
            })
        })?;
    Some(UpcomingResetWeekly {
        window_minutes: lane.window_minutes,
        resets_at: lane.resets_at,
        remaining_percent: lane.remaining_percent(),
    })
}

fn fetch_result(
    usage: crate::core::UsageSnapshot,
    cost: Option<crate::core::CostSnapshot>,
    source: &str,
    account_identity: Option<String>,
    reset_credits: Option<&api::ResetCredits>,
) -> ProviderFetchResult {
    let account_email = usage.account_email.clone();
    let credits = cost.as_ref().and_then(credits_detail);
    let upcoming_reset = upcoming_reset_weekly(&usage);
    let mut result = ProviderFetchResult::new(usage, source).with_display_detail(credits);
    if let Some(cost) = cost.map(|cost| {
        if cost.account_id.is_none()
            && let Some(account) = account_email.as_deref()
        {
            cost.with_account_id(account)
        } else {
            cost
        }
    }) {
        result = result.with_cost(cost);
    }
    if let Some(account_identity) = account_identity {
        result = result
            .with_account_identity(account_identity.clone())
            .with_quota_history_workspace(account_identity);
    }
    // Reset credits are already shown through the informational
    // `reset-credits` window; the observation only feeds monitoring exports,
    // so it stays off the display inventory.
    if let Some(credits) = reset_credits {
        result = result.with_reset_credits(ResetCreditsObservation {
            available_count: credits.available_count,
            next_expires_at: api::next_available_reset_credit_expiry(
                &credits.credits,
                chrono::Utc::now(),
            ),
            credits: api::available_reset_credit_observations(&credits.credits),
        });
    }
    if let Some(weekly) = upcoming_reset {
        result = result.with_upcoming_reset(weekly);
    }
    result
}

/// Upstream Credits section (`MenuCardView+Costs`): "125.5 left" over a bar.
/// A spend-control limit gives "of <limit>" and the remaining share; a plain
/// balance is drawn against the next power of ten, labelled in tokens.
/// Unlimited or absent credits produce no cost and so no row.
fn credits_detail(cost: &crate::core::CostSnapshot) -> Option<ProviderDisplayDetail> {
    use crate::providers::format;
    let (remaining, scale, scale_text) = match cost.limit {
        Some(limit) if cost.period == "Monthly credits" => {
            let remaining = (limit - cost.used).max(0.0);
            (remaining, limit, format!("of {}", format::number(limit, 2)))
        }
        Some(_) => return None,
        None if cost.period == "Credits" => {
            let balance = cost.used;
            let scale = fallback_credits_scale(balance)?;
            let scale_text = if scale <= u64::MAX as f64 {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "scale is a positive power of ten within u64 range"
                )]
                let whole = scale as u64;
                format::token_count(whole)
            } else {
                format::number(scale, 2)
            };
            (balance, scale, format!("{scale_text} tokens"))
        }
        None => return None,
    };
    if !remaining.is_finite() {
        return None;
    }
    ProviderDisplayDetail::new(
        "codex-credits",
        "Credits",
        format!("{} left", format::number(remaining, 2)),
    )?
    .with_secondary_value(scale_text)?
    .with_progress(remaining.clamp(0.0, scale), scale)
}

/// `fallbackCreditsScale`: the next power of ten above the balance (1 for 0).
fn fallback_credits_scale(balance: f64) -> Option<f64> {
    if !balance.is_finite() {
        return None;
    }
    let maximum = balance.max(0.0);
    let exponent = if maximum > 0.0 {
        maximum.log10().floor() + 1.0
    } else {
        0.0
    };
    Some(10f64.powf(exponent).min(f64::MAX))
}

fn pat_allows_auto_fallback(error: &ProviderError) -> bool {
    matches!(
        error,
        ProviderError::AuthRequired | ProviderError::NotInstalled(_)
    )
}

async fn authenticated_http_error(response: reqwest::Response, endpoint: &str) -> ProviderError {
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return ProviderError::AuthRequired;
    }

    let body = response.text().await.unwrap_or_default();
    if body.is_empty() {
        ProviderError::Other(format!("{endpoint} returned {status}"))
    } else {
        ProviderError::Other(format!("{endpoint} returned {status}: {body}"))
    }
}

impl Default for CodexProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for CodexProvider {
    fn spawns_cli_child(&self) -> bool {
        true
    }

    fn automatic_metric_prioritizes_exhausted_window(&self) -> bool {
        false
    }

    /// Upstream `menuBarPaceWindow` paces Codex on its weekly lane, which
    /// `normalize_named_windows` puts in the secondary slot.
    fn menu_bar_pace_lane(&self) -> Option<crate::core::IconLane> {
        Some(crate::core::IconLane::Secondary)
    }

    fn id(&self) -> ProviderId {
        ProviderId::Codex
    }

    fn extra_fetch_inputs(&self, settings: &crate::settings::Settings) -> Vec<String> {
        vec![
            settings.codex_external_oauth_sources_allowed.to_string(),
            settings.codex_openai_web_extras().to_string(),
        ]
    }

    fn retains_last_good_on_transport_failure(&self) -> bool {
        true
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching Codex usage");

        if ctx.source_mode == SourceMode::Web {
            return Err(ProviderError::UnsupportedSource(SourceMode::Web));
        }

        if ctx.source_mode == SourceMode::Auto && self.api.has_pat_credentials() {
            let version = match tokio::task::spawn_blocking(detect_codex_version).await {
                Ok(version) => version,
                Err(error) => {
                    tracing::warn!(
                        panicked = error.is_panic(),
                        "Codex version probe task did not finish"
                    );
                    None
                }
            };
            match self.api.fetch_usage_pat(version.as_deref()).await {
                Ok((usage, cost, account_identity)) => {
                    return Ok(fetch_result(usage, cost, "pat", account_identity, None));
                }
                Err(error) if pat_allows_auto_fallback(&error) => {
                    tracing::debug!("Codex PAT unavailable in Auto; trying OAuth: {error}");
                }
                Err(error) => return Err(error),
            }
        }

        match self.api.fetch_usage_with_reset_credits().await {
            Ok(fetched) => {
                let mut result = fetch_result(
                    fetched.usage,
                    fetched.cost,
                    "oauth",
                    fetched.account_id,
                    fetched.reset_credits.as_ref(),
                );
                result.weekly_reused = fetched.weekly_reused;
                Ok(result)
            }
            Err(error) => {
                tracing::warn!("Codex API fetch failed: {error}");
                Err(error)
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth, SourceMode::Cli]
    }

    fn supports_oauth(&self) -> bool {
        true
    }

    fn detect_version(&self) -> Option<String> {
        detect_codex_version()
    }
}

/// Longest wait for `codex --version` before it is killed.
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Detect the version of the codex CLI
fn detect_codex_version() -> Option<String> {
    let codex_path = crate::codex_cli::locate_codex_binary()?;
    codex_version_at(&codex_path, VERSION_PROBE_TIMEOUT)
}

fn codex_version_at(codex_path: &Path, timeout: Duration) -> Option<String> {
    let options = CommandOptions {
        timeout,
        extra_args: vec!["--version".to_string()],
        ..CommandOptions::default()
    };
    // npm installs `codex` as a `.cmd` shim, so the timeout must end Node too.
    let result = CommandRunner::new()
        .with_contained_tree()
        .run(codex_path.to_str()?, None, &options)
        .ok()?;
    if result.exit_code == Some(0) {
        super::extract_semver(&result.text)
    } else {
        None
    }
}

#[cfg(test)]
mod version_probe_tests {
    use super::*;
    use std::time::Instant;

    fn fake_codex(dir: &Path, unix: &str, windows: &str) -> std::path::PathBuf {
        let (name, text) = if cfg!(windows) {
            ("codex.cmd", format!("@echo off\r\n{windows}\r\n"))
        } else {
            ("codex", format!("#!/bin/sh\n{unix}\n"))
        };
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn reads_the_version() {
        let dir = tempfile::tempdir().unwrap();
        let codex = fake_codex(dir.path(), "echo codex-cli 1.2.3", "echo codex-cli 1.2.3");
        assert_eq!(
            codex_version_at(&codex, VERSION_PROBE_TIMEOUT).as_deref(),
            Some("1.2.3")
        );
    }

    #[test]
    fn a_hung_probe_stops_at_its_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let codex = fake_codex(
            dir.path(),
            "exec sleep 60",
            "ping -n 60 127.0.0.1 >nul 2>&1",
        );
        let started = Instant::now();
        assert_eq!(codex_version_at(&codex, Duration::from_millis(200)), None);
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "probe took {:?}",
            started.elapsed()
        );
    }
}

#[cfg(test)]
mod pat_strategy_tests {
    use super::*;
    use crate::core::LastGoodFailurePolicy;

    #[test]
    fn pat_auto_fallback_is_narrow() {
        assert!(pat_allows_auto_fallback(&ProviderError::AuthRequired));
        assert!(pat_allows_auto_fallback(&ProviderError::NotInstalled(
            "missing".into()
        )));
        assert!(!pat_allows_auto_fallback(&ProviderError::Parse(
            "bad".into()
        )));
        assert!(!pat_allows_auto_fallback(&ProviderError::Other(
            "server".into()
        )));
    }

    #[test]
    fn transport_failures_retain_but_authentication_failures_replace() {
        let provider = CodexProvider::new();
        assert_eq!(
            provider.last_good_failure_policy_for_error(&ProviderError::Timeout),
            LastGoodFailurePolicy::Preserve
        );
        assert_eq!(
            provider.last_good_failure_policy_for_error(&ProviderError::AuthRequired),
            LastGoodFailurePolicy::Replace
        );
    }
}

#[cfg(test)]
mod reset_credit_result_tests {
    use super::*;
    use crate::core::{RateWindow, UsageSnapshot};

    fn credits(body: &str) -> api::ResetCredits {
        serde_json::from_str(body).expect("reset credits fixture")
    }

    #[test]
    fn reset_credits_feed_monitoring_without_a_display_inventory_row() {
        let expiry = (chrono::Utc::now() + chrono::Duration::days(3)).to_rfc3339();
        let available = credits(&format!(
            r#"{{"available_count":1,"credits":[{{"status":"available","expires_at":"{expiry}"}}]}}"#
        ));
        let usage = UsageSnapshot::new(RateWindow::new(10.0));
        let result = fetch_result(usage.clone(), None, "oauth", None, Some(&available));
        assert!(result.inventory.is_empty());
        let observation = result.reset_credits.expect("observation");
        assert_eq!(observation.available_count, 1);
        assert_eq!(
            observation.next_expires_at.map(|at| at.to_rfc3339()),
            chrono::DateTime::parse_from_rfc3339(&expiry)
                .ok()
                .map(|at| at.with_timezone(&chrono::Utc).to_rfc3339())
        );

        let exhausted = credits(r#"{"available_count":0,"credits":[]}"#);
        let result = fetch_result(usage.clone(), None, "oauth", None, Some(&exhausted));
        assert!(result.inventory.is_empty());
        assert_eq!(
            result.reset_credits,
            Some(ResetCreditsObservation {
                available_count: 0,
                next_expires_at: None,
                credits: Vec::new(),
            })
        );

        let unknown = fetch_result(usage, None, "pat", None, None);
        assert!(unknown.inventory.is_empty());
        assert!(unknown.reset_credits.is_none());
    }

    /// Cost history scoping: the email only labels the cost snapshot when no
    /// account id came from the API, and the account identity (the
    /// ChatGPT account id that scopes weekly-reset state) is untouched by it.
    #[test]
    fn oauth_email_labels_cost_but_does_not_replace_account_identity() {
        let usage = UsageSnapshot::new(RateWindow::new(10.0)).with_email("parity.user@example.com");
        let cost = crate::core::CostSnapshot::new(125.5, "USD", "Credits");
        let result = fetch_result(
            usage.clone(),
            Some(cost),
            "oauth",
            Some("acct_123".to_string()),
            None,
        );
        assert_eq!(
            result.usage.account_email.as_deref(),
            Some("parity.user@example.com")
        );
        assert_eq!(
            result.cost.as_ref().and_then(|c| c.account_id.as_deref()),
            Some("parity.user@example.com")
        );
        assert_eq!(result.account_identity.as_deref(), Some("acct_123"));

        let keyed = crate::core::CostSnapshot::new(125.5, "USD", "Credits").with_account_id("api");
        let result = fetch_result(usage, Some(keyed), "oauth", None, None);
        assert_eq!(
            result.cost.as_ref().and_then(|c| c.account_id.as_deref()),
            Some("api")
        );
        assert!(result.account_identity.is_none());
    }
}

#[cfg(test)]
mod upcoming_reset_tests {
    use super::*;
    use crate::core::{RateWindow, UsageSnapshot};

    #[test]
    fn upcoming_reset_observation_comes_from_the_weekly_lane() {
        let resets_at = chrono::DateTime::parse_from_rfc3339("2026-12-18T00:00:00Z")
            .expect("reset boundary")
            .with_timezone(&chrono::Utc);
        let weekly = RateWindow::with_details(10.0, Some(10_080), Some(resets_at), None);
        let usage = UsageSnapshot::new(RateWindow::new(20.0)).with_secondary(weekly);
        let result = fetch_result(usage, None, "oauth", None, None);
        let observation = result.upcoming_reset.expect("weekly observation");
        assert_eq!(observation.window_minutes, Some(10_080));
        assert_eq!(observation.resets_at, Some(resets_at));
        assert_eq!(observation.remaining_percent, 90.0);

        let without_weekly = UsageSnapshot::new(RateWindow::new(20.0));
        let result = fetch_result(without_weekly, None, "oauth", None, None);
        assert!(result.upcoming_reset.is_none());
    }

    #[test]
    fn upcoming_reset_skips_weekly_lanes_with_unknown_usage() {
        let resets_at = chrono::DateTime::parse_from_rfc3339("2026-12-18T00:00:00Z")
            .expect("reset boundary")
            .with_timezone(&chrono::Utc);
        // A window that carries a boundary but no reported usage parses as
        // 0% used; it must not read as a full quota for the notifier.
        let unknown_weekly = RateWindow::with_details(0.0, Some(10_080), Some(resets_at), None)
            .with_usage_known(false);

        let usage =
            UsageSnapshot::new(RateWindow::new(20.0)).with_secondary(unknown_weekly.clone());
        let result = fetch_result(usage, None, "pat", None, None);
        assert!(result.upcoming_reset.is_none());

        let usage = UsageSnapshot::new(unknown_weekly);
        let result = fetch_result(usage, None, "pat", None, None);
        assert!(result.upcoming_reset.is_none());
    }

    #[test]
    fn upcoming_reset_keeps_an_explicit_zero_used_weekly_lane() {
        let resets_at = chrono::DateTime::parse_from_rfc3339("2026-12-18T00:00:00Z")
            .expect("reset boundary")
            .with_timezone(&chrono::Utc);
        let weekly = RateWindow::with_details(0.0, Some(10_080), Some(resets_at), None);
        let usage = UsageSnapshot::new(RateWindow::new(20.0)).with_secondary(weekly);
        let result = fetch_result(usage, None, "oauth", None, None);
        let observation = result.upcoming_reset.expect("weekly observation");
        assert_eq!(observation.remaining_percent, 100.0);
    }

    #[test]
    fn upcoming_reset_ignores_a_pat_weekly_window_without_usage() {
        let api = CodexApi::new();
        let (usage, _) = api
            .build_result_from_json_for_test(&serde_json::json!({
                "rate_limit": {
                    "primary_window": {
                        "used_percent": 20,
                        "limit_window_seconds": 18000,
                        "reset_at": 1893456000
                    },
                    "secondary_window": {
                        "limit_window_seconds": 604800,
                        "reset_at": 1894051200
                    }
                }
            }))
            .expect("usage");
        let weekly = usage.secondary.as_ref().expect("weekly lane");
        assert_eq!(weekly.window_minutes, Some(10_080));
        assert!(!weekly.usage_known());
        let result = fetch_result(usage, None, "pat", None, None);
        assert!(result.upcoming_reset.is_none());
    }
}

#[cfg(test)]
mod credits_detail_tests {
    use super::*;
    use crate::core::CostSnapshot;

    fn row(cost: &CostSnapshot) -> Option<(String, Option<String>, f64, f64)> {
        credits_detail(cost).map(|detail| {
            let progress = detail.progress().expect("credits bar");
            (
                detail.value().to_string(),
                detail.secondary_value().map(str::to_string),
                progress.used(),
                progress.total(),
            )
        })
    }

    #[test]
    fn balance_matches_the_upstream_credits_line_and_token_scale() {
        let detail = credits_detail(&CostSnapshot::new(125.5, "USD", "Credits")).expect("row");
        assert_eq!(detail.id(), "codex-credits");
        assert_eq!(detail.title(), "Credits");
        assert_eq!(
            row(&CostSnapshot::new(125.5, "USD", "Credits")),
            Some((
                "125.5 left".to_string(),
                Some("1K tokens".to_string()),
                125.5,
                1000.0
            ))
        );
    }

    #[test]
    fn fallback_scale_is_the_next_power_of_ten() {
        let cases = [
            (0.0, "0 left", "1 tokens", 1.0),
            (9.5, "9.5 left", "10 tokens", 10.0),
            (999.99, "999.99 left", "1K tokens", 1000.0),
            (1000.0, "1,000 left", "10K tokens", 10000.0),
            (2_500_000.0, "2,500,000 left", "10M tokens", 10_000_000.0),
        ];
        for (balance, value, scale_text, scale) in cases {
            let (v, secondary, _, total) =
                row(&CostSnapshot::new(balance, "USD", "Credits")).expect("row");
            assert_eq!(v, value, "balance {balance}");
            assert_eq!(secondary.as_deref(), Some(scale_text), "balance {balance}");
            assert_eq!(total, scale, "balance {balance}");
        }
    }

    #[test]
    fn spend_control_limit_shows_remaining_of_limit() {
        let cost = CostSnapshot::new(40.0, "USD", "Monthly credits").with_limit(100.0);
        assert_eq!(
            row(&cost),
            Some((
                "60 left".to_string(),
                Some("of 100".to_string()),
                60.0,
                100.0
            ))
        );
    }

    #[test]
    fn other_costs_produce_no_credits_row() {
        assert!(credits_detail(&CostSnapshot::new(3.0, "USD", "Monthly")).is_none());
    }

    #[test]
    fn fetch_result_carries_the_credits_row_only_with_credits() {
        let usage = crate::core::UsageSnapshot::new(crate::core::RateWindow::new(10.0));
        let with = fetch_result(
            usage.clone(),
            Some(CostSnapshot::new(125.5, "USD", "Credits")),
            "oauth",
            None,
            None,
        );
        assert_eq!(with.display_details().len(), 1);
        let without = fetch_result(usage, None, "oauth", None, None);
        assert!(without.display_details().is_empty());
    }
}

#[cfg(test)]
mod quota_history_metadata_tests {
    use super::*;
    use crate::core::{FetchContext, SourceMode, UsageSnapshot};
    use chrono::{Duration, Utc};

    /// The weekly-reset state file is shared per process; serialize these
    /// multi-fetch scenarios so one scenario cannot overwrite another's save.
    fn state_lock() -> &'static tokio::sync::Mutex<()> {
        static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        &LOCK
    }

    #[test]
    fn fetch_result_carries_the_account_id_as_quota_history_workspace() {
        let usage = UsageSnapshot::new(crate::core::RateWindow::new(10.0));
        for source in ["oauth", "pat"] {
            let result = fetch_result(
                usage.clone(),
                None,
                source,
                Some("acct_workspace".to_string()),
                None,
            );
            assert_eq!(
                result.quota_history_workspace(),
                Some("acct_workspace"),
                "{source}"
            );
            assert_eq!(result.account_identity.as_deref(), Some("acct_workspace"));
        }
        for account_identity in [None, Some(String::new()), Some("   ".to_string())] {
            let result = fetch_result(usage.clone(), None, "oauth", account_identity, None);
            assert!(result.quota_history_workspace().is_none());
        }
    }

    fn write_home(base_url: &str, account_id: &str, token: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp codex home");
        let auth = format!(
            r#"{{"tokens":{{"access_token":"{token}","refresh_token":"refresh-{account_id}","account_id":"{account_id}"}},"last_refresh":"{}"}}"#,
            Utc::now().to_rfc3339()
        );
        std::fs::write(dir.path().join("auth.json"), auth).expect("auth.json");
        std::fs::write(
            dir.path().join("config.toml"),
            format!("chatgpt_base_url = \"{base_url}\""),
        )
        .expect("config.toml");
        dir
    }

    fn usage_body(session: f64, weekly: f64, weekly_reset: i64) -> String {
        format!(
            r#"{{"plan_type":"plus","rate_limit":{{"primary_window":{{"used_percent":{session},"limit_window_seconds":18000}},"secondary_window":{{"used_percent":{weekly},"limit_window_seconds":604800,"reset_at":{weekly_reset}}}}}}}"#
        )
    }

    async fn mock_usage(
        server: &mut mockito::ServerGuard,
        status: usize,
        body: String,
    ) -> mockito::Mock {
        server
            .mock("GET", "/wham/usage")
            .expect(1)
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .create_async()
            .await
    }

    async fn mock_no_credits(server: &mut mockito::ServerGuard) {
        server
            .mock("GET", "/wham/rate-limit-reset-credits")
            .expect(1)
            .with_status(503)
            .with_body("no credits")
            .create_async()
            .await;
    }

    async fn fetch(home: &Path) -> crate::core::ProviderFetchResult {
        let api = CodexApi::new().with_codex_home(home);
        let provider = CodexProvider::with_api(api);
        let ctx = FetchContext {
            source_mode: SourceMode::OAuth,
            ..FetchContext::default()
        };
        provider.fetch_usage(&ctx).await.expect("codex fetch")
    }

    #[tokio::test]
    async fn weekly_reused_is_false_on_initial_publish() {
        let _state_guard = state_lock().lock().await;
        let mut server = mockito::Server::new_async().await;
        let boundary = (Utc::now() + Duration::days(10)).timestamp();
        mock_no_credits(&mut server).await;
        mock_usage(&mut server, 200, usage_body(20.0, 40.0, boundary)).await;
        let home = write_home(&server.url(), "acct_publish_1", "tok-publish-1");

        let result = fetch(home.path()).await;
        assert!(!result.weekly_reused);
        assert_eq!(result.usage.primary.used_percent, 20.0);
        assert_eq!(
            result.usage.secondary.as_ref().map(|w| w.used_percent),
            Some(40.0)
        );
        assert_eq!(result.quota_history_workspace(), Some("acct_publish_1"));
    }

    #[tokio::test]
    async fn initial_preserve_keeps_the_session_fresh_and_marks_the_weekly_reused() {
        let _state_guard = state_lock().lock().await;
        let mut server = mockito::Server::new_async().await;
        let published_boundary = (Utc::now() + Duration::days(10)).timestamp();
        let backward_boundary = (Utc::now() + Duration::days(8)).timestamp();
        mock_no_credits(&mut server).await;
        mock_usage(&mut server, 200, usage_body(20.0, 40.0, published_boundary)).await;
        let home = write_home(&server.url(), "acct_preserve_1", "tok-preserve-1");
        let first = fetch(home.path()).await;
        assert!(!first.weekly_reused);

        mock_usage(&mut server, 200, usage_body(30.0, 35.0, backward_boundary)).await;
        let second = fetch(home.path()).await;
        assert!(second.weekly_reused);
        assert_eq!(second.usage.primary.used_percent, 30.0);
        assert_eq!(
            second.usage.secondary.as_ref().map(|w| w.used_percent),
            Some(40.0)
        );
    }

    #[tokio::test]
    async fn confirmation_failure_early_return_marks_the_retained_weekly_reused() {
        let _state_guard = state_lock().lock().await;
        let mut server = mockito::Server::new_async().await;
        let boundary = (Utc::now() + Duration::days(10)).timestamp();
        mock_no_credits(&mut server).await;
        mock_usage(&mut server, 200, usage_body(20.0, 40.0, boundary)).await;
        let home = write_home(&server.url(), "acct_confirm_err_1", "tok-confirm-err-1");
        let first = fetch(home.path()).await;
        assert!(!first.weekly_reused);

        mock_usage(&mut server, 200, usage_body(25.0, 0.5, boundary)).await;
        mock_usage(&mut server, 500, "confirmation unavailable".to_string()).await;
        let second = fetch(home.path()).await;
        assert!(second.weekly_reused);
        assert_eq!(second.usage.primary.used_percent, 25.0);
        assert_eq!(
            second.usage.secondary.as_ref().map(|w| w.used_percent),
            Some(40.0)
        );
    }

    #[tokio::test]
    async fn confirmation_preserve_marks_the_retained_weekly_reused() {
        let _state_guard = state_lock().lock().await;
        let mut server = mockito::Server::new_async().await;
        let boundary = (Utc::now() + Duration::days(10)).timestamp();
        mock_no_credits(&mut server).await;
        mock_usage(&mut server, 200, usage_body(20.0, 40.0, boundary)).await;
        let home = write_home(&server.url(), "acct_confirm_preserve_1", "tok-cp-1");
        let first = fetch(home.path()).await;
        assert!(!first.weekly_reused);

        mock_usage(&mut server, 200, usage_body(25.0, 0.5, boundary)).await;
        mock_usage(&mut server, 200, usage_body(26.0, 0.5, boundary)).await;
        let second = fetch(home.path()).await;
        assert!(second.weekly_reused);
        assert_eq!(second.usage.primary.used_percent, 25.0);
        assert_eq!(
            second.usage.secondary.as_ref().map(|w| w.used_percent),
            Some(40.0)
        );
    }

    #[tokio::test]
    async fn preserve_without_published_weekly_keeps_the_fresh_weekly() {
        let _state_guard = state_lock().lock().await;
        let mut server = mockito::Server::new_async().await;
        let boundary = (Utc::now() + Duration::days(10)).timestamp();
        mock_no_credits(&mut server).await;
        mock_usage(&mut server, 200, usage_body(25.0, 0.5, boundary)).await;
        mock_usage(&mut server, 500, "confirmation unavailable".to_string()).await;
        let home = write_home(&server.url(), "acct_fresh_weekly_1", "tok-fresh-1");

        let result = fetch(home.path()).await;
        assert!(!result.weekly_reused);
        assert_eq!(result.usage.primary.used_percent, 25.0);
        assert_eq!(
            result.usage.secondary.as_ref().map(|w| w.used_percent),
            Some(0.5)
        );
    }
}
