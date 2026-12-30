//! Kiro provider implementation
//!
//! Fetches usage data from Kiro (Amazon's AI coding assistant).
//! Prefers the read-only `GetUsageLimits` service with the token `kiro-cli`
//! stores, and falls back to the CLI's `/usage` report on the V2 harness.

mod cli_path;
#[cfg(test)]
mod tests;
mod usage_limits;

pub use cli_path::find_kiro_cli;

use async_trait::async_trait;
use chrono::Datelike;
use regex_lite::Regex;
use std::path::Path;
use std::process::{Output, Stdio};
use tokio::process::Command;

use crate::core::{
    FetchContext, Provider, ProviderDisplayDetail, ProviderError, ProviderFetchResult, ProviderId,
    RateWindow, RefreshInteraction, SourceMode, UsageSnapshot, current_refresh_interaction,
};

/// `kiro-cli chat` arguments for the usage report, before harness selection.
const USAGE_ARGS: [&str; 3] = ["chat", "--no-interactive", "/usage"];
/// Selects the V2 harness for one invocation. Kiro CLI 3's V3 engine sends a
/// non-interactive `/usage` to the model as a prompt instead of running it.
const V2_HARNESS_FLAG: &str = "--v2";
/// An older CLI rejecting `--v2` (clap-style errors), upstream `KiroStatusProbe.runChatCommand`.
const REJECTED_V2_FLAG: &str = r#"(?m)^error: (?:unexpected argument|unrecognized option|unknown option) ['"]?--v2(?:['"\s]|$)"#;

/// One finished `kiro-cli` run, reduced to what the provider inspects.
struct CliRun {
    success: bool,
    stdout: String,
    stderr: String,
}

impl CliRun {
    fn from_output(output: Output) -> Self {
        Self {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// The report text: stdout, or stderr when stdout is blank.
    fn report(&self) -> &str {
        if self.stdout.trim().is_empty() {
            &self.stderr
        } else {
            &self.stdout
        }
    }

    /// True when the CLI failed because it does not know `--v2`. Both streams
    /// are checked, since the error can arrive on either.
    fn rejected_v2_flag(&self) -> bool {
        if self.success {
            return false;
        }
        let text = KiroProvider::strip_ansi(&format!("{}\n{}", self.stdout, self.stderr));
        Regex::new(REJECTED_V2_FLAG).is_ok_and(|re| re.is_match(&text))
    }
}

/// Runs the usage report on the V2 harness. A CLI that rejects `--v2` predates
/// harness selection and already produces the report, so it is retried once
/// without the flag. Any other failure is returned as is: retrying a V3 CLI
/// without `--v2` would send `/usage` to the model again.
async fn run_usage_command<R, F>(mut run: R) -> Result<CliRun, ProviderError>
where
    R: FnMut(Vec<&'static str>) -> F,
    F: Future<Output = Result<CliRun, ProviderError>>,
{
    let mut args = USAGE_ARGS.to_vec();
    args.push(V2_HARNESS_FLAG);
    let result = run(args).await?;
    if !result.rejected_v2_flag() {
        return Ok(result);
    }
    tracing::debug!("kiro-cli rejected --v2; retrying /usage without harness selection");
    run(USAGE_ARGS.to_vec()).await
}

/// Orders the Kiro sources like upstream `KiroStatusProbe.fetch()` (0.83.0):
/// 1. `GetUsageLimits` first; usable plan limits return without any chat.
/// 2. Otherwise the CLI report, enriched with the limits when they exist.
/// 3. A failed CLI report retries the API once (the CLI may have refreshed its
///    token) and keeps the CLI error unless that retry has usable plan limits.
///
/// `fetch_limits` is best effort and yields `None` on any failure. Sign-in,
/// missing-CLI and transport failures from the CLI path are returned unchanged.
async fn resolve_usage<L, LF, C, CF>(
    mut fetch_limits: L,
    run_cli: C,
) -> Result<CliReport, ProviderError>
where
    L: FnMut() -> LF,
    LF: Future<Output = Option<usage_limits::KiroUsageLimits>>,
    C: FnOnce() -> CF,
    CF: Future<Output = Result<CliReport, ProviderError>>,
{
    let mut limits = fetch_limits().await;
    if let Some(usage) = limits.as_ref().and_then(api_only_usage) {
        return Ok(usage.into());
    }

    match run_cli().await {
        Ok(report) => {
            if limits.is_none() {
                limits = fetch_limits().await;
            }
            Ok(match &limits {
                Some(limits) if limits.has_plan_metrics() => CliReport {
                    usage: usage_limits::apply_usage_limits(report.usage, limits),
                    credits_used_row: None,
                },
                Some(limits) => CliReport {
                    usage: usage_limits::apply_usage_limits(report.usage, limits),
                    credits_used_row: report.credits_used_row,
                },
                None => report,
            })
        }
        Err(error)
            if matches!(
                error,
                ProviderError::AuthRequired | ProviderError::NotInstalled(_)
            ) || error.is_transport_failure() =>
        {
            Err(error)
        }
        Err(error) => {
            if limits.is_none() {
                limits = fetch_limits().await;
            }
            limits
                .as_ref()
                .and_then(api_only_usage)
                .map(CliReport::from)
                .ok_or(error)
        }
    }
}

/// A snapshot from `GetUsageLimits` alone, when it carries usable plan limits.
/// The API has no plan label, so the login method is the generic `Kiro`.
fn api_only_usage(limits: &usage_limits::KiroUsageLimits) -> Option<UsageSnapshot> {
    if !limits.has_plan_metrics() {
        return None;
    }
    let usage = UsageSnapshot::new(RateWindow::informational("Usage unavailable"))
        .with_login_method("Kiro");
    Some(usage_limits::apply_usage_limits(usage, limits))
}

/// Best-effort `GetUsageLimits` read; every failure falls back to the CLI.
async fn fetch_limits_best_effort() -> Option<usage_limits::KiroUsageLimits> {
    match usage_limits::fetch_usage_limits().await {
        Ok(limits) => Some(limits),
        Err(error) => {
            tracing::debug!("Kiro GetUsageLimits unavailable: {error}");
            None
        }
    }
}

/// Kiro provider (AWS AI assistant)
#[derive(Default)]
pub struct KiroProvider;

struct CliReport {
    usage: UsageSnapshot,
    credits_used_row: Option<ProviderDisplayDetail>,
}

impl From<UsageSnapshot> for CliReport {
    fn from(usage: UsageSnapshot) -> Self {
        Self {
            usage,
            credits_used_row: None,
        }
    }
}

struct KiroCliUsage {
    plan_name: String,
    matched_new_format: bool,
    is_summary: bool,
    is_managed_plan: bool,
    reset_date: Option<chrono::DateTime<chrono::Utc>>,
    credits_percent: f64,
    matched_percent: bool,
    matched_credits: bool,
    credits_used_without_total: Option<f64>,
    bonus_window: Option<RateWindow>,
    overages_enabled: bool,
    overage_credits_used: Option<f64>,
    estimated_overage_cost: Option<f64>,
}

impl KiroProvider {
    pub fn new() -> Self {
        Self
    }

    /// Runs `kiro-cli` with piped output and no console window.
    async fn run_kiro(
        cli_path: &Path,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Result<Output, ProviderError> {
        #[cfg(windows)]
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        let mut cmd = Command::new(cli_path);
        cmd.args(args)
            .envs(env.iter().copied())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        cmd.output()
            .await
            .map_err(|e| ProviderError::Other(format!("Failed to run kiro-cli: {}", e)))
    }

    /// Check if user is logged in by running `kiro-cli whoami`
    async fn ensure_logged_in(cli_path: &Path) -> Result<(), ProviderError> {
        let output = Self::run_kiro(cli_path, &["whoami"], &[]).await?;

        let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();
        let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
        let combined = format!("{} {}", stdout, stderr);

        if combined.contains("not logged in") || combined.contains("login required") {
            return Err(ProviderError::AuthRequired);
        }

        if !output.status.success() {
            return Err(ProviderError::Other(format!(
                "kiro-cli whoami failed with status {}",
                output.status.code().unwrap_or(-1)
            )));
        }

        Ok(())
    }

    /// Fetch usage via kiro-cli
    async fn fetch_via_cli(&self) -> Result<CliReport, ProviderError> {
        let cli_path = cli_path::find_kiro_cli().ok_or_else(|| {
            ProviderError::NotInstalled(
                "kiro-cli not found. Install from https://kiro.dev".to_string(),
            )
        })?;
        // Background refreshes check the usage host before any CLI command runs,
        // including `whoami`. Offline, the CLI's sign-in attempt opens browser tabs.
        // Manual refreshes skip the check and keep the existing path.
        if current_refresh_interaction() == RefreshInteraction::Background {
            usage_limits::ensure_reachable().await?;
        }
        Self::ensure_logged_in(&cli_path).await?;

        // Windows intentionally uses pipe-first (stdout/stderr Stdio::piped) rather than a dual
        // ConPTY path: kiro-cli `/usage` under --no-interactive emits parseable text on pipes, and
        // a second ConPTY probe would add flaky process-lifetime cost without better quota data.
        let cli_path = cli_path.as_path();
        let run = run_usage_command(move |args| async move {
            Self::run_kiro(cli_path, &args, &[("TERM", "xterm-256color")])
                .await
                .map(CliRun::from_output)
        })
        .await?;
        let combined = run.report();

        // Check for login errors
        let lowered = combined.to_lowercase();
        if lowered.contains("not logged in")
            || lowered.contains("login required")
            || lowered.contains("failed to initialize auth portal")
            || lowered.contains("kiro-cli login")
            || lowered.contains("oauth error")
        {
            return Err(ProviderError::AuthRequired);
        }

        self.parse_cli_report(combined)
    }

    /// Parse CLI output to extract usage information
    #[doc(hidden)]
    pub fn parse_cli_output(&self, output: &str) -> Result<UsageSnapshot, ProviderError> {
        self.parse_cli_report(output).map(|report| report.usage)
    }

    fn parse_cli_report(&self, output: &str) -> Result<CliReport, ProviderError> {
        let stripped = Self::strip_ansi(output);
        let trimmed = stripped.trim();
        Self::validate_cli_output(trimmed, &stripped)?;
        let lowered = stripped.to_lowercase();
        let parsed = Self::parse_usage_fields(&stripped, &lowered);

        let mut usage = if let Some(usage) = Self::usage_without_metrics(&parsed) {
            usage
        } else {
            if !parsed.matched_percent && !parsed.matched_credits {
                return Err(ProviderError::Parse(
                    "Kiro CLI output did not include usable usage metrics".to_string(),
                ));
            }
            Self::usage_with_metrics(&parsed)
        };
        usage = Self::apply_overage_windows(usage, &parsed);

        if let Some(bonus) = parsed.bonus_window {
            usage = usage.with_secondary(bonus);
        }

        let credits_used_row = parsed.credits_used_without_total.and_then(|used| {
            let value = if (used - used.round()).abs() < 0.005 {
                format!("{:.0}", used.round())
            } else {
                format!("{:.2}", used)
            };
            let row = ProviderDisplayDetail::new("kiro-credits-used", "Credits used", value)?;
            match parsed.reset_date {
                Some(date) => row.with_secondary_value(format!("Resets {}", date.format("%b %-d"))),
                None => Some(row),
            }
        });

        Ok(CliReport {
            usage,
            credits_used_row,
        })
    }

    fn validate_cli_output(trimmed: &str, stripped: &str) -> Result<(), ProviderError> {
        if trimmed.is_empty() {
            return Err(ProviderError::Parse(
                "Empty output from kiro-cli".to_string(),
            ));
        }

        if stripped
            .to_lowercase()
            .contains("could not retrieve usage information")
        {
            return Err(ProviderError::Parse(
                "Kiro CLI could not retrieve usage information".to_string(),
            ));
        }

        Ok(())
    }

    fn usage_without_metrics(parsed: &KiroCliUsage) -> Option<UsageSnapshot> {
        if parsed.matched_percent
            || parsed.matched_credits
            || !(parsed.is_summary
                || parsed.credits_used_without_total.is_some()
                || (parsed.matched_new_format && parsed.is_managed_plan))
        {
            return None;
        }

        let method = if parsed.matched_new_format || parsed.plan_name != "Kiro" {
            parsed.plan_name.as_str()
        } else {
            "Kiro (installed)"
        };

        Some(
            UsageSnapshot::new(RateWindow::informational("Usage unavailable"))
                .with_login_method(method),
        )
    }

    fn usage_with_metrics(parsed: &KiroCliUsage) -> UsageSnapshot {
        let primary = RateWindow::with_details(
            parsed.credits_percent,
            RateWindow::monthly_window_minutes(parsed.reset_date),
            parsed.reset_date,
            None,
        );
        UsageSnapshot::new(primary).with_login_method(&parsed.plan_name)
    }

    fn parse_usage_fields(stripped: &str, lowered: &str) -> KiroCliUsage {
        let (plan_name, matched_new_format, is_summary) = Self::parse_plan_name(stripped);
        let (credits_percent, matched_percent, matched_credits) =
            Self::parse_credit_usage(stripped);
        let (overages_enabled, overage_credits_used, estimated_overage_cost) =
            Self::parse_overages(stripped);
        let credits_used_without_total = if matched_percent || matched_credits {
            None
        } else {
            Self::capture_number(
                stripped,
                r"(?m)^[ \t]*Credits[ \t]*\((\d+\.?\d*)[ \t]+used\)",
            )
        };

        KiroCliUsage {
            plan_name,
            matched_new_format,
            is_summary,
            is_managed_plan: lowered.contains("managed by admin")
                || lowered.contains("managed by organization"),
            reset_date: Self::capture_text(
                stripped,
                r"resets on (\d{4}-\d{2}-\d{2}|\d{2}/\d{2})\b",
            )
            .as_deref()
            .and_then(Self::parse_reset_date),
            credits_percent,
            matched_percent,
            matched_credits,
            credits_used_without_total,
            bonus_window: Self::parse_bonus_window(stripped),
            overages_enabled,
            overage_credits_used,
            estimated_overage_cost,
        }
    }

    fn parse_plan_name(stripped: &str) -> (String, bool, bool) {
        if let Some(summary_name) = Self::capture_text(
            stripped,
            r"(?m)^[ \t]*Plan:[ \t]*([^|\r\n]+?)[ \t]*\|[ \t]*[0-9]+[ \t]+usage breakdowns?[ \t]*\r?$",
        ) && !summary_name.trim().is_empty()
        {
            return (summary_name.trim().to_string(), true, true);
        }

        if let Some(plan_line) =
            Self::capture_text(stripped, r"(?m)^[ \t]*Plan:[ \t]*([^\r\n]+?)[ \t]*\r?$")
        {
            return (plan_line.trim().to_string(), true, false);
        }

        let header = Self::capture_text(
            stripped,
            r"(?m)Estimated Usage[ \t]*\|[^\n|]*\|[ \t]*([A-Z][A-Z0-9 +]+?)[ \t]*\r?(?:\||$)",
        )
        .or_else(|| Self::capture_text(stripped, r"\|\s*(KIRO\s+[\w+]+)"))
        .unwrap_or_else(|| "Kiro".to_string());
        (header, false, false)
    }

    fn parse_credit_usage(stripped: &str) -> (f64, bool, bool) {
        if let Some(percent) = Self::capture_number(stripped, r"█+\s*(\d+)%") {
            return (percent, true, false);
        }

        let Some((used, total)) =
            Self::capture_number_pair(stripped, r"\((\d+\.?\d*)\s+of\s+(\d+)\s+covered")
        else {
            return (0.0, false, false);
        };

        let percent = if total > 0.0 {
            (used / total) * 100.0
        } else {
            0.0
        };
        (percent, false, true)
    }

    fn parse_bonus_window(stripped: &str) -> Option<RateWindow> {
        let (used, total) =
            Self::capture_number_pair(stripped, r"Bonus credits:\s*(\d+\.?\d*)/(\d+)")?;
        if total <= 0.0 {
            return None;
        }

        let expiry_desc = Self::capture_text(stripped, r"expires in (\d+) days?")
            .map(|days| format!("expires in {days}d"));
        Some(RateWindow::with_details(
            (used / total) * 100.0,
            None,
            None,
            expiry_desc,
        ))
    }

    fn parse_overages(stripped: &str) -> (bool, Option<f64>, Option<f64>) {
        let enabled = Self::capture_text(stripped, r"(?i)Overages:\s*([^\n]+)")
            .is_some_and(|value| value.to_lowercase().starts_with("enabled"));
        let credits_used = Self::capture_number(stripped, r"(?i)Credits used:\s*(\d+\.?\d*)");
        let estimated_cost =
            Self::capture_number(stripped, r"(?i)Est\.\s*cost:\s*\$?(\d+\.?\d*)\s*USD");
        (enabled, credits_used, estimated_cost)
    }

    fn apply_overage_windows(mut usage: UsageSnapshot, parsed: &KiroCliUsage) -> UsageSnapshot {
        if !parsed.overages_enabled {
            return usage;
        }

        if let Some(credits) = parsed.overage_credits_used {
            usage = usage.with_extra_rate_window(
                "kiro-overage-credits",
                "Overage usage",
                RateWindow::informational(format!("{credits:.2} credits")),
            );
        }
        if let Some(cost) = parsed.estimated_overage_cost {
            usage = usage.with_extra_rate_window(
                "kiro-overage-cost",
                "Overage cost",
                RateWindow::informational(format!("${cost:.2} USD")),
            );
        }

        usage
    }

    fn capture_text(text: &str, pattern: &str) -> Option<String> {
        Regex::new(pattern)
            .ok()
            .and_then(|re| re.captures(text))
            .and_then(|caps| caps.get(1).map(|m| m.as_str().trim().to_string()))
    }

    fn capture_number(text: &str, pattern: &str) -> Option<f64> {
        Self::capture_text(text, pattern)?.parse().ok()
    }

    fn capture_number_pair(text: &str, pattern: &str) -> Option<(f64, f64)> {
        Regex::new(pattern)
            .ok()
            .and_then(|re| re.captures(text))
            .and_then(|caps| {
                Some((
                    caps.get(1)?.as_str().parse().ok()?,
                    caps.get(2)?.as_str().parse().ok()?,
                ))
            })
    }

    /// Strip ANSI escape sequences from text
    fn strip_ansi(text: &str) -> String {
        // Simple ANSI stripping - remove escape sequences
        let mut result = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();

        while let Some(c) = chars.next() {
            if c == '\x1B' {
                // Skip escape sequence
                if chars.peek() == Some(&'[') {
                    chars.next(); // consume '['
                    // Skip until we hit a letter
                    while let Some(&next) = chars.peek() {
                        chars.next();
                        if next.is_ascii_alphabetic() {
                            break;
                        }
                    }
                } else if chars.peek() == Some(&']') {
                    // OSC sequence - skip until BEL or ST
                    for next in chars.by_ref() {
                        if next == '\x07' || next == '\\' {
                            break;
                        }
                    }
                }
            } else {
                result.push(c);
            }
        }

        result
    }

    /// Parse reset date from YYYY-MM-DD or MM/DD format
    fn parse_reset_date(date_str: &str) -> Option<chrono::DateTime<chrono::Utc>> {
        if let Ok(date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") {
            return Some(date.and_hms_opt(0, 0, 0)?.and_utc());
        }

        let parts: Vec<&str> = date_str.split('/').collect();
        if parts.len() != 2 {
            return None;
        }

        let month: u32 = parts[0].parse().ok()?;
        let day: u32 = parts[1].parse().ok()?;

        let now = chrono::Utc::now();
        let current_year = now.year();

        // Try current year first
        if let Some(date) = chrono::NaiveDate::from_ymd_opt(current_year, month, day) {
            let datetime = date.and_hms_opt(0, 0, 0)?;
            let utc =
                chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(datetime, chrono::Utc);
            if utc > now {
                return Some(utc);
            }
        }

        // If in the past, use next year
        if let Some(date) = chrono::NaiveDate::from_ymd_opt(current_year + 1, month, day) {
            let datetime = date.and_hms_opt(0, 0, 0)?;
            return Some(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
                datetime,
                chrono::Utc,
            ));
        }

        None
    }
}

#[async_trait]
impl Provider for KiroProvider {
    fn spawns_cli_child(&self) -> bool {
        true
    }

    fn id(&self) -> ProviderId {
        ProviderId::Kiro
    }

    // Plan credits (primary) represent Kiro; the bonus pool (secondary)
    // only takes over once a lane is exhausted.
    fn automatic_metric_follows_lane_order(&self) -> bool {
        true
    }

    // A background refresh that fails its reachability check keeps the last good
    // usage instead of showing an error. Note: the shared transport classification
    // also covers timeouts and connection failures from any refresh, including manual
    // ones; Kiro's CLI parse and auth errors are unaffected.
    fn retains_last_good_on_transport_failure(&self) -> bool {
        true
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching Kiro usage");

        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Cli | SourceMode::Web => {
                // Web has no independent Kiro transport; it intentionally shares
                // the API-first read with the CLI report fallback. The source label
                // stays "cli" like upstream: the CLI owns the token in both paths.
                let report =
                    resolve_usage(fetch_limits_best_effort, || self.fetch_via_cli()).await?;
                Ok(ProviderFetchResult::new(report.usage, "cli")
                    .with_display_detail(report.credits_used_row))
            }
            SourceMode::OAuth => Err(ProviderError::UnsupportedSource(SourceMode::OAuth)),
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Cli]
    }
    /// Kiro's CLI probes raise `NotInstalled` when the `kiro-cli` binary is
    /// missing ("kiro-cli not found. Install from https://kiro.dev") — an
    /// installation gap, not a credential problem — so it surfaces as an
    /// offline local runtime (matching the pre-backend classifier's
    /// treatment of CLI-presence failures). The guard is message-scoped:
    /// the state-database token lookup ("Kiro CLI state database not found
    /// at ...") is auth-flavored and keeps the default mapping.
    fn error_state_kind(&self, error: &ProviderError) -> crate::core::ProviderStateKind {
        match error {
            ProviderError::NotInstalled(msg) if msg.contains("kiro-cli not found") => {
                crate::core::ProviderStateKind::LocalRuntimeOffline
            }
            _ => error.state_kind(),
        }
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::string::string_regex;

    /// A plan name inside the Estimated Usage header alphabet: an uppercase
    /// lead, then uppercase letters, digits, `+` and single spaces.
    fn plan_strategy() -> impl Strategy<Value = String> {
        (
            string_regex("[A-Z][A-Z0-9+]{0,9}").expect("valid plan word regex"),
            prop::collection::vec(
                string_regex("[A-Z0-9+]{1,9}").expect("valid plan word regex"),
                0..=3,
            ),
        )
            .prop_map(|(first, rest)| {
                let mut words = vec![first];
                words.extend(rest);
                words.join(" ")
            })
            .prop_filter("the header pattern needs at least two characters", |plan| {
                plan.len() >= 2
            })
    }

    /// The middle header cell (`resets on ...` in real reports). It never
    /// contains `|` or a newline, and never the words "Estimated Usage" or
    /// "Plan:" so it cannot shadow the generated row.
    fn middle_strategy() -> impl Strategy<Value = &'static str> {
        prop_oneof![
            Just(""),
            Just("resets on 2026-12-01"),
            Just("resets on 12/01"),
            Just(" quota summary "),
            Just(" resets in 3 days "),
        ]
    }

    /// What may follow the plan cell: spaces, a closing pipe, or end of line.
    fn suffix_strategy() -> impl Strategy<Value = &'static str> {
        prop_oneof![
            Just(""),
            Just(" |"),
            Just("   "),
            Just("\r"),
            Just("\t|"),
            Just(" | 50% | next"),
        ]
    }

    /// Noise lines carry no `|`, `:` or newline, so they can never form a
    /// `Plan:` row or a second Estimated Usage header.
    fn noise_strategy() -> impl Strategy<Value = String> {
        string_regex("[A-Za-z0-9 .,()%/-]{0,32}").expect("valid noise regex")
    }

    proptest! {
        /// B068 (0.85.0): a multi-word plan in the CLI's "Estimated Usage"
        /// header keeps every word — "KIRO PRO MAX" must not degrade to
        /// "KIRO PRO" (fix commit 6cb830265).
        #[test]
        fn estimated_usage_header_keeps_every_plan_word(
            plan in plan_strategy(),
            middle in middle_strategy(),
            suffix in suffix_strategy(),
            before in prop::collection::vec(noise_strategy(), 0..=3),
            after in prop::collection::vec(noise_strategy(), 0..=2),
        ) {
            let mut text = String::new();
            for line in &before {
                text.push_str(line);
                text.push('\n');
            }
            text.push_str(&format!("Estimated Usage | {middle} | {plan}{suffix}\n"));
            for line in &after {
                text.push_str(line);
                text.push('\n');
            }
            let (name, new_format, summary) = KiroProvider::parse_plan_name(&text);
            prop_assert_eq!(name, plan, "plan name lost words in {:?}", text);
            prop_assert!(!new_format && !summary, "header path flags in {text:?}");
        }
    }
}
