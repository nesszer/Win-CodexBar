//! Tauri: surfaces/settings/providers/sections/UsageDetailsSection.tsx (277 lines).
//! Ported: the section frame, the empty state, the on-pace budget blocks (weeklyBudgets: same windows and
//! gates as Tauri, values from codexbar's pace_budget_in), the pace chart under each budget block (PaceDetailsChart,
//! in pace_chart.rs), the session forecast (shown only when the seed has it) and the pace bars (primary window).
//! The quota burndown chart is in burndown.rs. DeepSeek pricing is in deepseek.rs.
//! GPUI has no provider-level pace, so the bars use the primary window's pace (model.rs `Lane::Primary`).

use super::usage::fill;
use super::*;
use crate::model::{Lane, Pace, Provider, RateWindow, provider_detail, session_estimate};
use chrono::{DateTime, Local, Utc};
use codexbar::core::pace_budget::{
    PaceBudget, PaceChart, PaceWindowInput, pace_budget_in, pace_chart,
};
use gpui::relative;

/// A label over a value.
fn value_row(label: SharedString, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text_2))
                .child(label),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text))
                .child(SharedString::from(value)),
        )
}

/// The primary window's pace, when Tauri shows the pace bars: the provider's pace is authoritative and the
/// window is not blocked by a monthly limit (UsageDetailsSection gates `paceAllowed` and `isMonthlyLimitBlockActive`).
fn visible_pace(entry: Option<&Provider>, now: DateTime<Utc>) -> Option<&Pace> {
    let entry = entry.filter(|p| p.pace_authoritative)?;
    let (_, window, _) = entry
        .windows
        .iter()
        .find(|(_, _, lane)| *lane == Lane::Primary)?;
    if window_blocked(window.block, now) {
        return None;
    }
    window.pace.as_ref()
}

/// `block` is RateWindow.block: None when not blocked, Some(None) blocked with no reset, Some(Some(t)) blocked until t.
fn window_blocked(block: Option<Option<DateTime<Utc>>>, now: DateTime<Utc>) -> bool {
    block.is_some_and(|reset| reset.is_none_or(|r| r > now))
}

/// Tauri `WEEKLY_WINDOW_MINUTES`: only windows at least this long get a budget.
const WEEKLY_WINDOW_MINUTES: f64 = 10_080.0;

/// Tauri `weeklyBudgets` and `paces`: the on-pace budget of each long window, in Tauri's order (primary,
/// secondary, model-specific, tertiary, extras), with the pace chart for that window when codexbar has one. Empty
/// unless the provider's pace is authoritative. The chart shows only where the budget block shows (Tauri renders
/// `chart && <PaceDetailsChart>` under the budget values).
fn budget_rows(
    id: &str,
    entry: Option<&Provider>,
    now: DateTime<Utc>,
) -> Vec<(String, PaceBudget, Option<PaceChart>)> {
    let Some(entry) = entry.filter(|p| p.pace_authoritative) else {
        return Vec::new();
    };
    entry
        .windows
        .iter()
        .filter_map(|(label, window, lane)| {
            let input = window_input(id, *lane, window, now)?;
            let budget = pace_budget_in(&input, now, &Local)?;
            Some((label.clone(), budget, pace_chart(&input, now)))
        })
        .collect()
}

/// One window's Tauri `weeklyBudgets` gate and budget; None when the window gets no budget row.
#[cfg(test)]
fn budget_for(id: &str, lane: Lane, window: &RateWindow, now: DateTime<Utc>) -> Option<PaceBudget> {
    let input = window_input(id, lane, window, now)?;
    pace_budget_in(&input, now, &Local)
}

/// The Tauri `weeklyBudgets` gate: the pace input for a window that gets a budget, None for the rest.
/// Skips the wayfinder primary, exhausted, informational, blocked and short windows.
fn window_input(
    id: &str,
    lane: Lane,
    window: &RateWindow,
    now: DateTime<Utc>,
) -> Option<PaceWindowInput> {
    if id == "wayfinder" && lane == Lane::Primary {
        return None;
    }
    if window.exhausted || window.informational || window_blocked(window.block, now) {
        return None;
    }
    let minutes = window
        .minutes
        .filter(|m| m.is_finite() && *m >= WEEKLY_WINDOW_MINUTES)?;
    Some(PaceWindowInput {
        used_percent: window.used,
        remaining_percent: window.remaining,
        window_minutes: Some(minutes.round() as u32),
        resets_at: window.resets_at,
        is_exhausted: window.exhausted,
        reset_regenerates: window.regenerates,
    })
}

/// Tauri `formatBudget`: one decimal below 10 (trailing ".0" dropped), whole numbers otherwise.
fn format_budget(value: f64) -> String {
    if value < 10.0 {
        let s = format!("{value:.1}");
        s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
    } else {
        format!("{:.0}", value.round())
    }
}

/// Tauri paceCategory.ts: the stage picks the colour family.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PaceCategory {
    Slow,
    Steady,
    Racing,
    Burning,
}

fn pace_category(stage: &str) -> PaceCategory {
    match stage {
        "slightly_behind" | "behind" | "far_behind" => PaceCategory::Slow,
        "slightly_ahead" | "ahead" => PaceCategory::Racing,
        "far_ahead" => PaceCategory::Burning,
        _ => PaceCategory::Steady,
    }
}

fn category_color(category: PaceCategory) -> u32 {
    let t = crate::theme::current();
    match category {
        PaceCategory::Racing | PaceCategory::Burning => t.deficit,
        PaceCategory::Slow => t.reserve,
        PaceCategory::Steady => t.accent,
    }
}

/// Tauri paceSign.ts formatSignedPace: "+" when the delta is on the deficit side, unsigned at zero.
fn format_signed_pace(delta: f64, reserve_positive: bool) -> String {
    let magnitude = format!("{:.1}", delta.abs());
    if magnitude.parse::<f64>().unwrap_or(0.0) == 0.0 {
        return format!("{magnitude}%");
    }
    let sign = if (delta >= 0.0) != reserve_positive {
        "+"
    } else {
        "-"
    };
    format!("{sign}{magnitude}%")
}

/// Bar fill as a 0..=1 fraction. The caller skips NaN values before calling.
fn bar_fraction(percent: f64) -> f32 {
    (percent.clamp(0.0, 100.0) / 100.0) as f32
}

fn pace_row(label: SharedString, percent: f64, fill_color: u32) -> Div {
    let t = crate::theme::current();
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(t.text_2))
                .child(label),
        )
        .child(
            div()
                .relative()
                .h(px(6.0))
                .w_full()
                .rounded(px(3.0))
                .bg(rgb(t.track))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(relative(bar_fraction(percent)))
                        .rounded(px(3.0))
                        .bg(rgb(fill_color)),
                ),
        )
}

impl SettingsView {
    /// Tauri PaceBars: the signed delta, then the expected and actual bars.
    fn pace_bars(&self, pace: &Pace) -> Option<Div> {
        if pace.expected.is_nan() || pace.actual.is_nan() {
            return None;
        }
        let category = pace_category(&pace.stage);
        let color = category_color(category);
        let delta = format_signed_pace(pace.delta, self.settings.menu_bar_pace_reserve_positive);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(color))
                        .child(SharedString::from(delta)),
                )
                .child(pace_row(
                    self.t(K::PanelExpected),
                    pace.expected,
                    crate::theme::current().text_2,
                ))
                .child(pace_row(self.t(K::PanelActual), pace.actual, color)),
        )
    }
}

impl SettingsView {
    /// One budget block: the window's title, then Now, 1 hour, 5 hours and today's budget.
    fn budget_block(&self, label: &str, budget: &PaceBudget, chart: Option<&PaceChart>) -> Div {
        let title = format!("{label} · {}", self.t(K::PanelOnPaceBudget));
        let mut col = div().flex().flex_col().gap(px(4.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text_2))
                .child(SharedString::from(title)),
        );
        for (name, value) in [
            (K::PanelNow, budget.now),
            (K::PanelOneHour, budget.next_hour),
            (K::PanelFiveHours, budget.next_five_hours),
            (K::PanelTodayBudget, budget.today),
        ] {
            col = col.child(value_row(
                self.t(name),
                format!("{}%", format_budget(value)),
            ));
        }
        if let Some(chart) = chart {
            col = col.child(self.prov_pace_chart(chart));
        }
        col
    }

    pub(crate) fn prov_usage_details(&self, id: ProviderId, _cx: &mut Context<Self>) -> Div {
        let cli = id.cli_name();
        let entry = self.providers.providers.iter().find(|p| p.id == cli);
        let has_data = entry.is_some_and(|p| p.error.as_deref().is_none_or(str::is_empty));
        if !has_data {
            return div().hidden();
        }

        let now = Utc::now();
        let detail = provider_detail(cli);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (label, budget, chart) in budget_rows(cli, entry, now) {
            rows.push(
                self.budget_block(&label, &budget, chart.as_ref())
                    .into_any_element(),
            );
        }
        if let Some((text, singular)) = detail
            .as_ref()
            .and_then(|d| d.session_forecast)
            .and_then(session_estimate)
        {
            let unit = if singular {
                self.t(K::SessionQuotaLeftSingular)
            } else {
                self.t(K::SessionQuotaLeftPlural)
            };
            let value = fill(
                &self.t(K::SessionEquivalentEstimate),
                &[text, unit.to_string()],
            );
            rows.push(value_row(self.t(K::SessionForecast), value).into_any_element());
        }
        if let Some(bars) = visible_pace(entry, now).and_then(|pace| self.pace_bars(pace)) {
            rows.push(bars.into_any_element());
        }

        SettingsView::group(Some(self.t(K::PanelUsageDetails)), rows, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn signed_pace_sign_follows_reserve_setting() {
        assert_eq!(format_signed_pace(5.0, false), "+5.0%");
        assert_eq!(format_signed_pace(-5.0, false), "-5.0%");
        assert_eq!(format_signed_pace(5.0, true), "-5.0%");
        assert_eq!(format_signed_pace(-5.0, true), "+5.0%");
    }

    #[test]
    fn signed_pace_is_unsigned_at_zero() {
        assert_eq!(format_signed_pace(0.04, false), "0.0%");
        assert_eq!(format_signed_pace(-0.04, true), "0.0%");
    }

    #[test]
    fn pace_stage_maps_to_category() {
        assert_eq!(pace_category("far_behind"), PaceCategory::Slow);
        assert_eq!(pace_category("on_track"), PaceCategory::Steady);
        assert_eq!(pace_category("slightly_ahead"), PaceCategory::Racing);
        assert_eq!(pace_category("far_ahead"), PaceCategory::Burning);
        assert_eq!(pace_category("onPace"), PaceCategory::Steady);
    }

    #[test]
    fn bar_fraction_clamps_to_unit_range() {
        assert_eq!(bar_fraction(-3.0), 0.0);
        assert_eq!(bar_fraction(250.0), 1.0);
        assert!((bar_fraction(42.0) - 0.42).abs() < 1e-6);
    }

    #[test]
    fn block_states_respect_reset_time() {
        let now = Utc.with_ymd_and_hms(2026, 12, 18, 12, 0, 0).unwrap();
        assert!(!window_blocked(None, now));
        assert!(window_blocked(Some(None), now));
        assert!(window_blocked(
            Some(Some(now + chrono::Duration::hours(1))),
            now
        ));
        assert!(!window_blocked(
            Some(Some(now - chrono::Duration::hours(1))),
            now
        ));
    }

    fn weekly_window(minutes: Option<f64>) -> RateWindow {
        RateWindow {
            used: 40.0,
            remaining: 60.0,
            minutes,
            reset: None,
            resets_at: Some(Utc.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap()),
            regenerates: false,
            hidden: false,
            informational: false,
            exhausted: false,
            extra_id: None,
            pace: None,
            description_is_detail: false,
            usage_known: true,
            daily_target: None,
            block: None,
        }
    }

    #[test]
    fn budget_skips_wayfinder_primary_only() {
        let now = Utc.with_ymd_and_hms(2026, 12, 18, 12, 0, 0).unwrap();
        let w = weekly_window(Some(10_080.0));
        assert!(budget_for("wayfinder", Lane::Primary, &w, now).is_none());
        assert!(budget_for("wayfinder", Lane::Secondary, &w, now).is_some());
        assert!(budget_for("codex", Lane::Primary, &w, now).is_some());
    }

    #[test]
    fn budget_skips_short_exhausted_informational_and_blocked() {
        let now = Utc.with_ymd_and_hms(2026, 12, 18, 12, 0, 0).unwrap();
        assert!(budget_for("codex", Lane::Primary, &weekly_window(Some(300.0)), now).is_none());
        assert!(budget_for("codex", Lane::Primary, &weekly_window(None), now).is_none());
        let mut w = weekly_window(Some(10_080.0));
        w.exhausted = true;
        assert!(budget_for("codex", Lane::Primary, &w, now).is_none());
        let mut w = weekly_window(Some(10_080.0));
        w.informational = true;
        assert!(budget_for("codex", Lane::Primary, &w, now).is_none());
        let mut w = weekly_window(Some(10_080.0));
        w.block = Some(None);
        assert!(budget_for("codex", Lane::Primary, &w, now).is_none());
    }

    #[test]
    fn budget_rows_empty_when_pace_not_authoritative() {
        let now = Utc.with_ymd_and_hms(2026, 12, 18, 12, 0, 0).unwrap();
        let provider = Provider {
            hidden_windows: Vec::new(),
            id: "codex".into(),
            name: "Codex".into(),
            plan: None,
            email: None,
            updated_at: None,
            error: None,
            pace_authoritative: false,
            windows: vec![(
                "Weekly".into(),
                weekly_window(Some(10_080.0)),
                Lane::Secondary,
            )],
            source_label: String::new(),
            cost: None,
            error_state: Default::default(),
            token_account_id: None,
            organization: None,
            account_identity: None,
            balance_text: None,
            balance_label: None,
            has_successful_claude_cli_quota: false,
            retained: false,
            display_details: Vec::new(),
        };
        assert!(budget_rows("codex", Some(&provider), now).is_empty());
    }

    #[test]
    fn budget_values_format_like_tauri() {
        assert_eq!(format_budget(0.0), "0");
        assert_eq!(format_budget(4.5), "4.5");
        assert_eq!(format_budget(9.0), "9");
        assert_eq!(format_budget(12.4), "12");
        assert_eq!(format_budget(12.6), "13");
    }
}
