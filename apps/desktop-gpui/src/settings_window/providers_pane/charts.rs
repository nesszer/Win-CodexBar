//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/charts/ (ChartsSection.tsx,
//! CostHistoryChart, TokensHistoryChart, UsageBreakdownChart, CreditsHistoryChart) and
//! components/QuotaWindowHistory.tsx. Data comes from the same functions the Tauri command uses
//! (commands/chart.rs: build_chart_snapshot and load_openai_dashboard_chart_data).
//! Ported: tabs (tokens, cost, credits, usage), 30-day cost and token bars drawn as divs, credits as a line,
//! the 14-day service usage breakdown, the incomplete-request note and quota-window history.
//! Deviations: the incomplete count is a 30-day total; the usage
//! breakdown has no per-value text.
//! Data is loaded once per provider on the background executor and cached for the session; the
//! cache is not invalidated. Dashboard data is used only when the cached OpenAI account email
//! matches this provider's email.
//! OpenAI API usage chart (openaiapi, groq) lives in api_usage_chart.rs, fed from ProviderDetail.open_ai_api_usage.
//! Bar grow-in: ported (600 ms ease-out cubic, 20 ms stagger per bar, capped at 30 bars; see
//! bar_grow_progress). Reduced motion: ported. When Windows client-area animations are off
//! (SPI_GETCLIENTAREAANIMATION), bars draw at full height with no grow-in, as Tauri does under prefers-reduced-motion.
use super::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{Animation, AnimationExt};

use codexbar::core::{OpenAIDashboardCacheStore, RateWindow as CoreRateWindow};
use codexbar::providers::chart::build_chart_snapshot;

use crate::model::{Lane, Provider};
use gpui::{hsla, relative};

const CHART_DAYS: usize = 30;
const USAGE_DAYS: usize = 14;
const USAGE_LEGEND: usize = 8;
const CHART_H: f32 = 120.0;
const WEEK_MINUTES: u32 = 7 * 24 * 60;
const CREDITS_RGB: u32 = 0x49a3b0;
const SERVICE_CLI_RGB: u32 = 0x428cf5;
const SERVICE_REVIEW_RGB: u32 = 0xf0872e;
const SERVICE_API_RGB: u32 = 0x75bf5c;
const SERVICE_SLOTS: [u32; 5] = [0xcc73eb, 0x42c7db, 0xf0bc42, 0xeb5757, 0x9c9c9c];

#[derive(Clone)]
struct QuotaRow {
    range: String,
    tokens: String,
    cost: String,
}

#[derive(Clone, Default)]
struct DashboardData {
    credits: Vec<(String, f64)>,
    usage: Vec<(String, Vec<(String, f64)>)>,
}

#[derive(Clone)]
struct ChartData {
    cost: Vec<(String, Option<f64>)>,
    tokens: Vec<(String, u64)>,
    tokens_incomplete: bool,
    /// Incomplete requests summed over the last CHART_DAYS days.
    incomplete: u32,
    quota: Vec<QuotaRow>,
    dashboard: Option<DashboardData>,
}

thread_local! {
    // Main-thread state: loaded scan results, in-flight loads, and the selected tab per provider.
    static CHART_CACHE: RefCell<HashMap<&'static str, ChartData>> = RefCell::new(HashMap::new());
    static CHART_INFLIGHT: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
    static CHART_TAB: RefCell<HashMap<&'static str, &'static str>> = RefCell::new(HashMap::new());
}

/// Starts one background load for `key` unless it is cached or already running.
fn charts_ensure_loaded(
    key: &'static str,
    email: Option<String>,
    live: Option<CoreRateWindow>,
    cx: &mut Context<SettingsView>,
) {
    if CHART_CACHE.with(|c| c.borrow().contains_key(key)) {
        return;
    }
    if !CHART_INFLIGHT.with(|f| f.borrow_mut().insert(key)) {
        return;
    }
    let task = cx
        .background_executor()
        .spawn(async move { load_chart_data(key, email, live) });
    cx.spawn(async move |this, cx| {
        let data = task.await;
        CHART_INFLIGHT.with(|f| f.borrow_mut().remove(key));
        CHART_CACHE.with(|c| c.borrow_mut().insert(key, data));
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

/// Runs on the background executor: the same snapshot the Tauri command builds, trimmed to the
/// last CHART_DAYS days, plus the OpenAI dashboard cache for codex and openai.
fn load_chart_data(
    key: &'static str,
    email: Option<String>,
    live: Option<CoreRateWindow>,
) -> ChartData {
    let Some(snapshot) = build_chart_snapshot(key, email.as_deref(), live.as_ref(), None) else {
        return ChartData {
            cost: Vec::new(),
            tokens: Vec::new(),
            tokens_incomplete: false,
            incomplete: 0,
            quota: Vec::new(),
            dashboard: None,
        };
    };
    let quota: Vec<QuotaRow> = snapshot
        .quota_window_history
        .as_ref()
        .map(|history| {
            history
                .windows
                .iter()
                .map(|w| QuotaRow {
                    range: format!(
                        "{} – {}",
                        w.start.format("%Y-%m-%d %H:%M"),
                        w.end.format("%Y-%m-%d %H:%M")
                    ),
                    tokens: format_tokens(
                        w.total_tokens,
                        w.tokens_are_complete,
                        w.boundaries_are_estimated,
                    ),
                    cost: format_cost(
                        w.total_cost_usd,
                        w.cost_is_complete,
                        w.boundaries_are_estimated,
                    ),
                })
                .collect()
        })
        .unwrap_or_default();
    let incomplete: u32 = last_n(snapshot.daily_incomplete, CHART_DAYS)
        .iter()
        .map(|(_, n)| *n)
        .sum();
    let dashboard = match email.as_deref() {
        Some(email) if matches!(key, "codex" | "openai") => load_dashboard(email),
        _ => None,
    };
    ChartData {
        cost: last_n(snapshot.daily_cost, CHART_DAYS),
        tokens: last_n(snapshot.daily_tokens, CHART_DAYS),
        tokens_incomplete: snapshot.tokens_incomplete,
        incomplete,
        quota,
        dashboard,
    }
}

/// OpenAI dashboard credits and service usage. Used only when the cached account is this
/// provider's account (the same match as Tauri's load_openai_dashboard_chart_data).
fn load_dashboard(email: &str) -> Option<DashboardData> {
    let cache = OpenAIDashboardCacheStore::load()?;
    if !cache.account_email.eq_ignore_ascii_case(email) {
        return None;
    }
    let days = if cache.snapshot.daily_breakdown.is_empty() {
        &cache.snapshot.usage_breakdown
    } else {
        &cache.snapshot.daily_breakdown
    };
    let credits: Vec<(String, f64)> = days
        .iter()
        .map(|d| (d.day.clone(), d.total_credits_used))
        .collect();
    let usage: Vec<(String, Vec<(String, f64)>)> = days
        .iter()
        .map(|d| {
            let mut services: Vec<(String, f64)> = d
                .services
                .iter()
                .map(|s| (s.service.clone(), s.credits_used))
                .collect();
            services.sort_by(|a, b| a.0.cmp(&b.0));
            (d.day.clone(), services)
        })
        .collect();
    Some(DashboardData {
        credits: last_n(credits, CHART_DAYS),
        usage: last_n(usage, USAGE_DAYS),
    })
}

/// The live window for quota history: the secondary lane, else a primary window of a week or more.
fn live_window_for(provider: &Provider) -> Option<CoreRateWindow> {
    let secondary = provider
        .windows
        .iter()
        .find(|(_, _, lane)| matches!(lane, Lane::Secondary));
    let weekly_primary = provider.windows.iter().find(|(_, w, lane)| {
        matches!(lane, Lane::Primary) && w.minutes.is_some_and(|m| m >= WEEK_MINUTES as f64)
    });
    secondary.or(weekly_primary).map(|(_, w, _)| {
        CoreRateWindow::with_details(
            w.used,
            w.minutes.map(|m| m as u32),
            w.resets_at,
            w.reset.clone(),
        )
    })
}

/// Bar colour per provider. TODO: check the colour for providers not listed here against Tauri.
fn chart_rgb(key: &str) -> u32 {
    match key {
        "claude" => 0xcc7c5e,
        "codex" => 0x49a3b0,
        _ => 0x0a84ff,
    }
}

/// Service colour, same rules as chartPalette.ts serviceColorVar.
fn service_colour(service: &str, index: usize) -> u32 {
    let lower = service.to_lowercase();
    if lower == "cli" {
        SERVICE_CLI_RGB
    } else if lower.contains("github") && lower.contains("review") {
        SERVICE_REVIEW_RGB
    } else if lower.contains("api") {
        SERVICE_API_RGB
    } else {
        SERVICE_SLOTS[index % SERVICE_SLOTS.len()]
    }
}

fn chart_note(text: impl Into<SharedString>) -> Div {
    div()
        .py(px(10.0))
        .text_size(px(12.0))
        .text_color(rgb(crate::theme::current().text_2))
        .child(text.into())
}

/// Thousands separators (Intl.NumberFormat in Tauri).
fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// "~" marks a value that is not complete or whose window boundaries are estimated.
fn approx_prefix(complete: bool, estimated: bool) -> &'static str {
    if complete && !estimated { "" } else { "~" }
}

fn format_tokens(total: Option<u64>, complete: bool, estimated: bool) -> String {
    match total {
        None => "—".to_string(),
        Some(v) => format!("{}{}", approx_prefix(complete, estimated), group_digits(v)),
    }
}

fn format_cost(total: Option<f64>, complete: bool, estimated: bool) -> String {
    match total {
        None => "—".to_string(),
        Some(v) => format!("{}${v:.2}", approx_prefix(complete, estimated)),
    }
}

/// Keeps the last `n` rows, in order.
fn last_n<T>(mut rows: Vec<T>, n: usize) -> Vec<T> {
    if rows.len() > n {
        rows.split_off(rows.len() - n)
    } else {
        rows
    }
}

/// Tauri useChartAnimation.ts: each bar grows over this many ms after its stagger delay.
const BAR_GROW_MS: f32 = 600.0;
/// Tauri useChartAnimation.ts: delay between neighbouring bars.
const BAR_STAGGER_MS: f32 = 20.0;
/// Tauri useChartAnimation.ts: bars past this index start with the same delay as this one.
const BAR_STAGGER_MAX: usize = 30;

fn bar_grow_delay_ms(index: usize) -> f32 {
    index.min(BAR_STAGGER_MAX) as f32 * BAR_STAGGER_MS
}

/// Growth progress of bar `index` at `delta` (0..1 over the whole animation), with ease-out cubic.
fn bar_grow_progress(delta: f32, index: usize) -> f32 {
    let delay = bar_grow_delay_ms(index);
    let total = delay + BAR_GROW_MS;
    let elapsed = delta.clamp(0.0, 1.0) * total;
    let t = ((elapsed - delay) / BAR_GROW_MS).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Windows "Show animations in Windows" (SPI_GETCLIENTAREAANIMATION). Off skips the grow-in.
/// A failed query keeps the animation.
#[cfg(windows)]
fn client_area_animation_enabled() -> bool {
    use std::ffi::c_void;
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    use windows::core::BOOL;
    let mut enabled = BOOL(1);
    let queried = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut enabled as *mut BOOL as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    match queried {
        Ok(()) => enabled.as_bool(),
        Err(_) => true,
    }
}

#[cfg(not(windows))]
fn client_area_animation_enabled() -> bool {
    true
}
/// One column per value, scaled so the largest value is CHART_H tall, with a range and summary footer.
fn charts_bars(values: &[f64], colour: u32, first: &str, last: &str, summary: String) -> Div {
    let max = values.iter().cloned().fold(0.0_f64, f64::max);
    let mut bars = div()
        .relative()
        .h(px(CHART_H))
        .w_full()
        .flex()
        .items_end()
        .gap(px(2.0));
    let animate = client_area_animation_enabled();
    for (index, value) in values.iter().enumerate() {
        let height = if max > 0.0 {
            (*value / max) as f32 * CHART_H
        } else {
            0.0
        };
        let bar = div().w_full().h(px(height)).bg(Hsla::from(rgb(colour)));
        let grow = if animate {
            let total_ms = (bar_grow_delay_ms(index) + BAR_GROW_MS) as u64;
            bar.with_animation(
                ("charts-bar-grow", index),
                Animation::new(Duration::from_millis(total_ms)),
                move |el, delta| el.h(px(height * bar_grow_progress(delta, index))),
            )
            .into_any_element()
        } else {
            bar.into_any_element()
        };
        bars = bars.child(
            div()
                .id(("charts-bar", index))
                .flex_1()
                .h_full()
                .flex()
                .items_end()
                .child(grow),
        );
    }
    let range = SharedString::from(format!("{first} – {last}"));
    div().flex().flex_col().gap(px(6.0)).child(bars).child(
        div()
            .flex()
            .justify_between()
            .text_size(px(11.0))
            .text_color(rgb(crate::theme::current().text_2))
            .child(range)
            .child(SharedString::from(summary)),
    )
}

/// Credits as one line through each day's value, scaled to the largest value, drawn on a canvas.
fn charts_credits_line(values: &[f64], first: &str, last: &str, summary: String) -> Div {
    let max = values.iter().cloned().fold(0.0_f64, f64::max);
    let points: Vec<f64> = values.to_vec();
    let line = gpui::canvas(
        move |bounds, _window, _cx| {
            let count = points.len();
            if count == 0 {
                return None;
            }
            let mut builder = gpui::PathBuilder::stroke(px(2.0));
            for (index, value) in points.iter().enumerate() {
                let x_frac = if count > 1 {
                    index as f32 / (count - 1) as f32
                } else {
                    0.5
                };
                let y_frac = if max > 0.0 {
                    (*value / max) as f32
                } else {
                    0.0
                };
                let x = bounds.origin.x + bounds.size.width * x_frac;
                let y = bounds.origin.y + bounds.size.height * (1.0 - y_frac);
                let point = gpui::point(x, y);
                if index == 0 {
                    builder.move_to(point);
                } else {
                    builder.line_to(point);
                }
            }
            builder.build().ok()
        },
        |_bounds, path, window, _cx| {
            if let Some(path) = path {
                window.paint_path(path, Hsla::from(rgb(CREDITS_RGB)));
            }
        },
    )
    .w_full()
    .h(px(CHART_H));
    let range = SharedString::from(format!("{first} – {last}"));
    div().flex().flex_col().gap(px(6.0)).child(line).child(
        div()
            .flex()
            .justify_between()
            .text_size(px(11.0))
            .text_color(rgb(crate::theme::current().text_2))
            .child(range)
            .child(SharedString::from(summary)),
    )
}

fn charts_credits_body(dash: &DashboardData) -> Div {
    let values: Vec<f64> = dash.credits.iter().map(|(_, v)| *v).collect();
    let total: f64 = values.iter().sum();
    let first = dash.credits.first().map(|r| r.0.as_str()).unwrap_or("");
    let last = dash.credits.last().map(|r| r.0.as_str()).unwrap_or("");
    charts_credits_line(&values, first, last, format!("{total:.1}"))
}

/// Stacked bar per day (last USAGE_DAYS days), scaled to the largest day, plus a legend of the
/// first USAGE_LEGEND services.
fn charts_usage_body(dash: &DashboardData) -> Div {
    let mut ordered: Vec<String> = Vec::new();
    for (_, services) in &dash.usage {
        for (name, _) in services {
            if !ordered.contains(name) {
                ordered.push(name.clone());
            }
        }
    }
    let colour_of = |name: &str| -> u32 {
        let index = ordered.iter().position(|s| s.as_str() == name).unwrap_or(0);
        service_colour(name, index)
    };
    let day_total =
        |services: &Vec<(String, f64)>| -> f64 { services.iter().map(|(_, v)| *v).sum() };
    let max_total = dash
        .usage
        .iter()
        .map(|(_, s)| day_total(s))
        .fold(0.0_f64, f64::max);

    let mut rows = div().flex().flex_col().gap(px(2.0));
    for (day, services) in &dash.usage {
        let mut track = div().flex_1().flex().items_center().h(px(14.0));
        for (name, credits) in services {
            let share = if max_total > 0.0 {
                (*credits / max_total) as f32
            } else {
                0.0
            };
            track = track.child(
                div()
                    .h(px(14.0))
                    .w(relative(share))
                    .bg(Hsla::from(rgb(colour_of(name.as_str())))),
            );
        }
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(64.0))
                        .text_size(px(11.0))
                        .text_color(rgb(crate::theme::current().text_2))
                        .child(SharedString::from(day.clone())),
                )
                .child(track),
        );
    }

    let mut legend = div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .text_size(px(11.0))
        .text_color(rgb(crate::theme::current().text_2));
    for name in ordered.iter().take(USAGE_LEGEND) {
        legend = legend.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .size(px(8.0))
                        .rounded(px(2.0))
                        .bg(Hsla::from(rgb(colour_of(name.as_str())))),
                )
                .child(SharedString::from(name.clone())),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(rows)
        .child(legend)
}

impl SettingsView {
    pub(crate) fn prov_charts(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let key: &'static str = id.cli_name();
        if matches!(key, "openaiapi" | "groq") {
            return self.prov_api_usage_chart(id, cx);
        }
        if !matches!(key, "claude" | "codex" | "muse" | "openai" | "pi") {
            return div().hidden();
        }
        let provider = self.providers.providers.iter().find(|p| p.id == key);
        let email = provider.and_then(|p| p.email.clone());
        let live = provider.and_then(live_window_for);
        charts_ensure_loaded(key, email, live, cx);
        let Some(data) = CHART_CACHE.with(|c| c.borrow().get(key).cloned()) else {
            return SettingsView::group(
                None,
                vec![chart_note(self.t(K::AboutLoading)).into_any_element()],
                None,
            );
        };

        let has_cost = !data.cost.is_empty();
        let has_tokens = data.tokens.iter().any(|(_, v)| *v > 0);
        let dash = data.dashboard.clone().unwrap_or_default();
        let mut available: Vec<&'static str> = Vec::new();
        if has_tokens {
            available.push("tokens");
        }
        if has_cost {
            available.push("cost");
        }
        if !dash.credits.is_empty() {
            available.push("credits");
        }
        if !dash.usage.is_empty() {
            available.push("usage");
        }

        let mut col = div().flex().flex_col().gap(px(10.0));
        if !data.quota.is_empty() {
            col = col.child(self.charts_quota(&data.quota));
        }
        if available.is_empty() {
            if data.quota.is_empty() {
                col = col.child(chart_note(self.t(K::DetailChartEmpty)));
            }
            return SettingsView::group(None, vec![col.into_any_element()], None);
        }

        let stored = CHART_TAB.with(|t| t.borrow().get(key).copied());
        let default = if matches!(key, "codex" | "muse" | "pi") && available.contains(&"tokens") {
            "tokens"
        } else {
            available[0]
        };
        let selected = stored.filter(|s| available.contains(s)).unwrap_or(default);

        let mut tab_row = div().flex().flex_wrap().gap(px(4.0));
        for (index, tab) in available.iter().copied().enumerate() {
            let label = match tab {
                "cost" => self.t(K::DetailChartCost),
                "credits" => self.t(K::DetailChartCredits),
                "usage" => self.t(K::DetailChartUsageBreakdown),
                _ => self.t(K::DetailChartTokens),
            };
            let active = tab == selected;
            tab_row = tab_row.child(
                div()
                    .id(("charts-tab", index))
                    .focus_ring(crate::theme::current().accent)
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .flex()
                    .items_center()
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(hsla(0.0, 0.0, 1.0, 0.06))
                    .text_size(px(12.0))
                    .text_color(rgb(if active {
                        crate::theme::current().text
                    } else {
                        crate::theme::current().text_2
                    }))
                    .when(active, |d| d.bg(hsla(0.0, 0.0, 1.0, 0.08)))
                    .on_press(cx.listener(move |_this, _, _, cx| {
                        CHART_TAB.with(|t| t.borrow_mut().insert(key, tab));
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let body = match selected {
            "cost" => self.charts_cost_body(&data, key),
            "credits" => charts_credits_body(&dash),
            "usage" => charts_usage_body(&dash),
            _ => self.charts_tokens_body(&data, key),
        };
        col = col.child(tab_row).child(body);
        SettingsView::group(None, vec![col.into_any_element()], None)
    }

    /// Quota-window history: one row per window with its token and cost totals.
    fn charts_quota(&self, rows: &[QuotaRow]) -> AnyElement {
        let line = |a: SharedString, b: SharedString, c: SharedString, colour: u32| {
            div()
                .flex()
                .justify_between()
                .gap(px(8.0))
                .text_size(px(11.0))
                .text_color(rgb(colour))
                .child(div().flex_1().child(a))
                .child(div().w(px(110.0)).child(b))
                .child(div().w(px(80.0)).child(c))
        };
        let mut list = div().flex().flex_col().gap(px(4.0)).child(line(
            SharedString::from(""),
            self.t(K::DetailChartTokens),
            self.t(K::DetailChartCost),
            crate::theme::current().text_2,
        ));
        for row in rows {
            list = list.child(line(
                SharedString::from(row.range.clone()),
                SharedString::from(row.tokens.clone()),
                SharedString::from(row.cost.clone()),
                crate::theme::current().text,
            ));
        }
        SettingsView::group(
            Some(self.t(K::PanelUsageDetails)),
            vec![list.into_any_element()],
            None,
        )
        .into_any_element()
    }

    fn charts_cost_body(&self, data: &ChartData, key: &str) -> Div {
        let values: Vec<f64> = data.cost.iter().map(|(_, v)| v.unwrap_or(0.0)).collect();
        let total: f64 = values.iter().sum();
        let first = data.cost.first().map(|r| r.0.as_str()).unwrap_or("");
        let last = data.cost.last().map(|r| r.0.as_str()).unwrap_or("");
        let mut col = div().flex().flex_col().gap(px(6.0));
        if data.incomplete > 0 {
            let label = self.t(K::IncompleteRequestsLabel);
            let detail = self
                .t(K::IncompleteRequestsDetail)
                .replace("{}", &data.incomplete.to_string());
            col = col.child(chart_note(SharedString::from(format!(
                "{label} · {detail}"
            ))));
        }
        col.child(charts_bars(
            &values,
            chart_rgb(key),
            first,
            last,
            format!("${total:.2}"),
        ))
    }

    fn charts_tokens_body(&self, data: &ChartData, key: &str) -> Div {
        let start = data.tokens.len().saturating_sub(CHART_DAYS);
        let rows = &data.tokens[start..];
        let values: Vec<f64> = rows.iter().map(|(_, v)| *v as f64).collect();
        let total: u64 = rows.iter().map(|(_, v)| *v).sum();
        let first = rows.first().map(|r| r.0.as_str()).unwrap_or("");
        let last = rows.last().map(|r| r.0.as_str()).unwrap_or("");
        let mut col = div().flex().flex_col().gap(px(6.0));
        if data.tokens_incomplete {
            col = col.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::DetailChartRefreshing)),
            );
        }
        col.child(charts_bars(
            &values,
            chart_rgb(key),
            first,
            last,
            group_digits(total),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_digits_adds_separators() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1,000");
        assert_eq!(group_digits(1_234_567), "1,234,567");
    }

    #[test]
    fn format_tokens_marks_approximate_values() {
        assert_eq!(format_tokens(None, true, false), "—");
        assert_eq!(format_tokens(Some(1234), true, false), "1,234");
        assert_eq!(format_tokens(Some(1234), false, false), "~1,234");
        assert_eq!(format_tokens(Some(1234), true, true), "~1,234");
    }

    #[test]
    fn format_cost_marks_approximate_values() {
        assert_eq!(format_cost(None, true, false), "—");
        assert_eq!(format_cost(Some(1.5), true, false), "$1.50");
        assert_eq!(format_cost(Some(1.5), false, false), "~$1.50");
    }

    #[test]
    fn last_n_keeps_the_tail_in_order() {
        assert_eq!(last_n(vec![1, 2, 3, 4], 2), vec![3, 4]);
        assert_eq!(last_n(vec![1], 5), vec![1]);
    }

    #[test]
    fn service_colour_follows_tauri_rules() {
        assert_eq!(service_colour("CLI", 3), SERVICE_CLI_RGB);
        assert_eq!(service_colour("GitHub Review", 0), SERVICE_REVIEW_RGB);
        assert_eq!(service_colour("API usage", 0), SERVICE_API_RGB);
        assert_eq!(service_colour("other", 6), SERVICE_SLOTS[1]);
    }

    #[test]
    fn bar_grow_progress_follows_tauri_timing() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
        // First bar: starts at 0, is half-way at half its 600 ms, ends at 1.
        assert!(close(bar_grow_progress(0.0, 0), 0.0));
        assert!(close(bar_grow_progress(0.5, 0), 0.875));
        assert!(close(bar_grow_progress(1.0, 0), 1.0));
        // Bar 30 waits 600 ms, so nothing shows before 600 of 1200 ms.
        assert!(close(bar_grow_delay_ms(30), 600.0));
        assert!(close(bar_grow_progress(0.5, 30), 0.0));
        // Bars past 30 use the same delay as bar 30.
        assert!(close(bar_grow_delay_ms(45), 600.0));
        assert!(close(bar_grow_progress(1.0, 45), 1.0));
    }
}
