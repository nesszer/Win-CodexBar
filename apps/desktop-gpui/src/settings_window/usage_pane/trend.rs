//! Trend (apps/desktop-tauri/src/surfaces/settings/tabs/UsageSpendTrendPanel.tsx
//! and lib/spendTrendModel.ts). Daily and hourly stacked bars, an hourly day
//! stepper, source isolation and a click-to-pin inspector. The arithmetic
//! lives in `trend/model.rs`; this file lays it out.
//! Stubbed: hover tooltips (a click pins the bar instead), the native day and
//! bucket <select> menus (prev/next and the inspected label instead).

use super::*;
use crate::KeyboardFocus;
use codexbar::spend_trend::{SpendTrend, SpendTrendSource};
use gpui::{ElementId, FocusHandle, Role, Stateful, Toggled, relative};
use std::cell::OnceCell;

mod model;

use model::{
    Bucket, Drill, EmptyState, Range, Section, Slot, TrendModel, Unit, bucket_at,
    build_daily_trend_model, build_hourly_trend_model, daily_ticks, day_key, drill_target,
    empty_state, focused_hourly_day, hour_text, hourly_days, hourly_ticks, hourly_time_zone_text,
    resolve_isolated_source, slot_at, slot_interval, source_label, toggle_isolated_source,
    trend_window,
};

const CHART_H: f32 = 160.0;
const ACCENT_HEX: u32 = 0x0a84ff;

/// Trend UI state, kept in `SpendState.trend`. The state belongs to one
/// report window; a different window clears the per-window fields.
#[derive(Default)]
pub(crate) struct TrendState {
    /// false = daily section, true = hourly section.
    pub hourly: bool,
    /// Hour-section day shown; None means the newest day with hours.
    pub focused_day: Option<String>,
    /// Source isolated from the legend; None shows every source.
    pub isolated: Option<String>,
    /// Daily zoom interval as (start, end) day ordinals.
    pub focused_interval: Option<(i64, i64)>,
    /// Bucket key pinned by a click; None inspects the peak bucket.
    pub pinned_key: Option<i64>,
    window: Option<(String, String)>,
    /// Keyboard focus for the bar chart; kept across window changes.
    focus: OnceCell<FocusHandle>,
}

impl TrendState {
    fn sync(&mut self, window: &(String, String)) {
        if self.window.as_ref() != Some(window) {
            *self = TrendState {
                hourly: self.hourly,
                window: Some(window.clone()),
                focus: std::mem::take(&mut self.focus),
                ..Default::default()
            };
        }
    }
}

/// What a bar click or the details button opens.
#[derive(Clone)]
enum Zoom {
    Interval(i64, i64),
    Day(String),
}

fn zoom_of(drill: Option<Drill>) -> Option<Zoom> {
    drill.map(|d| match d {
        Drill::Interval(r) => Zoom::Interval(r.start, r.end),
        Drill::Day(day) => Zoom::Day(day),
    })
}

fn apply_zoom(state: &mut TrendState, zoom: Zoom) {
    match zoom {
        Zoom::Interval(start, end) => {
            state.focused_interval = Some((start, end));
            state.focused_day = None;
        }
        Zoom::Day(day) => {
            state.hourly = true;
            state.focused_day = Some(day);
            state.focused_interval = None;
        }
    }
    state.pinned_key = None;
}

fn date_text(day: &str) -> String {
    match chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") {
        Ok(date) => date.format("%b %-d").to_string(),
        Err(_) => day.to_string(),
    }
}

fn month_text(day: &str) -> String {
    match chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") {
        Ok(date) => date.format("%b %y").to_string(),
        Err(_) => day.to_string(),
    }
}

fn range_text(range: &Range) -> String {
    format!(
        "{} \u{2013} {}",
        date_text(&day_key(range.start)),
        date_text(&day_key(range.end - 1))
    )
}

fn cost_text(value: f64) -> String {
    format!("${:.2}", value)
}

fn axis_cost_text(value: f64) -> String {
    if value >= 10.0 {
        format!("${:.0}", value)
    } else {
        cost_text(value)
    }
}

fn axis_date_text(slot: &Slot, unit: Unit) -> String {
    let day = day_key(slot.key);
    if unit == Unit::Month {
        month_text(&day)
    } else {
        date_text(&day)
    }
}

fn bucket_text(tm: &TrendModel, bucket: &Bucket) -> String {
    match tm.section {
        Section::Hourly => {
            let day = tm.day.as_deref().map(date_text).unwrap_or_default();
            let hour = slot_at(tm, bucket.key).map(hour_text).unwrap_or_default();
            format!("{day} \u{b7} {hour}")
        }
        Section::Daily => match tm.unit {
            Unit::Week | Unit::Month => slot_interval(tm, bucket.key)
                .map(|r| range_text(&r))
                .unwrap_or_else(|| date_text(&day_key(bucket.key))),
            _ => date_text(&day_key(bucket.key)),
        },
    }
}

/// Base colour per provider (tokens-and-forms.css); unknown providers use the accent.
fn provider_rgb(provider_id: &str) -> Option<u32> {
    Some(match provider_id.trim().to_ascii_lowercase().as_str() {
        "claude" => 0xcc7c5e,
        "codex" => 0x49a3b0,
        "gemini" => 0xab87ea,
        "cursor" => 0xf54e00,
        "copilot" => 0xa855f7,
        "jetbrains" | "jetbrains ai" => 0xff3399,
        "antigravity" => 0x60ba7e,
        "augment" => 0x1aa049,
        "amp" => 0xf34e3f,
        "factory" | "droid" => 0xff6b35,
        "kimi" | "minimax" => 0xfe603c,
        "kimik2" | "kimi k2" => 0x4c00ff,
        "kiro" => 0x9046ff,
        "opencode" => 0x3b82f6,
        "vertexai" => 0x4285f4,
        "zai" => 0xe85a6a,
        "alibaba" => 0xff6a00,
        "nanogpt" => 0x687fa1,
        "mistral" => 0xff5229,
        "codebuff" => 0x00ff95,
        "deepseek" => 0x4d6bfe,
        _ => return None,
    })
}

/// Same-provider siblings are ordered by id; each later one shifts the hue
/// by 61.2 degrees (chartPalette.ts uses an oklch shift, this is an hsl approximation).
fn source_color(sources: &[SpendTrendSource], id: &str) -> Hsla {
    let Some(source) = sources.iter().find(|s| s.id == id) else {
        return rgb(ACCENT_HEX).into();
    };
    let base = provider_rgb(&source.provider_id).unwrap_or(ACCENT_HEX);
    let mut siblings: Vec<&SpendTrendSource> = sources
        .iter()
        .filter(|s| s.provider_id.eq_ignore_ascii_case(&source.provider_id))
        .collect();
    siblings.sort_by(|a, b| a.id.cmp(&b.id));
    let index = siblings.iter().position(|s| s.id == id).unwrap_or(0);
    let mut color: Hsla = rgb(base).into();
    if index > 0 {
        color.h = (color.h + index as f32 * 61.2 / 360.0).rem_euclid(1.0);
    }
    color
}

fn trend_button(id: impl Into<ElementId>, label: SharedString, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .focus_ring(crate::theme::current().accent)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(white(0.06))
        .text_size(px(12.0))
        .text_color(rgb(crate::theme::current().text))
        .when(!enabled, |d| d.opacity(0.4))
        .child(label)
}

impl SettingsView {
    pub(crate) fn trend_panel(&self, contract: &Value, cx: &mut Context<Self>) -> Div {
        let _ = contract;
        // The trend lives in the visible summary (hidden sources already dropped
        // from rows and contract, not from the trend).
        let Some(mut trend) = self
            .visible()
            .and_then(|s| s.get("trend").cloned())
            .and_then(|v| serde_json::from_value::<SpendTrend>(v).ok())
        else {
            return div();
        };
        self.hide_trend_sources(&mut trend);
        if trend.sources.is_empty() {
            return div();
        }

        let window = (trend.start_day.clone(), trend.end_day.clone());
        let st = &self.spend.trend;
        let fresh = st.window.as_ref() == Some(&window);
        let hourly = st.hourly;
        let focused_day = if fresh { st.focused_day.clone() } else { None };
        let isolated = if fresh { st.isolated.clone() } else { None };
        let focused_interval = if fresh { st.focused_interval } else { None };
        let pinned_key = if fresh { st.pinned_key } else { None };

        let source_id = resolve_isolated_source(isolated.as_deref(), &trend.sources);
        let sid = source_id.as_deref();
        let days = hourly_days(&trend);
        let day = focused_hourly_day(&days, None, focused_day.as_deref());
        let report = trend_window(&trend);
        let focus = focused_interval
            .map(|(start, end)| Range { start, end })
            .filter(|r| {
                report
                    .as_ref()
                    .is_some_and(|w| w.start <= r.start && r.end <= w.end)
            });
        let zoomed = focus.is_some();
        let tm = if hourly {
            day.as_deref()
                .and_then(|d| build_hourly_trend_model(&trend, d, sid))
        } else {
            build_daily_trend_model(&trend, focus, sid)
        };

        let mut panel = div()
            .mt(px(16.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(Self::caption(self.t(if hourly {
                K::UsageSpendHourlyEstimatedSpend
            } else {
                K::UsageSpendDailySpend
            })))
            .child(self.trend_toggle(&window, hourly, cx));
        if hourly {
            panel = panel.child(self.trend_day_nav(&window, &days, day.as_deref(), cx));
            if let Some(zone) = tm.as_ref().and_then(hourly_time_zone_text) {
                panel = panel.child(Self::caption(format!(
                    "{}: {}",
                    self.t(K::UsageSpendTrendTimeZone),
                    zone
                )));
            }
        }

        let Some(tm) = tm else {
            return panel
                .child(Self::caption(self.t(K::UsageSpendTrendNoData)))
                .child(self.trend_legend(&trend, &window, isolated.as_deref(), cx));
        };

        // Scope line: the daily range and grouping, or the hourly summary.
        if hourly {
            let buckets = tm.buckets.iter().filter(|b| b.total > 0.0).count();
            let buckets = buckets.to_string();
            let services = trend.sources.len().to_string();
            panel = panel.child(Self::caption(SharedString::from(format_locale(
                self.lang(),
                K::UsageSpendTrendHourlySummary,
                &[buckets.as_str(), services.as_str()],
            ))));
        } else {
            let scope_group = match tm.unit {
                Unit::Month => K::UsageSpendTrendGroupMonthly,
                Unit::Week => K::UsageSpendTrendGroupWeekly,
                _ => K::UsageSpendTrendGroupDaily,
            };
            let scope = range_text(&tm.scope);
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(Self::caption(format!(
                        "{} \u{b7} {}",
                        scope,
                        self.t(scope_group)
                    )))
                    .when(zoomed, |d| {
                        d.child(
                            trend_button(
                                ("trend-overview", 0usize),
                                self.t(K::UsageSpendTrendOverview),
                                true,
                            )
                            .on_press(cx.listener({
                                let window = window.clone();
                                move |this, _, _, cx| {
                                    this.trend_update(&window, cx, |s| s.focused_interval = None)
                                }
                            })),
                        )
                    }),
            );
            panel = panel.child(Self::caption(self.t(K::UsageSpendTrendExploreHint)));
        }

        // Summary totals.
        let recorded = if hourly {
            K::UsageSpendTrendRecordedHourly
        } else {
            K::UsageSpendTrendRecorded
        };
        let total = tm
            .total
            .map(cost_text)
            .unwrap_or_else(|| "\u{2013}".to_string());
        let mut summary = div()
            .flex()
            .flex_wrap()
            .gap(px(16.0))
            .child(Self::caption(format!("{}: {}", self.t(recorded), total)));
        let peak = tm.peak.and_then(|i| tm.buckets.get(i));
        if let Some(peak) = peak {
            summary = summary.child(Self::caption(format!(
                "{}: {} \u{b7} {}",
                self.t(K::UsageSpendTrendHighest),
                bucket_text(&tm, peak),
                cost_text(peak.total)
            )));
        }
        panel = panel.child(summary);

        if tm.peak.is_none() {
            let text = match empty_state(&trend, &tm, sid) {
                EmptyState::NoUsage => K::UsageSpendTrendNoUsage,
                EmptyState::Unavailable => K::UsageSpendTrendUnavailable,
            };
            panel = panel.child(Self::caption(self.t(text)));
        } else {
            panel = panel.child(self.trend_chart(&tm, &trend, &days, pinned_key, &window, cx));
            panel = panel.child(self.trend_inspector(&tm, &trend, &days, pinned_key, &window, cx));
        }

        panel.child(self.trend_legend(&trend, &window, isolated.as_deref(), cx))
    }

    fn hide_trend_sources(&self, trend: &mut SpendTrend) {
        let hidden = &self.settings.spend_dashboard_hidden_source_ids;
        let is_hidden = |s: &SpendTrendSource| {
            hidden
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&s.id) || h.eq_ignore_ascii_case(&s.provider_id))
        };
        let gone: Vec<String> = trend
            .sources
            .iter()
            .filter(|s| is_hidden(s))
            .map(|s| s.id.clone())
            .collect();
        if gone.is_empty() {
            return;
        }
        trend.sources.retain(|s| !gone.contains(&s.id));
        trend.daily.retain(|p| !gone.contains(&p.source_id));
        trend.hourly.retain(|p| !gone.contains(&p.source_id));
    }

    fn trend_update(
        &mut self,
        window: &(String, String),
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut TrendState),
    ) {
        self.spend.trend.sync(window);
        change(&mut self.spend.trend);
        cx.notify();
    }

    fn trend_toggle(&self, window: &(String, String), hourly: bool, cx: &mut Context<Self>) -> Div {
        let mut picker = div()
            .h(px(30.0))
            .p(px(2.0))
            .gap(px(2.0))
            .flex()
            .bg(white(0.03))
            .border_1()
            .border_color(white(0.06))
            .rounded(px(8.0));
        for (index, (label, is_hourly)) in [
            (K::UsageSpendTrendDaily, false),
            (K::UsageSpendTrendHourly, true),
        ]
        .into_iter()
        .enumerate()
        {
            let active = hourly == is_hourly;
            let label = self.t(label);
            let w = window.clone();
            picker = picker.child(
                div()
                    .id(("trend-section", index))
                    .focus_ring(crate::theme::current().accent)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_size(px(13.0))
                    .text_color(if active {
                        rgb(crate::theme::current().text).into()
                    } else {
                        caption_color()
                    })
                    .when(active, |d| d.bg(white(0.06)))
                    .when(!active, |d| {
                        d.hover(|s| s.text_color(rgb(crate::theme::current().text)))
                    })
                    .on_press(cx.listener(move |this, _, _, cx| {
                        this.trend_update(&w, cx, move |s| s.hourly = is_hourly)
                    }))
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .child(label),
            );
        }
        picker
    }

    fn trend_day_nav(
        &self,
        window: &(String, String),
        days: &[String],
        day: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let index = day.and_then(|d| days.iter().position(|x| x == d));
        let prev = index.filter(|i| *i > 0).map(|i| days[i - 1].clone());
        let next = index
            .filter(|i| i + 1 < days.len())
            .map(|i| days[i + 1].clone());
        let label = day.map(date_text).unwrap_or_default();
        let w_prev = window.clone();
        let w_next = window.clone();
        let prev_enabled = prev.is_some();
        let next_enabled = next.is_some();
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                trend_button(
                    ("trend-prev", 0usize),
                    self.t(K::UsageSpendTrendPreviousDay),
                    prev_enabled,
                )
                .when_some(prev, |d, target| {
                    d.on_press(cx.listener(move |this, _, _, cx| {
                        let target = target.clone();
                        this.trend_update(&w_prev, cx, move |s| s.focused_day = Some(target))
                    }))
                }),
            )
            .child(Self::caption(label))
            .child(
                trend_button(
                    ("trend-next", 0usize),
                    self.t(K::UsageSpendTrendNextDay),
                    next_enabled,
                )
                .when_some(next, |d, target| {
                    d.on_press(cx.listener(move |this, _, _, cx| {
                        let target = target.clone();
                        this.trend_update(&w_next, cx, move |s| s.focused_day = Some(target))
                    }))
                }),
            )
    }

    fn trend_legend(
        &self,
        trend: &SpendTrend,
        window: &(String, String),
        isolated: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = div().mt(px(8.0)).flex().flex_wrap().gap(px(6.0));
        for (index, source) in trend.sources.iter().enumerate() {
            let selected = isolated == Some(source.id.as_str());
            let dimmed = isolated.is_some() && !selected;
            let id = source.id.clone();
            let w = window.clone();
            list = list.child(
                div()
                    .id(("trend-source", index))
                    .focus_ring(crate::theme::current().accent)
                    .role(Role::CheckBox)
                    .aria_label(source_label(source, &trend.sources))
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .h(px(24.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(white(0.06))
                    .when(selected, |d| d.bg(white(0.06)))
                    .when(dimmed, |d| d.opacity(0.45))
                    .on_press(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.trend_update(&w, cx, move |s| {
                            s.isolated = toggle_isolated_source(s.isolated.as_deref(), &id)
                        })
                    }))
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(source_color(&trend.sources, &source.id)),
                    )
                    .child(Self::caption(source_label(source, &trend.sources))),
            );
        }
        list
    }

    fn trend_chart(
        &self,
        tm: &TrendModel,
        trend: &SpendTrend,
        days: &[String],
        pinned_key: Option<i64>,
        window: &(String, String),
        cx: &mut Context<Self>,
    ) -> Div {
        let inspected_key = self.inspected_bucket(tm, pinned_key).map(|b| b.key);
        let focus = self
            .spend
            .trend
            .focus
            .get_or_init(|| cx.focus_handle().tab_stop(true))
            .clone();
        let bucket_keys: Vec<i64> = tm.buckets.iter().map(|b| b.key).collect();
        let zooms: Vec<_> = tm
            .buckets
            .iter()
            .map(|b| zoom_of(drill_target(tm, b.key, days)))
            .collect();
        let bars_window = window.clone();
        let key_zooms = zooms.clone();
        let mut bars = div()
            .id("trend-bars")
            .track_focus(&focus)
            .focus_ring(crate::theme::current().accent)
            .role(Role::Group)
            .aria_label(self.t(if self.spend.trend.hourly {
                K::UsageSpendHourlyEstimatedSpend
            } else {
                K::UsageSpendDailySpend
            }))
            .relative()
            .h(px(CHART_H))
            .w_full()
            .flex()
            .items_end()
            .gap(px(2.0))
            .on_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, _, cx| {
                let keys = &ev.keystroke;
                if keys.modifiers.control || keys.modifiers.alt || keys.modifiers.platform {
                    return;
                }
                let Some(last) = bucket_keys.len().checked_sub(1) else {
                    return;
                };
                let key = keys.key.as_str();
                let activate = matches!(key, "enter" | "space" | " ");
                let current = this
                    .spend
                    .trend
                    .pinned_key
                    .and_then(|k| bucket_keys.iter().position(|&b| b == k));
                // With nothing pinned, the first arrow press pins the last bucket.
                let target = match key {
                    "left" => current.map_or(last, |i| i.saturating_sub(1)),
                    "right" => current.map_or(last, |i| (i + 1).min(last)),
                    "home" => 0,
                    "end" => last,
                    _ if activate => current.unwrap_or(last),
                    _ => return,
                };
                let target_key = bucket_keys[target];
                if activate {
                    let zoom = key_zooms[target].clone();
                    this.trend_update(&bars_window, cx, move |s| match zoom {
                        Some(z) => apply_zoom(s, z),
                        None => s.pinned_key = Some(target_key),
                    });
                } else {
                    this.trend_update(&bars_window, cx, move |s| s.pinned_key = Some(target_key));
                }
            }));
        for (index, bucket) in tm.buckets.iter().enumerate() {
            let key = bucket.key;
            let zoom = zooms[index].clone();
            let w = window.clone();
            let mut column = div()
                .id(("trend-bar", index))
                .role(Role::Button)
                .aria_label(format!(
                    "{} {}",
                    bucket_text(tm, bucket),
                    cost_text(bucket.total)
                ))
                .relative()
                .flex_1()
                .h_full()
                .when(inspected_key == Some(key), |d| d.bg(white(0.05)))
                .on_press(cx.listener(move |this, _, _, cx| {
                    let zoom = zoom.clone();
                    this.trend_update(&w, cx, move |s| match zoom {
                        Some(z) => apply_zoom(s, z),
                        None => s.pinned_key = Some(key),
                    })
                }));
            for segment in &bucket.segments {
                let bottom = (segment.start / tm.y_max) as f32 * CHART_H;
                let height = ((segment.end - segment.start) / tm.y_max) as f32 * CHART_H;
                column = column.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(bottom))
                        .h(px(height))
                        .bg(source_color(&trend.sources, &segment.source_id)),
                );
            }
            bars = bars.child(column);
        }

        let unit = tm.unit;
        let ticks = match tm.section {
            Section::Hourly => hourly_ticks(tm),
            Section::Daily => daily_ticks(tm, move |slot: &Slot| axis_date_text(slot, unit)),
        };
        let mut axis = div().relative().h(px(16.0)).w_full();
        for tick in ticks {
            axis = axis.child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(tick.position as f32))
                    .text_size(px(10.0))
                    .text_color(caption_color())
                    .child(SharedString::from(tick.label)),
            );
        }

        div()
            .mt(px(8.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(Self::caption(axis_cost_text(tm.y_max)))
            .child(bars)
            .child(axis)
    }

    fn trend_inspector(
        &self,
        tm: &TrendModel,
        trend: &SpendTrend,
        days: &[String],
        pinned_key: Option<i64>,
        window: &(String, String),
        cx: &mut Context<Self>,
    ) -> Div {
        let mut inspector = div().mt(px(8.0)).flex().flex_col().gap(px(6.0));
        let Some(bucket) = self.inspected_bucket(tm, pinned_key) else {
            return inspector.child(Self::caption(self.t(K::UsageSpendTrendNoData)));
        };
        let details = zoom_of(drill_target(tm, bucket.key, days));
        let details_label = match details {
            Some(Zoom::Day(_)) => K::UsageSpendTrendHourly,
            _ => K::UsageSpendTrendShowDetails,
        };
        inspector = inspector
            .child(Self::caption(bucket_text(tm, bucket)))
            .child(Self::caption(cost_text(bucket.total)));
        if details.is_some() {
            let w = window.clone();
            inspector = inspector.child(
                trend_button(("trend-details", 0usize), self.t(details_label), true).on_press(
                    cx.listener(move |this, _, _, cx| {
                        let details = details.clone();
                        this.trend_update(&w, cx, move |s| {
                            if let Some(z) = details {
                                apply_zoom(s, z)
                            }
                        })
                    }),
                ),
            );
        }
        for segment in &bucket.segments {
            let name = trend
                .sources
                .iter()
                .find(|s| s.id == segment.source_id)
                .map(|s| source_label(s, &trend.sources))
                .unwrap_or_else(|| segment.source_id.clone());
            inspector = inspector.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(source_color(&trend.sources, &segment.source_id)),
                    )
                    .child(Self::caption(name))
                    .child(Self::caption(cost_text(segment.cost))),
            );
        }
        inspector
    }

    /// The pinned bucket when it exists in this model, else the peak.
    fn inspected_bucket<'a>(
        &self,
        tm: &'a TrendModel,
        pinned_key: Option<i64>,
    ) -> Option<&'a Bucket> {
        pinned_key
            .and_then(|k| bucket_at(tm, k))
            .or_else(|| tm.peak.and_then(|i| tm.buckets.get(i)))
    }
}
