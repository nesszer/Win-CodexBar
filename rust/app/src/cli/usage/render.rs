//! Usage output rendering: text lines, brief lines, JSON projection.
//!
//! Fetch plumbing lives in super::fetch_helpers; this module owns how a
//! fetched ProviderFetchResult becomes terminal text or JSON output.

use chrono::Utc;

use super::UsageOutput;
use crate::core::{
    CostSnapshot, ProviderDisplayDetail, ProviderFetchResult, ProviderId, ProviderInventoryItem,
    RateWindow, UsagePace, UsageSnapshot,
};
use crate::providers::instantiate_provider;
use crate::spend_contract::CostProvenance;
use crate::status::ProviderStatus as StatusInfo;

pub fn render_text_error(provider_id: ProviderId, error_msg: &str, use_color: bool) -> String {
    let header = if use_color {
        format!("\x1b[1m{}\x1b[0m", provider_id.display_name())
    } else {
        provider_id.display_name().to_string()
    };
    format!("{}  Error: {}", header, error_msg)
}

/// `pace_work_days` is `Settings::weekly_progress_work_days`; it only changes
/// pace on 10080-minute windows (upstream `CLIRenderer.computePace`).
pub fn render_json_result(
    provider_id: ProviderId,
    result: ProviderFetchResult,
    status: Option<&StatusInfo>,
    pace_work_days: Option<u8>,
) -> serde_json::Value {
    let pace = usage_pace_json(provider_id, &result.usage, pace_work_days);
    let mut json_result = serde_json::json!({
        "provider": provider_id.cli_name(),
        "source": result.source_label,
        "usage": result.usage,
        "cost": result.cost,
    });
    if let Some(pace) = pace {
        json_result["pace"] = pace;
    }

    if !result.inventory.is_empty() {
        json_result["inventory"] = serde_json::Value::Array(
            result
                .inventory
                .iter()
                .map(|item| {
                    serde_json::json!({
                        "id": &item.id,
                        "title": &item.title,
                        "availableCount": item.available_count,
                        "nextExpiresAt": item.next_expires_at.map(|date| date.to_rfc3339()),
                    })
                })
                .collect(),
        );
    }

    if !result.display_details().is_empty() {
        json_result["details"] = serde_json::Value::Array(
            result
                .display_details()
                .iter()
                .map(|detail| {
                    let mut row = serde_json::json!({
                        "id": detail.id(),
                        "title": detail.title(),
                        "value": detail.value(),
                        "secondaryValue": detail.secondary_value(),
                        "sectionTitle": detail.section_title(),
                        "progress": detail.progress().map(|progress| {
                            serde_json::json!({
                                "used": progress.used(),
                                "total": progress.total(),
                            })
                        }),
                    });
                    if let Some(chart) = detail.chart() {
                        row["chart"] = serde_json::json!({
                            "points": chart
                                .points()
                                .iter()
                                .map(|point| serde_json::json!({
                                    "label": point.label(),
                                    "value": point.value(),
                                }))
                                .collect::<Vec<_>>(),
                        });
                    }
                    row
                })
                .collect(),
        );
    }

    if let Some(s) = status {
        json_result["status"] = status_json(s);
    }

    json_result
}

/// The optional `pace` object shared by `usage --json` rows and `serve`
/// `/usage` rows. `None` when neither lane yields a pace.
pub(in crate::cli) fn usage_pace_json(
    provider_id: ProviderId,
    usage: &UsageSnapshot,
    pace_work_days: Option<u8>,
) -> Option<serde_json::Value> {
    let primary_pace = lane_pace(provider_id, &usage.primary, pace_work_days, || {
        usage
            .primary
            .window_minutes
            .is_some_and(|m| m == crate::core::SESSION_WINDOW_MINUTES)
            .then(|| {
                UsagePace::weekly(
                    &usage.primary,
                    None,
                    crate::core::SESSION_WINDOW_MINUTES,
                    pace_work_days,
                )
            })
            .flatten()
    })
    .map(pace_json);
    let secondary_pace = usage
        .secondary
        .as_ref()
        .and_then(|w| {
            lane_pace(provider_id, w, pace_work_days, || {
                UsagePace::weekly(w, None, w.window_minutes.unwrap_or(10080), pace_work_days)
            })
        })
        .map(pace_json);

    (primary_pace.is_some() || secondary_pace.is_some()).then(|| {
        serde_json::json!({
            "primary": primary_pace,
            "secondary": secondary_pace,
        })
    })
}

/// `{level, description}` status object shared by every usage JSON row.
pub(super) fn status_json(status: &StatusInfo) -> serde_json::Value {
    serde_json::json!({
        "level": status.indicator.cli_level(),
        "description": status.summary(),
    })
}

/// Serialize a [`UsagePace`] into a compact JSON object for the `--json` output.
fn pace_json(pace: UsagePace) -> serde_json::Value {
    serde_json::json!({
        "stage": format!("{:?}", pace.stage).to_lowercase(),
        "deltaPercent": pace.delta_percent,
        "expectedUsedPercent": pace.expected_used_percent,
        "willLastToReset": pace.will_last_to_reset,
    })
}

pub(super) fn print_usage_output(output: UsageOutput) -> anyhow::Result<()> {
    match output {
        UsageOutput::Text(sections) => {
            println!("{}", sections.join("\n\n"));
        }
        UsageOutput::Json { results, pretty } => {
            crate::cli::print_json(&results, pretty)?;
        }
        UsageOutput::Toon(results) => {
            println!(
                "{}",
                crate::cli::toon::encode(&serde_json::Value::Array(results))
            );
        }
    }

    Ok(())
}

/// Check if stdout is a terminal
pub(super) fn is_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdout().is_terminal()
}

/// Pace of one card lane. Providers that opt into reset-window pace score the
/// lane against their resolved reset window (upstream `CLIRenderer.computePace`);
/// every other window keeps the lane's own rule, `fallback`.
fn lane_pace(
    provider: ProviderId,
    window: &RateWindow,
    pace_work_days: Option<u8>,
    fallback: impl FnOnce() -> Option<UsagePace>,
) -> Option<UsagePace> {
    lane_pace_at(provider, window, Utc::now(), pace_work_days, fallback)
}

/// Upstream `CLIRenderer.paceMinimumExpectedPercent`: reset-window pace is
/// hidden until at least 3% of the window is expected to be used.
const RESET_WINDOW_MINIMUM_EXPECTED_PERCENT: f64 = 3.0;

/// `lane_pace` at a fixed clock.
pub(super) fn lane_pace_at(
    provider: ProviderId,
    window: &RateWindow,
    now: chrono::DateTime<Utc>,
    pace_work_days: Option<u8>,
    fallback: impl FnOnce() -> Option<UsagePace>,
) -> Option<UsagePace> {
    let capability = provider.pace_capability();
    if capability.supports_reset_window_pace(window, now) {
        capability
            .reset_window_pace(window, now, pace_work_days)
            .filter(|pace| pace.expected_used_percent >= RESET_WINDOW_MINIMUM_EXPECTED_PERCENT)
    } else {
        fallback()
    }
}

/// Render usage as text with optional status. `pace_work_days` is
/// `Settings::weekly_progress_work_days` (weekly pace only).
pub fn render_text_with_status(
    provider: ProviderId,
    result: &ProviderFetchResult,
    status: Option<&StatusInfo>,
    use_color: bool,
    pace_work_days: Option<u8>,
) -> String {
    let mut lines = Vec::new();
    let metadata = instantiate_provider(provider).metadata().clone();

    lines.push(render_usage_header(provider, result, status, use_color));
    append_status_line(&mut lines, status);
    append_account_lines(&mut lines, &result.usage);
    append_usage_window_lines(
        &mut lines,
        provider,
        &result.usage,
        &metadata,
        use_color,
        pace_work_days,
    );
    append_inventory_lines(&mut lines, &result.inventory);
    append_display_detail_lines(&mut lines, result.display_details());
    append_cost_line(&mut lines, result.cost.as_ref());

    lines.join("\n")
}

fn render_usage_header(
    provider: ProviderId,
    result: &ProviderFetchResult,
    status: Option<&StatusInfo>,
    use_color: bool,
) -> String {
    let status_indicator = render_status_indicator(status, use_color);
    if use_color {
        format!(
            "\x1b[1m{}\x1b[0m ({}){}",
            provider.display_name(),
            result.source_label,
            status_indicator
        )
    } else {
        format!(
            "{} ({}){}",
            provider.display_name(),
            result.source_label,
            status_indicator
        )
    }
}

pub fn render_status_indicator(status: Option<&StatusInfo>, use_color: bool) -> String {
    let Some(status) = status else {
        return String::new();
    };

    let (symbol, color) = match status.indicator.cli_level() {
        "operational" => ("●", "\x1b[32m"), // Green
        "degraded" => ("◐", "\x1b[33m"),    // Yellow
        "major" => ("○", "\x1b[31m"),       // Red
        _ => ("?", "\x1b[90m"),             // Gray
    };

    if use_color {
        format!(" {}{}\x1b[0m", color, symbol)
    } else {
        format!(" {}", symbol)
    }
}

pub fn append_status_line(lines: &mut Vec<String>, status: Option<&StatusInfo>) {
    if let Some(s) = status
        && !matches!(s.indicator.cli_level(), "operational" | "unknown")
    {
        lines.push(format!("  Status: {}", s.summary()));
    }
}

fn append_account_lines(lines: &mut Vec<String>, usage: &UsageSnapshot) {
    if let Some(ref email) = usage.account_email {
        lines.push(format!("  Account: {}", email));
    }
    if let Some(ref method) = usage.login_method {
        lines.push(format!("  Plan:    {}", method));
    }
}

fn append_usage_window_lines(
    lines: &mut Vec<String>,
    provider: ProviderId,
    usage: &UsageSnapshot,
    metadata: &crate::core::ProviderMetadata,
    use_color: bool,
    pace_work_days: Option<u8>,
) {
    let primary_label = usage
        .primary_label
        .as_deref()
        .unwrap_or(metadata.session_label);
    append_window_line(lines, primary_label, &usage.primary, use_color);
    // Pace for primary windows whose provider published a common cadence.
    let pace_minutes = usage.primary.window_minutes.filter(|minutes| {
        *minutes == crate::core::SESSION_WINDOW_MINUTES
            || *minutes >= crate::core::WEEKLY_WINDOW_MINUTES
    });
    let primary_pace = lane_pace(provider, &usage.primary, pace_work_days, || {
        pace_minutes
            .and_then(|minutes| UsagePace::weekly(&usage.primary, None, minutes, pace_work_days))
    });
    if let Some(pace) = primary_pace {
        lines.push(format!(
            "  Pace:    {} {}",
            pace.stage.emoji(),
            pace.format_status()
        ));
    }
    append_secondary_window_line(
        lines,
        provider,
        usage.secondary.as_ref(),
        usage
            .secondary_label
            .as_deref()
            .unwrap_or(metadata.weekly_label),
        use_color,
        pace_work_days,
    );
    append_model_specific_line(lines, usage.model_specific.as_ref(), use_color);
    // F5 (upstream 0.48.0): monthly (30-day) lane. Label by duration cadence.
    if let Some(tertiary) = usage.tertiary.as_ref() {
        let cadence =
            crate::core::RateWindowCadence::from_minutes(tertiary.window_minutes.unwrap_or(0));
        let label = match cadence {
            crate::core::RateWindowCadence::Monthly => "Monthly",
            _ => "Tertiary",
        };
        append_window_line(lines, label, tertiary, use_color);
    }
    for extra in &usage.extra_rate_windows {
        if extra.usage_known {
            append_window_line(lines, &extra.title, &extra.window, use_color);
        }
    }
}

fn append_inventory_lines(lines: &mut Vec<String>, inventory: &[ProviderInventoryItem]) {
    if inventory.is_empty() {
        return;
    }
    let now = Utc::now();
    for item in inventory {
        lines.push(format!(
            "  {}: {} available",
            item.title, item.available_count
        ));
        if let Some(expires_at) = item.next_expires_at {
            lines.push(format!(
                "    Next expires in {}",
                crate::core::format_countdown_until(expires_at, now)
            ));
        }
    }
}

fn append_display_detail_lines(lines: &mut Vec<String>, details: &[ProviderDisplayDetail]) {
    let mut current_section: Option<&str> = None;
    for detail in details {
        if detail.section_title() != current_section {
            current_section = detail.section_title();
            if let Some(section) = current_section {
                lines.push(format!("  {section}:"));
            }
        }
        let secondary = detail
            .secondary_value()
            .map(|value| format!(" ({value})"))
            .unwrap_or_default();
        let progress = detail
            .progress()
            .map(|value| format!(" [{:.2}/{:.2}]", value.used(), value.total()))
            .unwrap_or_default();
        lines.push(format!(
            "  {}: {}{}{}",
            detail.title(),
            detail.value(),
            secondary,
            progress
        ));
        if let Some(chart) = detail.chart() {
            for point in chart.points() {
                let unit = if point.value() == 1 {
                    "request"
                } else {
                    "requests"
                };
                lines.push(format!("  {}: {} {}", point.label(), point.value(), unit));
            }
        }
    }
}

fn append_window_line(lines: &mut Vec<String>, label: &str, window: &RateWindow, use_color: bool) {
    if window.is_informational {
        let description = window.reset_description.as_deref().unwrap_or("unavailable");
        lines.push(format!("  {:<8} {}", format!("{}:", label), description));
        return;
    }

    let bar = render_progress_bar(window.used_percent, 20, use_color);
    let countdown = window.format_countdown();
    let reset_suffix = match (window.description_is_detail, countdown.as_deref()) {
        (false, Some(countdown)) => format!(" (resets in {countdown})"),
        _ => String::new(),
    };
    lines.push(format!(
        "  {:<8} {} {} used{}",
        format!("{}:", label),
        bar,
        format_percent(window.used_percent),
        reset_suffix,
    ));

    if window.description_is_detail {
        // The description is a detail line (for example spend amounts), so
        // the reset stays on its own line and only exists with a real date.
        if let Some(countdown) = countdown {
            lines.push(format!("    resets in {countdown}"));
        }
        if let Some(detail) = window
            .reset_description
            .as_deref()
            .map(str::trim)
            .filter(|detail| !detail.is_empty())
        {
            lines.push(format!("    {detail}"));
        }
    }
}

fn append_secondary_window_line(
    lines: &mut Vec<String>,
    provider: ProviderId,
    secondary: Option<&RateWindow>,
    label: &str,
    use_color: bool,
    pace_work_days: Option<u8>,
) {
    if let Some(secondary) = secondary {
        append_window_line(lines, label, secondary, use_color);
        let window_minutes = secondary.window_minutes.unwrap_or(10080);
        let pace = lane_pace(provider, secondary, pace_work_days, || {
            UsagePace::weekly(secondary, None, window_minutes, pace_work_days)
        });
        if let Some(pace) = pace {
            lines.push(format!(
                "  Pace:    {} {}",
                pace.stage.emoji(),
                pace.format_status()
            ));
        }
    }
}

fn append_model_specific_line(
    lines: &mut Vec<String>,
    model_specific: Option<&RateWindow>,
    use_color: bool,
) {
    if let Some(opus) = model_specific {
        let opus_bar = render_progress_bar(opus.used_percent, 20, use_color);
        lines.push(format!(
            "  Opus:    {} {} used",
            opus_bar,
            format_percent(opus.used_percent)
        ));
    }
}

pub fn render_brief_text(provider: ProviderId, result: &ProviderFetchResult) -> String {
    let metadata = instantiate_provider(provider).metadata().clone();
    let usage = &result.usage;
    let primary_label = usage
        .primary_label
        .as_deref()
        .unwrap_or(metadata.session_label);
    let mut parts = Vec::new();
    let reset = if usage.primary.is_informational {
        // A detail line (for example a spend amount) is a value; any other
        // informational text is a status, so it keeps the unavailable fallback.
        let value = usage
            .primary
            .reset_description
            .as_deref()
            .filter(|_| usage.primary.description_is_detail)
            .filter(|text| !text.trim().is_empty())
            .unwrap_or("unavailable");
        parts.push(format!("{primary_label} {value}"));
        usage.secondary.as_ref().unwrap_or(&usage.primary)
    } else {
        parts.push(format!(
            "{} {}",
            primary_label,
            format_percent(usage.primary.used_percent)
        ));
        &usage.primary
    }
    .format_countdown()
    .unwrap_or_else(|| "n/a".to_string());
    if let Some(secondary) = &usage.secondary {
        parts.push(format!(
            "{} {}",
            usage
                .secondary_label
                .as_deref()
                .unwrap_or(metadata.weekly_label),
            format_percent(secondary.used_percent)
        ));
    }
    parts.push(format!("resets {reset}"));
    if let Some(plan) = &usage.login_method {
        parts.push(plan.clone());
    }
    format!("{}: {}", provider.display_name(), parts.join(", "))
}

pub fn format_percent(percent: f64) -> String {
    if !percent.is_finite() {
        "0%".to_string()
    } else if percent > 0.0 && percent < 1.0 {
        "<1%".to_string()
    } else {
        format!("{:.0}%", percent.clamp(0.0, 100.0))
    }
}

fn append_cost_line(lines: &mut Vec<String>, cost: Option<&CostSnapshot>) {
    let Some(cost) = cost else {
        return;
    };
    // Mirrors upstream CLIRenderer's per-provider descriptor switch: a provider
    // that reports its amount elsewhere (Claude Platform's balance line) turns
    // off the generic Cost line.
    if cost.hides_cli_cost_line {
        return;
    }

    // Provider-supplied Activity history is a completed reporting window,
    // rather than the ordinary current-cost meter. Providers mark such
    // snapshots `always_visible`; keep their source period, known zero, token
    // total and cost provenance visible in text output without adding a second
    // generic cost line or recomputing totals from the daily points. The daily
    // points remain available in the JSON cost payload.
    if cost.limit.is_none() && cost.always_visible {
        lines.push(format_history_line(cost));
        return;
    }

    if let Some(limit) = cost.format_limit() {
        lines.push(format!(
            "  Cost:    {} / {} ({})",
            cost.format_used(),
            limit,
            cost.period
        ));
    } else {
        lines.push(format!(
            "  Cost:    {} ({})",
            cost.format_used(),
            cost.period
        ));
    }
}

/// One provider-history line: `<period>: <spend> (<provenance>) · <tokens> tokens`.
///
/// Mirrors upstream `CLIRenderer.liveHistoryLine` (0.61.0). The spend and token
/// totals are the provider's own; nothing is summed from daily points.
fn format_history_line(cost: &CostSnapshot) -> String {
    let spend = cost.format_used();
    let spend = match cost.provenance {
        Some(CostProvenance::VendorMetered) => format!("{spend} (reported)"),
        Some(CostProvenance::ListPriceEstimate) => format!("{spend} (estimated)"),
        Some(CostProvenance::Mixed) => format!("{spend} (includes estimates)"),
        Some(CostProvenance::Unknown) | None => spend,
    };
    let mut values = vec![spend];
    if let Some(tokens) = cost.history_tokens {
        let unit = if tokens == 1 { "token" } else { "tokens" };
        values.push(format!(
            "{} {unit}",
            crate::providers::format::token_count(tokens)
        ));
    }
    format!("  {}: {}", cost.period, values.join(" · "))
}

/// Render usage as text (backwards compatible version)
#[cfg(test)]
pub(super) fn render_text(
    provider: ProviderId,
    result: &ProviderFetchResult,
    use_color: bool,
) -> String {
    render_text_with_status(provider, result, None, use_color, None)
}

/// Render a text-based progress bar
fn render_progress_bar(percent: f64, width: usize, use_color: bool) -> String {
    let percent = if percent.is_finite() {
        percent.clamp(0.0, 100.0)
    } else {
        0.0
    };
    // percent is clamped to 0..=100, so the rounded product cannot exceed width.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "percent clamped to 0..=100, so the product cannot exceed width"
    )]
    let filled = ((percent / 100.0) * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);

    let bar = format!("[{}{}]", "█".repeat(filled), "░".repeat(empty));

    if use_color {
        let color = if percent >= 90.0 {
            "\x1b[31m" // Red
        } else if percent >= 70.0 {
            "\x1b[33m" // Yellow
        } else {
            "\x1b[32m" // Green
        };
        format!("{}{}\x1b[0m", color, bar)
    } else {
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_detail_chart_points_render_in_text_and_json() {
        let result = ProviderFetchResult::new(UsageSnapshot::new(RateWindow::new(10.0)), "api")
            .with_display_detail(
                ProviderDisplayDetail::new("daily", "Daily requests (UTC)", "2")
                    .and_then(|row| row.with_section_title("Daily requests (UTC)"))
                    .and_then(|row| row.with_chart([("2026-12-20", 3), ("2026-12-21", 1)])),
            );
        let mut lines = Vec::new();
        append_display_detail_lines(&mut lines, result.display_details());
        let text = lines.join("\n");
        assert!(text.contains("2026-12-20: 3 requests"), "{text}");
        assert!(text.contains("2026-12-21: 1 request"), "{text}");
        assert!(!text.contains("1 requests"), "{text}");

        let json = render_json_result(ProviderId::Ollama, result, None, None);
        assert_eq!(
            json["details"][0]["chart"]["points"][0]["label"],
            "2026-12-20"
        );
        assert_eq!(json["details"][0]["chart"]["points"][0]["value"], 3);
        assert_eq!(json["details"][0]["chart"]["points"][1]["value"], 1);
    }

    #[test]
    fn trustedrouter_unlimited_key_prints_spend_not_a_limit() {
        let metadata = ProviderId::TrustedRouter.metadata();
        let usage = UsageSnapshot::new(
            RateWindow::informational("$3.25 spent".to_string()).hidden_on_card(),
        )
        .with_primary_label("Spend");
        let mut lines = Vec::new();
        append_usage_window_lines(
            &mut lines,
            ProviderId::TrustedRouter,
            &usage,
            metadata,
            false,
            None,
        );
        assert_eq!(lines, vec!["  Spend:   $3.25 spent".to_string()]);
    }

    #[test]
    fn trustedrouter_limited_key_prints_spend_against_limit_without_reset() {
        let metadata = ProviderId::TrustedRouter.metadata();
        let usage = UsageSnapshot::new(
            RateWindow::with_details(34.0, None, None, Some("$3.40 / $10.00".to_string()))
                .with_description_as_detail(),
        );
        let mut lines = Vec::new();
        append_usage_window_lines(
            &mut lines,
            ProviderId::TrustedRouter,
            &usage,
            metadata,
            false,
            None,
        );
        let joined = lines.join("\n");
        assert!(joined.contains("$3.40 / $10.00"), "{joined}");
        assert!(!joined.to_lowercase().contains("reset"), "{joined}");
    }

    #[test]
    fn trustedrouter_unlimited_key_brief_prints_spend() {
        let usage = UsageSnapshot::new(
            RateWindow::informational("$3.25 spent".to_string())
                .hidden_on_card()
                .with_description_as_detail(),
        )
        .with_primary_label("Spend");
        let result = ProviderFetchResult::new(usage, "api");
        let line = render_brief_text(ProviderId::TrustedRouter, &result);
        assert!(line.contains("Spend $3.25 spent"), "{line}");
        assert!(!line.contains("unavailable"), "{line}");
    }

    #[test]
    fn informational_status_text_keeps_unavailable_in_brief() {
        let usage = UsageSnapshot::new(RateWindow::informational("No quota reported".to_string()))
            .with_primary_label("Session");
        let result = ProviderFetchResult::new(usage, "api");
        let line = render_brief_text(ProviderId::TrustedRouter, &result);
        assert!(line.contains("Session unavailable"), "{line}");
        assert!(!line.contains("No quota reported"), "{line}");
    }
}
