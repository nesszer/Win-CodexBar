use chrono::{TimeZone, Utc};

use std::cell::{Cell, RefCell};
use std::future::ready;

use super::{CliReport, CliRun, KiroProvider, resolve_usage, run_usage_command, usage_limits};
use crate::core::{Provider, ProviderError, ProviderId, RateWindow};

fn parse(output: &str) -> crate::core::UsageSnapshot {
    KiroProvider::new()
        .parse_cli_output(output)
        .expect("Kiro CLI output should parse")
}

fn limits(plan_limit: f64, plan_used: f64) -> usage_limits::KiroUsageLimits {
    usage_limits::KiroUsageLimits {
        plan_limit,
        plan_used,
        overage_used: 0.0,
        overage_cap: None,
        overage_enabled: Some(false),
        overage_charges: None,
        overage_rate: None,
        currency_code: "USD".to_string(),
        resets_at: Utc.timestamp_opt(1_790_812_800, 0).single().unwrap(),
        has_unseparated_bonus: false,
    }
}

#[test]
fn summary_preserves_plan_without_inventing_usage() {
    let usage = parse("\u{1b}[32mPlan: KIRO PRO MAX | 1 usage breakdowns\u{1b}[0m\n");

    assert_eq!(usage.login_method.as_deref(), Some("KIRO PRO MAX"));
    assert!(usage.primary.is_informational);
    assert_eq!(usage.primary.used_percent, 0.0);
    assert_eq!(
        usage.primary.reset_description.as_deref(),
        Some("Usage unavailable")
    );
}

#[test]
fn managed_plan_without_metrics_is_unavailable() {
    let usage = parse("Plan: Q Developer Pro\nYour plan is managed by admin\n");

    assert_eq!(usage.login_method.as_deref(), Some("Q Developer Pro"));
    assert!(usage.primary.is_informational);
}

#[test]
fn managed_marker_without_plan_is_not_a_valid_summary() {
    assert!(
        KiroProvider::new()
            .parse_cli_output("Your plan is managed by admin\n")
            .is_err()
    );
}

#[test]
fn malformed_summaries_do_not_become_plan_only_usage() {
    for output in [
        "Plan: KIRO PRO MAX",
        "Plan: KIRO PRO MAX | usage breakdowns",
        "Plan: KIRO PRO MAX | -1 usage breakdowns",
        "Plan: KIRO PRO MAX | 1.5 usage breakdowns",
        "Plan: KIRO PRO MAX | 1 usage breakdowns failed",
        "Plan: | 1 usage breakdowns",
        "echo Plan: KIRO PRO MAX | 1 usage breakdowns",
        "Plan: KIRO PRO MAX |\n1 usage breakdowns",
    ] {
        assert!(
            KiroProvider::new().parse_cli_output(output).is_err(),
            "expected parse failure for {output:?}"
        );
    }
}

#[test]
fn summary_with_real_zero_usage_keeps_available_allowance() {
    let usage = parse(
        "Plan: KIRO PRO MAX | 1 usage breakdowns\nCredits (0 of 5000 covered in plan)\nresets on 12/31\n",
    );

    assert_eq!(usage.login_method.as_deref(), Some("KIRO PRO MAX"));
    assert!(!usage.primary.is_informational);
    assert_eq!(usage.primary.used_percent, 0.0);
    assert!(usage.primary.resets_at.is_some());
}

#[test]
fn plan_only_summary_keeps_bonus_and_overage_metadata() {
    let usage = parse(
        "Plan: KIRO PRO MAX | 1 usage breakdowns\n\
         Bonus credits: 10/100 credits used, expires in 3 days\n\
         Overages: Enabled\n\
         Credits used: 4.5\n\
         Est. cost: $1.25 USD\n",
    );

    assert!(usage.primary.is_informational);
    assert_eq!(
        usage.secondary.as_ref().map(|window| window.used_percent),
        Some(10.0)
    );
    assert_eq!(usage.extra_rate_windows.len(), 2);
    assert!(
        usage
            .extra_rate_windows
            .iter()
            .any(|row| row.id == "kiro-overage-credits" && row.window.is_informational)
    );
    assert!(
        usage
            .extra_rate_windows
            .iter()
            .any(|row| row.id == "kiro-overage-cost" && row.window.is_informational)
    );
}

#[test]
fn positive_api_allowance_enriches_plan_only_summary() {
    let usage = usage_limits::apply_usage_limits(
        parse("Plan: KIRO PRO MAX | 1 usage breakdowns\n"),
        &limits(5000.0, 282.49),
    );

    assert!(!usage.primary.is_informational);
    assert!((usage.primary.used_percent - 5.6498).abs() < 0.0001);
    assert_eq!(
        usage.primary.resets_at,
        Some(limits(5000.0, 282.49).resets_at)
    );
    assert!(usage.primary.reset_description.is_none());
}

#[test]
fn zero_api_allowance_preserves_unknown_or_cli_metrics() {
    let unknown = usage_limits::apply_usage_limits(
        parse("Plan: KIRO PRO MAX | 1 usage breakdowns\n"),
        &limits(0.0, 0.0),
    );
    assert!(unknown.primary.is_informational);

    let known = usage_limits::apply_usage_limits(
        parse(
            "Plan: KIRO PRO MAX | 1 usage breakdowns\nCredits (20 of 50 covered in plan)\nresets on 12/31\n",
        ),
        &limits(0.0, 0.0),
    );
    assert!(!known.primary.is_informational);
    assert_eq!(known.primary.used_percent, 40.0);
    assert!(known.primary.resets_at.is_some());
}

#[test]
fn cli_credit_window_with_reset_gets_calendar_month_pace() {
    let usage = parse("Plan: KIRO PRO\nCredits (60 of 100 covered in plan)\nresets on 03/01\n");
    let resets_at = usage.primary.resets_at.expect("reset date");

    assert_eq!(
        usage.primary.window_minutes,
        RateWindow::calendar_month_window_minutes(resets_at)
    );
    let now = resets_at - chrono::Duration::days(10);
    let capability = ProviderId::Kiro.pace_capability();
    assert!(capability.supports_reset_window_pace(&usage.primary, now));

    // The CLI reset may land in a 28-, 29- or 31-day month, so derive the
    // elapsed share from the stored calendar length.
    let month_days = f64::from(usage.primary.window_minutes.unwrap()) / (24.0 * 60.0);
    let expected = (month_days - 10.0) / month_days * 100.0;
    let pace = capability
        .reset_window_pace(&usage.primary, now, None)
        .expect("pace for a future reset");
    assert!((pace.expected_used_percent - expected).abs() < 0.01);
    assert_eq!(pace.actual_used_percent, 60.0);
    assert!((pace.delta_percent - (60.0 - expected)).abs() < 0.01);
    assert!(pace.will_last_to_reset);
}

#[test]
fn cli_credit_window_without_reset_has_no_window_length() {
    let usage = parse("Plan: KIRO PRO\nCredits (20 of 100 covered in plan)\n");

    assert_eq!(usage.primary.used_percent, 20.0);
    assert!(usage.primary.resets_at.is_none());
    assert_eq!(usage.primary.window_minutes, None);
    assert!(
        !ProviderId::Kiro
            .pace_capability()
            .supports_reset_window_pace(&usage.primary, Utc::now())
    );
}

#[test]
fn api_allowance_sizes_the_monthly_window_from_its_reset() {
    let reset = limits(5000.0, 282.49).resets_at;
    let usage = usage_limits::apply_usage_limits(
        parse("Plan: KIRO PRO MAX | 1 usage breakdowns\n"),
        &limits(5000.0, 282.49),
    );

    assert_eq!(
        usage.primary.window_minutes,
        RateWindow::calendar_month_window_minutes(reset)
    );
    // The fixture reset is 2026-10-01 00:00 UTC, so the window is September
    // (30 days) and five days before the reset 25 of 30 days have elapsed.
    assert_eq!(usage.primary.window_minutes, Some(30 * 24 * 60));
    let pace = ProviderId::Kiro
        .pace_capability()
        .reset_window_pace(&usage.primary, reset - chrono::Duration::days(5), None)
        .expect("pace for a future reset");
    assert!((pace.expected_used_percent - 25.0 / 30.0 * 100.0).abs() < 0.01);
    assert!((pace.actual_used_percent - 5.6498).abs() < 0.0001);
    assert_eq!(pace.stage, crate::core::PaceStage::FarBehind);
    assert!(pace.will_last_to_reset);
}

#[test]
fn expired_reset_gives_no_pace() {
    let reset = limits(5000.0, 282.49).resets_at;
    let usage = usage_limits::apply_usage_limits(
        parse("Plan: KIRO PRO MAX | 1 usage breakdowns\n"),
        &limits(5000.0, 282.49),
    );
    let capability = ProviderId::Kiro.pace_capability();

    assert!(
        capability
            .reset_window_pace(&usage.primary, reset + chrono::Duration::hours(1), None)
            .is_none()
    );
    assert!(
        capability
            .reset_window_pace(&usage.primary, reset, None)
            .is_none()
    );
}

#[test]
fn bonus_window_does_not_get_monthly_pace() {
    let usage = parse(
        "Plan: KIRO PRO\nCredits (20 of 100 covered in plan)\nresets on 03/01\n\
         Bonus credits: 10/100 credits used, expires in 3 days\n",
    );
    let bonus = usage.secondary.expect("bonus window");

    assert!(
        !ProviderId::Kiro
            .pace_capability()
            .supports_reset_window_pace(&bonus, Utc::now())
    );
}

#[test]
fn cli_presence_maps_to_local_runtime_offline_but_state_db_stays_default() {
    assert_eq!(
        KiroProvider::new().error_state_kind(&ProviderError::NotInstalled(
            "kiro-cli not found. Install from https://kiro.dev".to_string(),
        )),
        crate::core::ProviderStateKind::LocalRuntimeOffline
    );
    // The state-database token lookup is auth-flavored and keeps the
    // default mapping.
    assert_eq!(
        KiroProvider::new().error_state_kind(&ProviderError::NotInstalled(
            "Kiro CLI state database not found at C:\\Users\\x\\Kiro-Cli\\data.sqlite3".to_string(),
        )),
        crate::core::ProviderStateKind::NeedsAuthentication
    );
}

#[test]
fn transport_failures_keep_last_good_while_sign_in_failures_replace_it() {
    use crate::core::{LastGoodFailurePolicy, Provider};

    let provider = KiroProvider::new();
    assert!(provider.retains_last_good_on_transport_failure());
    assert_eq!(
        provider.last_good_failure_policy_for_error(&ProviderError::Timeout),
        LastGoodFailurePolicy::Preserve
    );
    assert_eq!(
        provider.last_good_failure_policy_for_error(&ProviderError::AuthRequired),
        LastGoodFailurePolicy::Replace
    );
}

/// `kiro-cli chat --no-interactive /usage --v2` on Kiro CLI 3.6 (issue #1080).
const CLI_V2_USAGE: &str = "Estimated Usage | resets on 2026-12-01 | KIRO PRO MAX\n\
Credits (4474.77 of 5000 covered in plan), 89.5%\n\
Overages: Disabled\n\
Your plan is managed by your organization's administrator.\n";

/// The same command without `--v2` under the V3 engine: the model answers in prose.
const CLI_V3_PROSE: &str = "I can't run `/usage` from this session. It's a Kiro client command, \
and none of my tools can read your usage or credit totals.\n";

/// A pre-harness-selection CLI rejecting the flag, clap style.
const CLI_REJECTS_V2: &str = "\u{1b}[1;31merror:\u{1b}[0m unexpected argument '--v2' found\n\n\
  tip: to pass '--v2' as a value, use '-- --v2'\n\n\
Usage: kiro-cli chat [OPTIONS] [INPUT]\n";

fn cli_run(success: bool, stdout: &str, stderr: &str) -> CliRun {
    CliRun {
        success,
        stdout: stdout.to_string(),
        stderr: stderr.to_string(),
    }
}

/// Runs `run_usage_command` against scripted CLI results and records each argument list.
async fn usage_command_calls(
    results: Vec<Result<CliRun, ProviderError>>,
) -> (Result<CliRun, ProviderError>, Vec<String>) {
    let mut results = results.into_iter();
    let mut calls = Vec::new();
    let result = run_usage_command(|args| {
        calls.push(args.join(" "));
        ready(results.next().expect("unexpected extra kiro-cli run"))
    })
    .await;
    (result, calls)
}

#[test]
fn cli_v2_report_parses_plan_credits() {
    let usage = parse(CLI_V2_USAGE);

    assert!(!usage.primary.is_informational);
    assert!((usage.primary.used_percent - 89.4954).abs() < 0.001);
    assert_eq!(usage.login_method.as_deref(), Some("KIRO PRO MAX"));
}

#[test]
fn cli_v2_report_reads_the_iso_reset_date() {
    let usage = parse(CLI_V2_USAGE);

    assert_eq!(
        usage.primary.resets_at,
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).single()
    );
}

#[test]
fn reset_date_with_extra_digits_gives_no_reset_date() {
    for (valid, malformed) in [
        ("resets on 2026-12-01", "resets on 2026-12-011"),
        ("resets on 2026-12-01", "resets on 12/011"),
    ] {
        let report = CLI_V2_USAGE.replacen(valid, malformed, 1);
        assert_ne!(report, CLI_V2_USAGE);
        assert_eq!(parse(&report).primary.resets_at, None, "{malformed}");
    }
}

#[test]
fn estimated_usage_header_keeps_a_mixed_case_plan_whole() {
    for (header, plan) in [
        ("Estimated Usage | resets on 12/01 | KIRO Pro+", "KIRO Pro+"),
        (
            "Estimated Usage | resets on 2026-12-01 | KIRO PRO MAX   ",
            "KIRO PRO MAX",
        ),
        (
            "Estimated Usage | resets on 2026-12-01 | KIRO PRO MAX |",
            "KIRO PRO MAX",
        ),
        (
            "Estimated Usage | resets on 2026-12-01 | KIRO PRO MAX\r",
            "KIRO PRO MAX",
        ),
    ] {
        let text = format!("{header}\nCredits (10.00 of 100 covered in plan), 10%\n");
        let usage = parse(&text);
        assert_eq!(usage.login_method.as_deref(), Some(plan), "{header:?}");
    }
}

#[test]
fn plan_names_preserve_the_plus_in_every_header_form() {
    for header in [
        "| KIRO PRO+                                          |",
        "┃ | KIRO PRO+ ┃",
        "Estimated Usage | resets on 2026-12-01 | KIRO PRO+",
        "Plan: KIRO PRO+",
        "Plan: KIRO PRO+ | 1 usage breakdowns",
        "\u{1b}[1mEstimated Usage\u{1b}[0m | resets on 2026-12-01 | \u{1b}[32mKIRO PRO+\u{1b}[0m",
    ] {
        let usage = parse(&format!(
            "{header}\nCredits (500 of 2000 covered in plan)\n"
        ));

        assert_eq!(
            usage.login_method.as_deref(),
            Some("KIRO PRO+"),
            "{header:?}"
        );
    }
}

#[test]
fn cli_v3_prose_answer_is_a_parse_error() {
    let error = KiroProvider::new()
        .parse_cli_output(CLI_V3_PROSE)
        .expect_err("a model answer has no usage metrics");

    assert!(matches!(error, ProviderError::Parse(_)));
}

#[tokio::test]
async fn usage_command_selects_the_v2_harness() {
    let (result, calls) = usage_command_calls(vec![Ok(cli_run(true, CLI_V2_USAGE, ""))]).await;

    assert_eq!(calls, ["chat --no-interactive /usage --v2"]);
    assert_eq!(result.expect("usage run").report(), CLI_V2_USAGE);
}

#[tokio::test]
async fn cli_rejecting_v2_is_retried_once_without_it() {
    for (stdout, stderr) in [("", CLI_REJECTS_V2), (CLI_REJECTS_V2, "")] {
        let (result, calls) = usage_command_calls(vec![
            Ok(cli_run(false, stdout, stderr)),
            Ok(cli_run(true, CLI_V2_USAGE, "")),
        ])
        .await;

        assert_eq!(
            calls,
            [
                "chat --no-interactive /usage --v2",
                "chat --no-interactive /usage"
            ]
        );
        assert_eq!(result.expect("retried usage run").report(), CLI_V2_USAGE);
    }
}

#[tokio::test]
async fn other_failures_do_not_retry_without_v2() {
    for run in [
        // Any other non-zero exit, even one that mentions the flag in prose.
        cli_run(
            false,
            "",
            "error: failed to reach the service with --v2 enabled\n",
        ),
        cli_run(false, "", "error: unexpected argument '--v3' found\n"),
        // A successful V3 prose answer must never trigger a flagless retry.
        cli_run(true, CLI_V3_PROSE, ""),
        // A successful run that merely quotes the error text.
        cli_run(true, CLI_REJECTS_V2, ""),
    ] {
        let (_, calls) = usage_command_calls(vec![Ok(run)]).await;
        assert_eq!(calls, ["chat --no-interactive /usage --v2"]);
    }

    let (result, calls) = usage_command_calls(vec![Err(ProviderError::Other(
        "Failed to run kiro-cli".into(),
    ))])
    .await;
    assert_eq!(calls, ["chat --no-interactive /usage --v2"]);
    assert!(matches!(result, Err(ProviderError::Other(_))));
}

/// Runs `resolve_usage` with scripted API answers; returns the result, API calls and CLI calls.
async fn resolve_with(
    api: Vec<Option<usage_limits::KiroUsageLimits>>,
    cli: Result<crate::core::UsageSnapshot, ProviderError>,
) -> (
    Result<crate::core::UsageSnapshot, ProviderError>,
    usize,
    usize,
) {
    let api = RefCell::new(api.into_iter());
    let api_calls = Cell::new(0);
    let cli_calls = Cell::new(0);
    let result = resolve_usage(
        || {
            api_calls.set(api_calls.get() + 1);
            ready(api.borrow_mut().next().expect("unexpected extra API call"))
        },
        || {
            cli_calls.set(cli_calls.get() + 1);
            ready(cli.map(CliReport::from))
        },
    )
    .await;
    (result.map(|r| r.usage), api_calls.get(), cli_calls.get())
}

/// Runs `resolve_usage` with scripted API answers and a scripted CLI report.
async fn resolve_report_with(
    api: Vec<Option<usage_limits::KiroUsageLimits>>,
    cli: Result<CliReport, ProviderError>,
) -> (Result<CliReport, ProviderError>, usize, usize) {
    let api = RefCell::new(api.into_iter());
    let api_calls = Cell::new(0);
    let cli_calls = Cell::new(0);
    let result = resolve_usage(
        || {
            api_calls.set(api_calls.get() + 1);
            ready(api.borrow_mut().next().expect("unexpected extra API call"))
        },
        || {
            cli_calls.set(cli_calls.get() + 1);
            ready(cli)
        },
    )
    .await;
    (result, api_calls.get(), cli_calls.get())
}

#[test]
fn credit_pool_shows_the_credits_used_without_a_gauge_or_total() {
    for used in ["0.22", "0"] {
        let output = format!(
            "Estimated Usage | resets on 2026-12-01 | KIRO CREDIT POOLING\n\
             Credits ({used} used)\n\
             Your plan is managed by your organization's administrator.\n"
        );
        let report = KiroProvider::new()
            .parse_cli_report(&output)
            .expect("credit pool report should parse");
        assert!(report.usage.primary.is_informational);
        assert_eq!(
            report.usage.login_method.as_deref(),
            Some("KIRO CREDIT POOLING")
        );
        let row = report.credits_used_row.expect("credits used row");
        assert_eq!(row.title(), "Credits used");
        assert_eq!(row.value(), used);
        assert_eq!(row.secondary_value(), Some("Resets Dec 1"));
    }
}

#[tokio::test]
async fn credit_pool_row_survives_zero_api_limits_and_is_replaced_by_a_plan_limit() {
    let pooled = KiroProvider::new()
        .parse_cli_report("Credits (0.22 used)")
        .expect("pooled report should parse");
    let (result, api_calls, cli_calls) =
        resolve_report_with(vec![Some(limits(0.0, 0.0))], Ok(pooled)).await;
    let report = result.expect("pooled usage");
    assert_eq!((api_calls, cli_calls), (1, 1));
    assert!(report.usage.primary.is_informational);
    let row = report.credits_used_row.expect("credits used row kept");
    assert_eq!(row.title(), "Credits used");
    assert_eq!(row.value(), "0.22");

    let pooled = KiroProvider::new()
        .parse_cli_report("Credits (0.22 used)")
        .expect("pooled report should parse");
    let (result, api_calls, cli_calls) =
        resolve_report_with(vec![None, Some(limits(1000.0, 282.49))], Ok(pooled)).await;
    let report = result.expect("enriched usage");
    assert_eq!((api_calls, cli_calls), (2, 1));
    assert!(!report.usage.primary.is_informational);
    assert!((report.usage.primary.used_percent - 28.249).abs() < 0.001);
    assert!(report.credits_used_row.is_none());
}

#[tokio::test]
async fn usable_api_limits_skip_the_cli_chat() {
    let (result, api_calls, cli_calls) =
        resolve_with(vec![Some(limits(5000.0, 4474.77))], Ok(parse(CLI_V2_USAGE))).await;

    let usage = result.expect("API usage");
    assert_eq!((api_calls, cli_calls), (1, 0));
    assert_eq!(usage.login_method.as_deref(), Some("Kiro"));
    assert!(!usage.primary.is_informational);
    assert!((usage.primary.used_percent - 89.4954).abs() < 0.001);
    assert_eq!(usage.primary.resets_at, Some(limits(1.0, 0.0).resets_at));
}

#[tokio::test]
async fn unusable_api_limits_fall_back_to_the_cli_and_still_enrich_it() {
    let mut bonus = limits(60.0, 10.0);
    bonus.has_unseparated_bonus = true;
    for unusable in [limits(0.0, 0.0), bonus] {
        let (result, api_calls, cli_calls) =
            resolve_with(vec![Some(unusable)], Ok(parse(CLI_V2_USAGE))).await;

        let usage = result.expect("CLI usage");
        assert_eq!((api_calls, cli_calls), (1, 1));
        // The CLI report keeps its own plan label rather than the API's generic one.
        assert!(
            usage
                .login_method
                .as_deref()
                .is_some_and(|plan| plan.starts_with("KIRO PRO"))
        );
        assert!((usage.primary.used_percent - 89.4954).abs() < 0.001);
    }
}

#[tokio::test]
async fn unavailable_api_falls_back_to_the_cli_and_retries_enrichment() {
    let (result, api_calls, cli_calls) = resolve_with(
        vec![None, Some(limits(5000.0, 1000.0))],
        Ok(parse(CLI_V2_USAGE)),
    )
    .await;

    let usage = result.expect("enriched CLI usage");
    assert_eq!((api_calls, cli_calls), (2, 1));
    // The CLI report keeps its own plan label rather than the API's generic one.
    assert!(
        usage
            .login_method
            .as_deref()
            .is_some_and(|plan| plan.starts_with("KIRO PRO"))
    );
    assert!((usage.primary.used_percent - 20.0).abs() < 0.001);
}

#[tokio::test]
async fn failed_cli_report_is_recovered_by_a_retried_api_read() {
    let cli_error = KiroProvider::new()
        .parse_cli_output(CLI_V3_PROSE)
        .expect_err("prose answer");
    let (result, api_calls, cli_calls) =
        resolve_with(vec![None, Some(limits(5000.0, 2500.0))], Err(cli_error)).await;

    let usage = result.expect("recovered API usage");
    assert_eq!((api_calls, cli_calls), (2, 1));
    assert_eq!(usage.login_method.as_deref(), Some("Kiro"));
    assert!((usage.primary.used_percent - 50.0).abs() < 0.001);
}

#[tokio::test]
async fn failed_cli_report_keeps_its_error_without_usable_api_limits() {
    for retry in [None, Some(limits(0.0, 0.0))] {
        let (result, api_calls, cli_calls) = resolve_with(
            vec![None, retry],
            Err(ProviderError::Parse(
                "Kiro CLI output did not include usable usage metrics".into(),
            )),
        )
        .await;

        assert_eq!((api_calls, cli_calls), (2, 1));
        assert!(matches!(result, Err(ProviderError::Parse(_))));
    }
}

#[tokio::test]
async fn sign_in_missing_cli_and_offline_failures_skip_the_api_retry() {
    for error in [
        ProviderError::AuthRequired,
        ProviderError::NotInstalled("kiro-cli not found. Install from https://kiro.dev".into()),
        // The background reachability preflight's offline result.
        ProviderError::Timeout,
    ] {
        let (result, api_calls, cli_calls) = resolve_with(vec![None], Err(error)).await;

        assert_eq!((api_calls, cli_calls), (1, 1));
        let error = result.expect_err("CLI error passes through");
        assert!(matches!(
            error,
            ProviderError::AuthRequired | ProviderError::NotInstalled(_) | ProviderError::Timeout
        ));
    }
}
