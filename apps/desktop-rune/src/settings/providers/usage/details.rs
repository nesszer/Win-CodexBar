//! Usage details under the usage rows: pace bars, the session-equivalent forecast and the on-pace
//! budget blocks with their pace charts (GPUI usage_details.rs; Tauri UsageDetailsSection.tsx).

use chrono::{DateTime, Local, Utc};
use codexbar::core::ProviderId;
use codexbar::core::pace_budget::{self, PaceBudget, PaceWindowInput};
use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{Color, El, col, row, text};
use serde_json::Value;

use super::chart;
use super::{DEFICIT, RESERVE, bar, flag, windows};
use crate::settings::SettingsWin;
use crate::settings::ui;

const WEEKLY_WINDOW_MINUTES: f64 = 10_080.0;

pub fn section(s: &SettingsWin, id: ProviderId, snap: &Value, now: DateTime<Utc>) -> Option<El> {
    if super::issue::error_text(snap).is_some() {
        return None;
    }
    let pace_allowed = snap.get("paceAuthoritative").and_then(Value::as_bool) != Some(false);
    let pace = snap.get("pace").filter(|p| {
        p.is_object() && pace_allowed && !block_active(p.get("monthlyLimitBlock"), now)
    });
    let mut fields: Vec<El> = Vec::new();
    fields.extend(pace.and_then(|p| pace_bars(s, p)));
    fields.extend(forecast_text(s, snap, pace_allowed).map(|line| {
        text(line)
            .font(TextStyle::new(12.0, 400.0))
            .color(ui::pal().text)
    }));
    if pace_allowed {
        fields.extend(budget_blocks(s, id, snap, now));
    }
    if fields.is_empty() {
        return None;
    }
    Some(ui::group(
        "provider-usage-details-group",
        Some(&s.t(K::PanelUsageDetails)),
        fields,
        None,
    ))
}

/// A block (monthlyLimitBlock) is active when its reset is missing, unparseable or still ahead.
fn block_active(block: Option<&Value>, now: DateTime<Utc>) -> bool {
    let Some(block) = block.filter(|b| b.is_object()) else {
        return false;
    };
    let reset = parse_time(block.get("resetsAt"));
    reset.is_none_or(|reset| reset > now)
}

fn parse_time(value: Option<&Value>) -> Option<DateTime<Utc>> {
    value
        .and_then(Value::as_str)
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))
}

fn budget_blocks(s: &SettingsWin, id: ProviderId, snap: &Value, now: DateTime<Utc>) -> Vec<El> {
    let provider = id.cli_name();
    windows(s, snap)
        .into_iter()
        .filter_map(|(key, label, window)| {
            let input = window_input(provider, &key, window, now)?;
            let budget = pace_budget::pace_budget_in(&input, now, &Local)?;
            let chart = pace_budget::pace_chart(&input, now).map(|c| chart::pace_chart(s, &c));
            Some(budget_block(s, &label, &budget, chart))
        })
        .collect()
}

/// Tauri weeklyBudgets: weekly-or-longer windows only, never Wayfinder's primary, and none
/// that are exhausted, informational or inside a monthly limit block.
fn window_input(
    provider: &str,
    key: &str,
    window: &Value,
    now: DateTime<Utc>,
) -> Option<PaceWindowInput> {
    if provider == "wayfinder" && key == "primary" {
        return None;
    }
    if flag(window, "isExhausted") || flag(window, "isInformational") {
        return None;
    }
    if block_active(window.get("monthlyLimitBlock"), now) {
        return None;
    }
    let minutes = window
        .get("windowMinutes")
        .and_then(Value::as_f64)
        .filter(|m| m.is_finite() && *m >= WEEKLY_WINDOW_MINUTES)?;
    Some(PaceWindowInput {
        used_percent: window.get("usedPercent").and_then(Value::as_f64)?,
        remaining_percent: window.get("remainingPercent").and_then(Value::as_f64)?,
        window_minutes: Some(minutes.round() as u32),
        resets_at: parse_time(window.get("resetsAt")),
        is_exhausted: false,
        reset_regenerates: flag(window, "resetRegenerates"),
    })
}

fn budget_block(s: &SettingsWin, label: &str, budget: &PaceBudget, chart: Option<El>) -> El {
    let pal = ui::pal();
    let title = text(format!("{label} · {}", s.t(K::PanelOnPaceBudget)))
        .font(TextStyle::new(12.0, 400.0))
        .color(pal.text_2);
    let values = row()
        .gap(12.0)
        .child(value_row(s.t(K::PanelNow), budget.now))
        .child(value_row(s.t(K::PanelOneHour), budget.next_hour))
        .child(value_row(s.t(K::PanelFiveHours), budget.next_five_hours))
        .child(value_row(s.t(K::PanelTodayBudget), budget.today));
    let mut block = col().gap(4.0).child(title).child(values);
    if let Some(chart) = chart {
        block = block.child(chart);
    }
    block
}

fn value_row(label: String, value: f64) -> El {
    let pal = ui::pal();
    col()
        .gap(4.0)
        .child(
            text(label)
                .font(TextStyle::new(12.0, 400.0))
                .color(pal.text_2),
        )
        .child(
            text(format!("{}%", format_budget(value)))
                .font(TextStyle::new(12.0, 400.0))
                .color(pal.text),
        )
}

/// Tauri formatBudget: one decimal below 10 (trailing ".0" dropped), otherwise rounded.
fn format_budget(value: f64) -> String {
    if value < 10.0 {
        let text = format!("{value:.1}");
        text.strip_suffix(".0").unwrap_or(&text).to_string()
    } else {
        ((value + 0.5).floor() as i64).to_string()
    }
}

fn pace_bars(s: &SettingsWin, pace: &Value) -> Option<El> {
    let expected = pace.get("expectedUsedPercent").and_then(Value::as_f64)?;
    let actual = pace.get("actualUsedPercent").and_then(Value::as_f64)?;
    let delta = pace
        .get("deltaPercent")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let stage = pace.get("stage").and_then(Value::as_str).unwrap_or("");
    let category = pace_category(stage);
    let pal = ui::pal();
    let headline = text(format_signed_pace(
        delta,
        s.settings.menu_bar_pace_reserve_positive,
    ))
    .font(TextStyle::new(13.0, 600.0))
    .color(category_color(category));
    Some(
        col()
            .gap(6.0)
            .child(headline)
            .child(pace_row(s.t(K::PanelExpected), expected, pal.text_2))
            .child(pace_row(
                s.t(K::PanelActual),
                actual,
                category_color(category),
            )),
    )
}

fn pace_row(label: String, percent: f64, color: Color) -> El {
    col()
        .gap(3.0)
        .child(
            text(label)
                .font(TextStyle::new(11.0, 400.0))
                .color(ui::pal().text_2),
        )
        .child(bar(percent.clamp(0.0, 100.0) as f32, None, color))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Category {
    Slow,
    Steady,
    Racing,
    Burning,
}

fn pace_category(stage: &str) -> Category {
    match stage {
        "slightly_behind" | "behind" | "far_behind" => Category::Slow,
        "slightly_ahead" | "ahead" => Category::Racing,
        "far_ahead" => Category::Burning,
        _ => Category::Steady,
    }
}

fn category_color(category: Category) -> Color {
    match category {
        Category::Racing | Category::Burning => Color::srgb(DEFICIT),
        Category::Slow => Color::srgb(RESERVE),
        Category::Steady => ui::pal().accent,
    }
}

/// Tauri formatSignedPace: "+" when the delta is on the reserve side of the setting, unsigned at zero.
fn format_signed_pace(delta: f64, reserve_positive: bool) -> String {
    let magnitude = format!("{:.1}", delta.abs());
    if magnitude.parse::<f64>() == Ok(0.0) {
        return format!("{magnitude}%");
    }
    let sign = if (delta >= 0.0) != reserve_positive {
        "+"
    } else {
        "-"
    };
    format!("{sign}{magnitude}%")
}

/// Tauri formatSessionEquivalentEstimate, with the existing SessionEquivalentEstimate sentence.
fn forecast_text(s: &SettingsWin, snap: &Value, pace_allowed: bool) -> Option<String> {
    if !pace_allowed {
        return None;
    }
    let raw = snap
        .get("sessionEquivalentForecast")?
        .get("estimatedWindowsToExhaustWeekly")?
        .as_f64()
        .filter(|v| v.is_finite())?;
    let rounded = (raw.clamp(0.0, 1e6) * 10.0 + 0.5).floor() / 10.0;
    let number = if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded:.1}")
    };
    let unit_key = if rounded > 0.0 && rounded <= 1.0 {
        K::SessionQuotaLeftSingular
    } else {
        K::SessionQuotaLeftPlural
    };
    let unit = s.t(unit_key);
    Some(s.tf(
        K::SessionEquivalentEstimate,
        &[number.as_str(), unit.as_str()],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signed_pace_sign_follows_reserve_setting() {
        assert_eq!(format_signed_pace(6.0, true), "-6.0%");
        assert_eq!(format_signed_pace(6.0, false), "+6.0%");
        assert_eq!(format_signed_pace(-6.0, true), "+6.0%");
    }

    #[test]
    fn signed_pace_is_unsigned_at_zero() {
        assert_eq!(format_signed_pace(0.04, true), "0.0%");
        assert_eq!(format_signed_pace(-0.04, false), "0.0%");
    }

    #[test]
    fn pace_stage_maps_to_category() {
        assert_eq!(pace_category("far_behind"), Category::Slow);
        assert_eq!(pace_category("slightly_ahead"), Category::Racing);
        assert_eq!(pace_category("far_ahead"), Category::Burning);
        assert_eq!(pace_category("on_track"), Category::Steady);
    }

    #[test]
    fn block_states_respect_reset_time() {
        let now = parse_time(Some(&json!("2026-12-19T12:00:00Z"))).unwrap();
        assert!(!block_active(None, now));
        assert!(block_active(
            Some(&json!({"resetsAt": "2026-12-20T00:00:00Z"})),
            now
        ));
        assert!(!block_active(
            Some(&json!({"resetsAt": "2026-12-01T00:00:00Z"})),
            now
        ));
        assert!(block_active(Some(&json!({})), now));
    }

    #[test]
    fn budget_skips_wayfinder_primary_only() {
        let now = parse_time(Some(&json!("2026-12-19T12:00:00Z"))).unwrap();
        let window = json!({"usedPercent": 40, "remainingPercent": 60, "windowMinutes": 10080});
        assert!(window_input("wayfinder", "primary", &window, now).is_none());
        assert!(window_input("wayfinder", "secondary", &window, now).is_some());
        assert!(window_input("codex", "primary", &window, now).is_some());
    }

    #[test]
    fn budget_skips_short_exhausted_informational_and_blocked() {
        let now = parse_time(Some(&json!("2026-12-19T12:00:00Z"))).unwrap();
        let base = json!({"usedPercent": 40, "remainingPercent": 60, "windowMinutes": 10080});
        let short = json!({"usedPercent": 40, "remainingPercent": 60, "windowMinutes": 300});
        let exhausted = json!({"usedPercent": 100, "remainingPercent": 0, "windowMinutes": 10080, "isExhausted": true});
        let info = json!({"usedPercent": 40, "remainingPercent": 60, "windowMinutes": 10080, "isInformational": true});
        let blocked = json!({"usedPercent": 40, "remainingPercent": 60, "windowMinutes": 10080, "monthlyLimitBlock": {"resetsAt": "2026-12-20T00:00:00Z"}});
        assert!(window_input("codex", "secondary", &base, now).is_some());
        assert!(window_input("codex", "secondary", &short, now).is_none());
        assert!(window_input("codex", "secondary", &exhausted, now).is_none());
        assert!(window_input("codex", "secondary", &info, now).is_none());
        assert!(window_input("codex", "secondary", &blocked, now).is_none());
    }

    #[test]
    fn budget_values_format_like_tauri() {
        assert_eq!(format_budget(3.0), "3");
        assert_eq!(format_budget(3.26), "3.3");
        assert_eq!(format_budget(9.96), "10");
        assert_eq!(format_budget(12.4), "12");
        assert_eq!(format_budget(12.6), "13");
    }
}
