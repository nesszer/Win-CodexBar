//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/charts/ (ChartsSection.tsx,
//! CostHistoryChart, TokensHistoryChart, UsageBreakdownChart, CreditsHistoryChart).
//! Ported: the tab row, and 30-day cost and token bars drawn as divs. Data comes from the local
//! cost scanner on the background executor and is cached per provider.
//! Not ported (caption shown): OpenAI dashboard credits and service breakdown (Codex tabs),
//! quota-window history, the OpenAI API usage chart, incomplete-request notes, bar animation.
use super::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use codexbar::cost_scanner::{get_daily_cost_history, get_daily_token_history};

const CHART_DAYS: usize = 30;
const CHART_H: f32 = 120.0;
const NOT_PORTED: &str = "Not ported to GPUI yet.";
const HISTORY_NOTE: &str = "Quota-window history: Not ported to GPUI yet.";

#[derive(Clone)]
struct ChartData {
    cost: Vec<(String, Option<f64>)>,
    tokens: Vec<(String, u64)>,
    tokens_incomplete: bool,
}

thread_local! {
    // Main-thread state: loaded scan results, in-flight scans, and the selected tab per provider.
    static CHART_CACHE: RefCell<HashMap<&'static str, ChartData>> = RefCell::new(HashMap::new());
    static CHART_INFLIGHT: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
    static CHART_TAB: RefCell<HashMap<&'static str, &'static str>> = RefCell::new(HashMap::new());
}

/// Starts one background scan for `key` unless it is cached or already running.
fn charts_ensure_loaded(key: &'static str, cx: &mut Context<SettingsView>) {
    if CHART_CACHE.with(|c| c.borrow().contains_key(key)) {
        return;
    }
    if !CHART_INFLIGHT.with(|f| f.borrow_mut().insert(key)) {
        return;
    }
    let task = cx.background_executor().spawn(async move {
        let cost = get_daily_cost_history(key, CHART_DAYS as u32);
        let (tokens, tokens_incomplete) = get_daily_token_history(key, CHART_DAYS as u32);
        ChartData {
            cost,
            tokens,
            tokens_incomplete,
        }
    });
    cx.spawn(async move |this, cx| {
        let data = task.await;
        CHART_INFLIGHT.with(|f| f.borrow_mut().remove(key));
        CHART_CACHE.with(|c| c.borrow_mut().insert(key, data));
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

/// Bar colour for a provider (same entries as trend.rs `provider_rgb`, which is private there).
/// TODO: providers not listed use the accent colour.
fn chart_rgb(key: &str) -> u32 {
    match key {
        "claude" => 0xcc7c5e,
        "codex" => 0x49a3b0,
        _ => 0x0a84ff,
    }
}

fn chart_note(text: &'static str) -> Div {
    div()
        .py(px(10.0))
        .text_size(px(12.0))
        .text_color(rgb(TEXT_2))
        .child(text)
}

/// Thousands separators (Intl.NumberFormat in Tauri).
/// TODO locale: grouping follows the user's locale in Tauri.
fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// One column per day, scaled to the largest value; tallest bar is CHART_H.
fn charts_bars(values: &[f64], colour: u32, first: &str, last: &str, summary: String) -> Div {
    let max = values.iter().cloned().fold(0.0_f64, f64::max);
    let mut bars = div()
        .relative()
        .h(px(CHART_H))
        .w_full()
        .flex()
        .items_end()
        .gap(px(2.0));
    for (index, value) in values.iter().enumerate() {
        let height = if max > 0.0 {
            (*value / max) as f32 * CHART_H
        } else {
            0.0
        };
        bars = bars.child(
            div()
                .id(("charts-bar", index))
                .flex_1()
                .h_full()
                .flex()
                .items_end()
                .child(div().w_full().h(px(height)).bg(Hsla::from(rgb(colour)))),
        );
    }
    let range = SharedString::from(format!("{first} – {last}"));
    div().flex().flex_col().gap(px(6.0)).child(bars).child(
        div()
            .flex()
            .justify_between()
            .text_size(px(11.0))
            .text_color(rgb(TEXT_2))
            .child(range)
            .child(SharedString::from(summary)),
    )
}

impl SettingsView {
    pub(crate) fn prov_charts(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let key: &'static str = id.cli_name();
        if matches!(key, "openaiapi" | "groq") {
            // Tauri renders OpenAIApiUsageChart here (openAiApiUsage prop); not ported.
            return SettingsView::group(
                Some(self.t(K::OpenAIChartTitle)),
                vec![chart_note(NOT_PORTED).into_any_element()],
                None,
            );
        }
        if !matches!(key, "claude" | "codex" | "muse" | "openai" | "pi") {
            return div();
        }
        charts_ensure_loaded(key, cx);
        let Some(data) = CHART_CACHE.with(|c| c.borrow().get(key).cloned()) else {
            // TODO locale: "Loading…"
            return SettingsView::group(
                None,
                vec![chart_note("Loading…").into_any_element()],
                None,
            );
        };

        let has_cost = !data.cost.is_empty();
        let has_tokens = data.tokens.iter().any(|(_, v)| *v > 0);
        let mut available: Vec<&'static str> = Vec::new();
        if has_cost {
            available.push("cost");
        }
        if key == "codex" {
            // Credits and service usage come from the OpenAI dashboard cache (Tauri-only).
            available.push("credits");
            available.push("usage");
        }
        if has_tokens {
            available.push("tokens");
        }
        if available.is_empty() {
            return stack(vec![div().child(chart_note(HISTORY_NOTE))]);
        }

        let stored = CHART_TAB.with(|t| t.borrow().get(key).copied());
        let default = if matches!(key, "codex" | "muse" | "pi") && has_tokens {
            "tokens"
        } else {
            available.first().copied().unwrap_or("")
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
                    .flex()
                    .items_center()
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(white(0.06))
                    .text_size(px(12.0))
                    .text_color(rgb(if active { TEXT } else { TEXT_2 }))
                    .when(active, |d| d.bg(white(0.08)))
                    .on_click(cx.listener(move |_this, _, _, cx| {
                        CHART_TAB.with(|t| t.borrow_mut().insert(key, tab));
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let body = match selected {
            "cost" => self.charts_cost_body(&data, key),
            "tokens" => self.charts_tokens_body(&data, key),
            // Credits and usage breakdown are Tauri-only data for now.
            _ => chart_note(NOT_PORTED),
        };

        let col = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(tab_row)
            .child(body)
            .child(chart_note(HISTORY_NOTE));
        SettingsView::group(None, vec![col.into_any_element()], None)
    }

    fn charts_cost_body(&self, data: &ChartData, key: &str) -> Div {
        let start = data.cost.len().saturating_sub(CHART_DAYS);
        let rows = &data.cost[start..];
        let values: Vec<f64> = rows.iter().map(|(_, v)| v.unwrap_or(0.0)).collect();
        let total: f64 = values.iter().sum();
        let first = rows.first().map(|r| r.0.as_str()).unwrap_or("");
        let last = rows.last().map(|r| r.0.as_str()).unwrap_or("");
        // Tauri's incomplete-request note (incompleteRequestsTooltip) is not ported.
        charts_bars(&values, chart_rgb(key), first, last, format!("${total:.2}"))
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
                    .text_color(rgb(TEXT_2))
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
