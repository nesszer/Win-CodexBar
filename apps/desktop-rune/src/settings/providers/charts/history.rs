//! Quota window history and the usage history tabs: tokens, cost, credits and usage breakdown.

use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{Color, El, col, row, text};
use rune_kit::{BarChart, Kit, LineChart};

use super::data::{ChartData, DashboardData, QuotaRow};
use super::format::{CREDITS_RGB, chart_rgb, group_digits, service_colour};
use crate::settings::SettingsWin;
use crate::settings::ui;

const CHART_H: f32 = 120.0;
const DAY_LABEL_W: f32 = 64.0;
const LEGEND_MAX: usize = 8;

/// The quota history group (when it has rows) and the tab group, in Tauri order.
pub fn group(s: &SettingsWin, key: &'static str, data: Option<&ChartData>, k: &Kit) -> El {
    let Some(data) = data else {
        return ui::group("charts", None, vec![ui::note(&s.t(K::AboutLoading))], None);
    };
    let mut items = Vec::new();
    if !data.quota.is_empty() {
        items.push(quota_group(s, &data.quota));
    }
    let available = available_tabs(data);
    if available.is_empty() {
        if data.quota.is_empty() {
            items.push(ui::note(&s.t(K::DetailChartEmpty)));
        }
        return ui::group("charts", None, vec![col().gap(10.0).children(items)], None);
    }
    let selected = selected_tab(s, key, &available);
    items.push(tab_row(s, key, &available, selected));
    items.push(body(s, key, selected, data, k));
    ui::group("charts", None, vec![col().gap(10.0).children(items)], None)
}

fn available_tabs(data: &ChartData) -> Vec<&'static str> {
    let mut tabs = Vec::new();
    if data.tokens.iter().any(|(_, v)| *v > 0) {
        tabs.push("tokens");
    }
    if !data.cost.is_empty() {
        tabs.push("cost");
    }
    if data
        .dashboard
        .as_ref()
        .is_some_and(|d| !d.credits.is_empty())
    {
        tabs.push("credits");
    }
    if data.dashboard.as_ref().is_some_and(|d| !d.usage.is_empty()) {
        tabs.push("usage");
    }
    tabs
}

/// The tab the user picked if it is still available, else the default for the provider.
fn selected_tab(s: &SettingsWin, key: &str, available: &[&'static str]) -> &'static str {
    if let Some(stored) = s.panes.providers.charts.tabs.get(key) {
        if let Some(tab) = available.iter().find(|tab| **tab == stored.as_str()) {
            return tab;
        }
    }
    if matches!(key, "codex" | "muse" | "pi") && available.contains(&"tokens") {
        "tokens"
    } else {
        available[0]
    }
}

fn tab_label(s: &SettingsWin, tab: &str) -> String {
    match tab {
        "cost" => s.t(K::DetailChartCost),
        "credits" => s.t(K::DetailChartCredits),
        "usage" => s.t(K::DetailChartUsageBreakdown),
        _ => s.t(K::DetailChartTokens),
    }
}

fn tab_row(s: &SettingsWin, key: &'static str, available: &[&'static str], selected: &str) -> El {
    let tabs: Vec<El> = available
        .iter()
        .map(|tab| {
            let tab: &'static str = tab;
            let active = tab == selected;
            let color = if active {
                ui::pal().text
            } else {
                ui::pal().text_2
            };
            text(tab_label(s, tab))
                .font(TextStyle::new(12.0, 500.0))
                .color(color)
                .px(10.0)
                .py(4.0)
                .radius(6.0)
                .fill(ui::tint(if active { 0.15 } else { 0.0 }))
                .focusable(true)
                .role("tab")
                .checked(active)
                .on_press(move |s: &mut SettingsWin| {
                    s.panes
                        .providers
                        .charts
                        .tabs
                        .insert(key.to_string(), tab.to_string());
                })
        })
        .collect();
    row().gap(6.0).children(tabs)
}

fn cell(content: String, width: Option<f32>, color: Color) -> El {
    let cell_el = text(content).font(TextStyle::new(11.0, 400.0)).color(color);
    match width {
        Some(w) => cell_el.w(w),
        None => cell_el.grow(1.0),
    }
}

fn quota_group(s: &SettingsWin, rows: &[QuotaRow]) -> El {
    let muted = ui::pal().text_2;
    let header = row().gap(8.0).children(vec![
        cell(String::new(), None, muted),
        cell(s.t(K::DetailChartTokens), Some(110.0), muted),
        cell(s.t(K::DetailChartCost), Some(80.0), muted),
    ]);
    let mut lines = vec![header];
    lines.extend(rows.iter().map(|r| {
        let ink = ui::pal().text;
        row().gap(8.0).children(vec![
            cell(r.range.clone(), None, ink),
            cell(r.tokens.clone(), Some(110.0), ink),
            cell(r.cost.clone(), Some(80.0), ink),
        ])
    }));
    let title = s.t(K::PanelUsageDetails);
    ui::group(
        "quota",
        Some(title.as_str()),
        vec![col().gap(6.0).children(lines)],
        None,
    )
}

fn body(s: &SettingsWin, key: &'static str, tab: &str, data: &ChartData, k: &Kit) -> El {
    match tab {
        "cost" => cost_body(s, key, data, k),
        "credits" => credits_body(key, data.dashboard.as_ref(), k),
        "usage" => usage_body(s, data.dashboard.as_ref(), k),
        _ => tokens_body(s, key, data, k),
    }
}

fn total_text(value: String) -> El {
    text(value)
        .font(TextStyle::new(13.0, 600.0))
        .color(ui::pal().text)
}

/// First and last axis labels under a chart.
fn span_labels(first: Option<&str>, last: Option<&str>) -> El {
    let muted = ui::pal().text_2;
    row().gap(8.0).children(vec![
        cell(first.unwrap_or_default().to_string(), None, muted),
        cell(last.unwrap_or_default().to_string(), None, muted),
    ])
}

fn tokens_body(s: &SettingsWin, key: &'static str, data: &ChartData, k: &Kit) -> El {
    let total: u64 = data.tokens.iter().map(|(_, v)| *v).sum();
    let mut items = vec![total_text(group_digits(total))];
    if data.tokens_incomplete {
        items.push(cell(s.t(K::DetailChartRefreshing), None, ui::pal().text_2));
    }
    let bars: Vec<(String, f32)> = data
        .tokens
        .iter()
        .map(|(d, v)| (d.clone(), *v as f32))
        .collect();
    items.push(
        BarChart::new(format!("{key}-tokens"))
            .bars(bars)
            .color(Color::srgb(chart_rgb(key)))
            .height(CHART_H)
            .build(k),
    );
    items.push(span_labels(
        data.tokens.first().map(|(d, _)| d.as_str()),
        data.tokens.last().map(|(d, _)| d.as_str()),
    ));
    col().gap(8.0).children(items)
}

fn cost_body(s: &SettingsWin, key: &'static str, data: &ChartData, k: &Kit) -> El {
    let total: f64 = data.cost.iter().map(|(_, v)| *v).sum();
    let mut items = vec![total_text(format!("${total:.2}"))];
    if data.incomplete > 0 {
        let count = data.incomplete.to_string();
        let detail = s.tf(K::IncompleteRequestsDetail, &[count.as_str()]);
        items.push(ui::note(&format!(
            "{} · {detail}",
            s.t(K::IncompleteRequestsLabel)
        )));
    }
    let bars: Vec<(String, f32)> = data
        .cost
        .iter()
        .map(|(d, v)| (d.clone(), *v as f32))
        .collect();
    items.push(
        BarChart::new(format!("{key}-cost"))
            .bars(bars)
            .color(Color::srgb(chart_rgb(key)))
            .height(CHART_H)
            .build(k),
    );
    items.push(span_labels(
        data.cost.first().map(|(d, _)| d.as_str()),
        data.cost.last().map(|(d, _)| d.as_str()),
    ));
    col().gap(8.0).children(items)
}

fn credits_body(key: &'static str, dash: Option<&DashboardData>, k: &Kit) -> El {
    let Some(dash) = dash else {
        return col();
    };
    let total: f64 = dash.credits.iter().map(|(_, v)| *v).sum();
    let values: Vec<f32> = dash.credits.iter().map(|(_, v)| *v as f32).collect();
    let chart = LineChart::new(format!("{key}-credits"))
        .labels(dash.credits.iter().map(|(d, _)| d.clone()))
        .series_colored("credits", values, Color::srgb(CREDITS_RGB))
        .height(CHART_H)
        .build(k);
    col().gap(8.0).children(vec![
        total_text(format!("{total:.1}")),
        chart,
        span_labels(
            dash.credits.first().map(|(d, _)| d.as_str()),
            dash.credits.last().map(|(d, _)| d.as_str()),
        ),
    ])
}

/// One stacked row per day, scaled to the busiest day; the legend lists the first services.
fn usage_body(s: &SettingsWin, dash: Option<&DashboardData>, _k: &Kit) -> El {
    let Some(dash) = dash else {
        return col();
    };
    let mut names: Vec<String> = Vec::new();
    for (_, services) in &dash.usage {
        for (name, _) in services {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    let totals: Vec<f64> = dash
        .usage
        .iter()
        .map(|(_, services)| services.iter().map(|(_, v)| *v).sum())
        .collect();
    let max_total = totals.iter().copied().fold(0.0_f64, f64::max);
    let mut lines = Vec::new();
    for ((day, services), total) in dash.usage.iter().zip(&totals) {
        let scale = if max_total > 0.0 {
            (total / max_total) as f32
        } else {
            0.0
        };
        let segments: Vec<El> = names
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                let value = services.iter().find(|(n, _)| n == name).map(|(_, v)| *v)?;
                (value > 0.0).then(|| {
                    row()
                        .grow(value as f32)
                        .h(14.0)
                        .fill(Color::srgb(service_colour(name, i)))
                })
            })
            .collect();
        let bar = row().grow(scale).h(14.0).radius(3.0).children(segments);
        let track = row()
            .grow(1.0)
            .children(vec![bar, row().grow((1.0 - scale).max(0.0))]);
        lines.push(row().gap(8.0).children(vec![
            cell(day.clone(), Some(DAY_LABEL_W), ui::pal().text_2),
            track,
        ]));
    }
    let legend: Vec<El> = names
        .iter()
        .enumerate()
        .take(LEGEND_MAX)
        .map(|(i, name)| {
            row().gap(4.0).children(vec![
                row()
                    .size(8.0, 8.0)
                    .radius(2.0)
                    .fill(Color::srgb(service_colour(name, i))),
                cell(name.clone(), None, ui::pal().text_2),
            ])
        })
        .collect();
    let _ = s;
    col().gap(6.0).children(vec![
        col().gap(4.0).children(lines),
        row().gap(10.0).children(legend),
    ])
}
