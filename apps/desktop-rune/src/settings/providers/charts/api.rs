//! Providers pane: the OpenAI API usage chart for API providers, ported from
//! apps/desktop-tauri/src/components/OpenAIApiUsageChart.tsx (order and empty state) and
//! apps/desktop-gpui/src/settings_window/providers_pane/api_usage_chart.rs (helpers).
//! Piece C4b. `charts::sections` calls this for the providers GPUI routes to `prov_api_usage_chart`.

use std::cell::RefCell;
use std::collections::HashMap;

use codexbar::core::ProviderId;
use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, col, el, row, text};
use rune_kit::Kit;
use serde::Deserialize;
use serde_json::Value;

use crate::settings::{SettingsWin, ui};

const BAR_H: f32 = 120.0;
const ACCENT: u32 = 0x0a84ff;
const MAX_DETAIL_ROWS: usize = 5;

#[derive(Clone, Copy, PartialEq)]
enum Metric {
    Cost,
    Tokens,
}

impl Metric {
    fn slug(self) -> &'static str {
        match self {
            Self::Cost => "cost",
            Self::Tokens => "tokens",
        }
    }
}

thread_local! {
    // Metric tab and selected day per provider (`cli_name`). They are view state, not settings,
    // and charts::State is not ours to extend.
    static API_METRIC: RefCell<HashMap<&'static str, Metric>> = RefCell::new(HashMap::new());
    static API_DAY: RefCell<HashMap<&'static str, i64>> = RefCell::new(HashMap::new());
}

/// The `openAiApiUsage` snapshot entry (camelCase, bridge-shaped).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct History {
    history_days: u32,
    daily: Vec<Day>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Day {
    start_time: i64,
    cost_usd: f64,
    requests: u64,
    input_tokens: u64,
    cached_input_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
    line_items: Vec<LineItem>,
    models: Vec<Model>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LineItem {
    name: String,
    cost_usd: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    name: String,
    requests: u64,
    total_tokens: u64,
}

/// This part's groups for provider `id`, in Tauri order. Empty when the provider has none.
pub fn sections(
    s: &SettingsWin,
    id: ProviderId,
    _cx: &mut Cx<SettingsWin>,
    _k: &Kit,
    _layer: &mut Vec<El>,
) -> Vec<El> {
    let key = id.cli_name();
    let title = s.t(K::OpenAIChartTitle);
    let history = history_of(s, id);
    let days: &[Day] = history.as_ref().map_or(&[], |h| h.daily.as_slice());
    if days.is_empty() {
        let empty = ui::note(&s.t(K::DetailChartEmpty));
        return vec![ui::group(
            "openai-usage",
            Some(title.as_str()),
            vec![empty],
            None,
        )];
    }

    let metric = API_METRIC
        .with(|map| map.borrow().get(key).copied())
        .unwrap_or(Metric::Cost);
    let starts: Vec<i64> = days.iter().map(|day| day.start_time).collect();
    let selected_start = API_DAY.with(|map| map.borrow().get(key).copied());
    let selected = selected_index(&starts, selected_start).unwrap_or(0);
    let history_days = history.as_ref().map_or(0, |h| h.history_days);

    let fields = vec![
        tabs(s, key, metric),
        bars(days, metric, selected, key),
        ui::note(&s.t(K::OpenAIChartHint)),
        detail(s, &days[selected]),
    ];
    vec![ui::group(
        "openai-usage",
        Some(title.as_str()),
        fields,
        Some(footer(s, days, history_days, metric)),
    )]
}

fn history_of(s: &SettingsWin, id: ProviderId) -> Option<History> {
    let snap = s
        .providers
        .iter()
        .find(|v| v.get("providerId").and_then(Value::as_str) == Some(id.cli_name()))?;
    let value = snap
        .get("openAiApiUsage")
        .filter(|value| !value.is_null())?;
    match History::deserialize(value) {
        Ok(history) => Some(history),
        Err(err) => {
            eprintln!("openai api usage history did not parse: {err}");
            None
        }
    }
}

fn set_metric(key: &'static str, metric: Metric) {
    API_METRIC.with(|map| {
        map.borrow_mut().insert(key, metric);
    });
}

fn select_day(key: &'static str, start: i64) {
    API_DAY.with(|map| {
        map.borrow_mut().insert(key, start);
    });
}

fn tabs(s: &SettingsWin, key: &'static str, metric: Metric) -> El {
    let p = ui::pal();
    let mut tabs = row().key("openai-usage-tabs").gap(4.0);
    for (tab, label) in [
        (Metric::Cost, K::OpenAIChartMetricCost),
        (Metric::Tokens, K::OpenAIChartMetricTokens),
    ] {
        let active = tab == metric;
        tabs = tabs.child(
            col()
                .key(format!("openai-usage-tab-{}", tab.slug()))
                .role("button")
                .label(s.t(label))
                .focusable(true)
                .radius(6.0)
                .px(10.0)
                .py(4.0)
                .fill(if active {
                    ui::tint(0.10)
                } else {
                    ui::tint(0.0)
                })
                .on_press(move |_: &mut SettingsWin| set_metric(key, tab))
                .child(
                    text(s.t(label))
                        .font(TextStyle::new(13.0, if active { 600.0 } else { 400.0 }))
                        .color(if active { p.text } else { p.text_2 }),
                ),
        );
    }
    tabs
}

fn bars(days: &[Day], metric: Metric, selected: usize, key: &'static str) -> El {
    let max = days
        .iter()
        .map(|day| metric_value(day, metric))
        .fold(0.0_f64, f64::max);
    let mut chart = row().key("openai-usage-bars").h(BAR_H).gap(2.0);
    for (index, day) in days.iter().enumerate() {
        let value = metric_value(day, metric);
        let height = if max > 0.0 {
            (value / max * f64::from(BAR_H)) as f32
        } else {
            0.0
        };
        let is_selected = index == selected;
        let start = day.start_time;
        chart = chart.child(
            col()
                .key(format!("openai-usage-bar-{start}"))
                .role("button")
                .label(format!("{} {}", utc_date(start), value_text(day, metric)))
                .focusable(true)
                .grow(1.0)
                .h(BAR_H)
                .radius(3.0)
                .fill(if is_selected {
                    ui::tint(0.05)
                } else {
                    ui::tint(0.0)
                })
                .on_press(move |_: &mut SettingsWin| select_day(key, start))
                .child(el().grow(1.0))
                .child(el().h(height.max(1.0)).fill(bar_color(is_selected))),
        );
    }
    chart
}

fn bar_color(selected: bool) -> Color {
    Color::srgb(ACCENT).alpha(if selected { 1.0 } else { 0.45 })
}

fn detail(s: &SettingsWin, day: &Day) -> El {
    let p = ui::pal();
    let mut detail = col().key("openai-usage-detail").gap(6.0);
    detail = detail.child(
        text(utc_date(day.start_time))
            .font(TextStyle::new(13.0, 600.0))
            .color(p.text),
    );
    let stats = [
        (s.t(K::OpenAIChartMetricCost), format_usd(day.cost_usd)),
        (
            s.t(K::OpenAIChartRequests),
            group_digits(&day.requests.to_string()),
        ),
        (
            s.t(K::OpenAIChartInputTokens),
            group_digits(&day.input_tokens.to_string()),
        ),
        (
            s.t(K::OpenAIChartCachedTokens),
            group_digits(&day.cached_input_tokens.to_string()),
        ),
        (
            s.t(K::OpenAIChartOutputTokens),
            group_digits(&day.output_tokens.to_string()),
        ),
    ];
    for (label, value) in stats {
        detail = detail.child(line(label, value));
    }

    let (items, hidden) = detail_rows(&day.line_items);
    let item_lines = items
        .iter()
        .map(|item| (item.name.clone(), format_usd(item.cost_usd)))
        .collect();
    detail = list(s, detail, s.t(K::OpenAIChartLineItems), item_lines, hidden);

    let (models, hidden) = detail_rows(&day.models);
    let model_lines = models
        .iter()
        .map(|model| {
            let requests = s.t(K::UsageSpendRequests);
            (
                model.name.clone(),
                format!(
                    "{} · {} {requests}",
                    compact(model.total_tokens as f64),
                    model.requests
                ),
            )
        })
        .collect();
    list(s, detail, s.t(K::OpenAIChartModels), model_lines, hidden)
}

/// A titled list of label/value rows; the heading is skipped when there are no rows.
fn list(
    s: &SettingsWin,
    mut detail: El,
    title: String,
    lines: Vec<(String, String)>,
    hidden: usize,
) -> El {
    if lines.is_empty() {
        return detail;
    }
    detail = detail.child(
        text(title)
            .font(TextStyle::new(12.0, 600.0))
            .color(ui::pal().text_2),
    );
    for (label, value) in lines {
        detail = detail.child(line(label, value));
    }
    if hidden > 0 {
        detail = detail.child(ui::note(&s.tf(K::OpenAIChartMore, &[&hidden.to_string()])));
    }
    detail
}

fn line(label: String, value: String) -> El {
    let p = ui::pal();
    row()
        .gap(8.0)
        .child(
            text(label)
                .font(TextStyle::new(13.0, 400.0))
                .color(p.text_2)
                .grow(1.0),
        )
        .child(
            text(value)
                .font(TextStyle::new(13.0, 400.0))
                .color(p.text)
                .wrap(),
        )
}

fn footer(s: &SettingsWin, days: &[Day], history_days: u32, metric: Metric) -> El {
    let total: f64 = days.iter().map(|day| metric_value(day, metric)).sum();
    let window = if history_days == 1 {
        s.t(K::OpenAIChartWindowToday)
    } else {
        s.tf(K::OpenAIChartWindowDays, &[&history_days.to_string()])
    };
    let total_text = match metric {
        Metric::Cost => format_usd(total),
        Metric::Tokens => compact(total),
    };
    let color = ui::pal().text_2;
    row()
        .key("openai-usage-footer")
        .gap(8.0)
        .child(
            text(window)
                .font(TextStyle::new(12.0, 400.0))
                .color(color)
                .grow(1.0),
        )
        .child(
            text(total_text)
                .font(TextStyle::new(12.0, 400.0))
                .color(color),
        )
}

fn metric_value(day: &Day, metric: Metric) -> f64 {
    match metric {
        Metric::Cost => day.cost_usd,
        Metric::Tokens => day.total_tokens as f64,
    }
}

fn value_text(day: &Day, metric: Metric) -> String {
    match metric {
        Metric::Cost => format_usd(day.cost_usd),
        Metric::Tokens => compact(day.total_tokens as f64),
    }
}

/// B/M/K with one decimal; whole numbers below 1000.
fn compact(value: f64) -> String {
    let abs = value.abs();
    let (scaled, suffix) = if abs >= 1e9 {
        (value / 1e9, "B")
    } else if abs >= 1e6 {
        (value / 1e6, "M")
    } else if abs >= 1e3 {
        (value / 1e3, "K")
    } else {
        return format!("{value:.0}");
    };
    format!("{scaled:.1}{suffix}")
}

/// Dollars with two places, grouped thousands, and "<$0.01" for sub-cent amounts (as Tauri formats them).
fn format_usd(value: f64) -> String {
    if value > 0.0 && value < 0.01 {
        return "<$0.01".to_owned();
    }
    let fixed = format!("{value:.2}");
    let (whole, fraction) = fixed.split_once('.').unwrap_or((fixed.as_str(), "00"));
    format!("${}.{fraction}", group_digits(whole))
}

/// Inserts a thousands separator every three digits of a plain digit string.
fn group_digits(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// The selected day's index: the saved start when it is still in the window, else the latest day.
fn selected_index(starts: &[i64], selected: Option<i64>) -> Option<usize> {
    if starts.is_empty() {
        return None;
    }
    selected
        .and_then(|start| starts.iter().position(|s| *s == start))
        .or(Some(starts.len() - 1))
}

/// At most `MAX_DETAIL_ROWS` rows, and how many were left out.
fn detail_rows<T>(items: &[T]) -> (&[T], usize) {
    let shown = items.len().min(MAX_DETAIL_ROWS);
    (&items[..shown], items.len() - shown)
}

/// ISO date (YYYY-MM-DD) of an epoch-seconds instant on the UTC calendar, without chrono.
fn utc_date(epoch_secs: i64) -> String {
    let z = epoch_secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_scales_counts() {
        assert_eq!(compact(999.0), "999");
        assert_eq!(compact(1_234.0), "1.2K");
        assert_eq!(compact(3_400_000.0), "3.4M");
        assert_eq!(compact(5.6e9), "5.6B");
    }

    #[test]
    fn format_usd_two_places() {
        assert_eq!(format_usd(1.5), "$1.50");
    }

    #[test]
    fn selected_day_defaults_to_latest() {
        let starts = [10, 20, 30];
        assert_eq!(selected_index(&starts, None), Some(2));
        assert_eq!(selected_index(&starts, Some(20)), Some(1));
        assert_eq!(selected_index(&starts, Some(99)), Some(2));
        assert_eq!(selected_index(&[], None), None);
    }

    #[test]
    fn detail_rows_cap_at_five() {
        let items = [1, 2, 3, 4, 5, 6, 7];
        assert_eq!(detail_rows(&items), (&items[..5], 2));
        assert_eq!(detail_rows(&items[..3]), (&items[..3], 0));
    }

    #[test]
    fn utc_date_from_epoch() {
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(1_700_000_000), "2023-11-14");
        assert_eq!(utc_date(951_782_400), "2000-02-29");
    }
}
