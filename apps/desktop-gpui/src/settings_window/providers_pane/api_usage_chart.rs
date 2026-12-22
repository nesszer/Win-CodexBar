//! Tauri: components/OpenAIApiUsageChart.tsx (daily API usage for openaiapi and groq). Daily cost
//! or token bars; a click selects a day, which shows its stats, line items (5 shown) and models (5 shown).
//! Input is `OpenAiApiUsageHistory`, the struct the Tauri bridge projects.
//! Deviations: no bar animation; the Tauri CSS token colour is the theme accent; the day and window
//! labels are plain dates. The history is not fed yet (see `prov_api_usage_chart`).
use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

use codexbar::core::{OpenAiApiDailyUsage, OpenAiApiUsageHistory};

const BAR_H: f32 = 120.0;
const MAX_DETAIL_ROWS: usize = 5;

thread_local! {
    static API_METRIC: RefCell<HashMap<&'static str, &'static str>> = RefCell::new(HashMap::new());
    static API_DAY: RefCell<HashMap<&'static str, i64>> = RefCell::new(HashMap::new());
}

fn api_note(text: impl Into<SharedString>) -> Div {
    div()
        .py(px(4.0))
        .text_size(px(11.0))
        .text_color(rgb(crate::theme::current().text_2))
        .child(text.into())
}

fn stat_row(label: SharedString, value: String) -> Div {
    div()
        .flex()
        .justify_between()
        .text_size(px(11.0))
        .child(
            div()
                .text_color(rgb(crate::theme::current().text_2))
                .child(label),
        )
        .child(div().child(SharedString::from(value)))
}

/// Compact count: 1.2K, 3.4M, 5.6B; whole numbers below 1,000.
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

fn format_usd(value: f64) -> String {
    format!("${value:.2}")
}

/// Index of the selected day. Nothing selected, or a day that is gone, falls back to the latest day.
fn selected_index(starts: &[i64], selected: Option<i64>) -> Option<usize> {
    if starts.is_empty() {
        return None;
    }
    selected
        .and_then(|start| starts.iter().position(|s| *s == start))
        .or(Some(starts.len() - 1))
}

/// The first MAX_DETAIL_ROWS items and how many are hidden.
fn detail_rows<T>(items: &[T]) -> (&[T], usize) {
    let shown = items.len().min(MAX_DETAIL_ROWS);
    (&items[..shown], items.len() - shown)
}

/// UTC calendar date (YYYY-MM-DD) for Unix seconds (civil-from-days; no chrono).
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

fn metric_value(day: &OpenAiApiDailyUsage, tokens: bool) -> f64 {
    if tokens {
        day.total_tokens as f64
    } else {
        day.cost_usd
    }
}

impl SettingsView {
    pub(crate) fn prov_api_usage_chart(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let key: &'static str = id.cli_name();
        let detail = crate::model::provider_detail(key);
        let history: Option<&OpenAiApiUsageHistory> =
            detail.as_ref().and_then(|d| d.open_ai_api_usage.as_ref());
        self.api_usage_group(key, history, cx)
    }

    fn api_usage_group(
        &self,
        key: &'static str,
        history: Option<&OpenAiApiUsageHistory>,
        cx: &mut Context<Self>,
    ) -> Div {
        let days: &[OpenAiApiDailyUsage] = match history {
            Some(history) => &history.daily,
            None => &[],
        };
        let body = if days.is_empty() {
            vec![api_note(self.t(K::DetailChartEmpty)).into_any_element()]
        } else {
            vec![self.api_usage_body(key, days, cx).into_any_element()]
        };
        SettingsView::group(Some(self.t(K::OpenAIChartTitle)), body, None)
    }

    fn api_usage_body(
        &self,
        key: &'static str,
        days: &[OpenAiApiDailyUsage],
        cx: &mut Context<Self>,
    ) -> Div {
        let tokens = API_METRIC.with(|m| m.borrow().get(key).copied()) == Some("tokens");
        let starts: Vec<i64> = days.iter().map(|d| d.start_time).collect();
        let selected = API_DAY.with(|s| s.borrow().get(key).copied());
        let Some(index) = selected_index(&starts, selected) else {
            return div().hidden();
        };
        let (text_2, accent) = {
            let palette = crate::theme::current();
            (palette.text_2, palette.accent)
        };
        let max = days
            .iter()
            .map(|d| metric_value(d, tokens))
            .fold(0.0_f64, f64::max);
        let total: f64 = days.iter().map(|d| metric_value(d, tokens)).sum();
        let active_metric = if tokens { "tokens" } else { "cost" };

        let mut tabs = div().flex().gap(px(4.0));
        let tab_defs = [
            ("cost", self.t(K::OpenAIChartMetricCost)),
            ("tokens", self.t(K::OpenAIChartMetricTokens)),
        ];
        for (tab_index, (metric, label)) in tab_defs.into_iter().enumerate() {
            let active = metric == active_metric;
            tabs = tabs.child(
                div()
                    .id(("openai-metric", tab_index))
                    .focus_ring(accent)
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .text_size(px(11.0))
                    .cursor_pointer()
                    .text_color(rgb(if active { accent } else { text_2 }))
                    .on_press(cx.listener(move |_this, _, _, cx| {
                        API_METRIC.with(|m| {
                            m.borrow_mut().insert(key, metric);
                        });
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let mut bars = div()
            .relative()
            .h(px(BAR_H))
            .w_full()
            .flex()
            .items_end()
            .gap(px(2.0));
        for (day_index, day) in days.iter().enumerate() {
            let value = metric_value(day, tokens);
            let height = if max > 0.0 {
                (value / max) as f32 * BAR_H
            } else {
                0.0
            };
            let start = day.start_time;
            let is_selected = day_index == index;
            bars = bars.child(
                div()
                    .id(("openai-day", day_index))
                    .role(Role::Button)
                    .aria_label(SharedString::from(utc_date(start)))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_end()
                    .cursor_pointer()
                    .on_press(cx.listener(move |_this, _, _, cx| {
                        API_DAY.with(|s| {
                            s.borrow_mut().insert(key, start);
                        });
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w_full()
                            .h(px(height))
                            .bg(Hsla::from(rgb(accent)))
                            .opacity(if is_selected { 1.0 } else { 0.45 }),
                    ),
            );
        }

        let first = utc_date(days[0].start_time);
        let last = utc_date(days[days.len() - 1].start_time);
        let total_label = if tokens {
            compact(total)
        } else {
            format_usd(total)
        };
        let footer = div()
            .flex()
            .justify_between()
            .text_size(px(11.0))
            .text_color(rgb(text_2))
            .child(SharedString::from(format!("{first} – {last}")))
            .child(SharedString::from(total_label));

        let day = &days[index];
        let mut detail = div().flex().flex_col().gap(px(4.0)).pt(px(8.0));
        detail = detail
            .child(stat_row(
                SharedString::from(utc_date(day.start_time)),
                format_usd(day.cost_usd),
            ))
            .child(stat_row(
                self.t(K::OpenAIChartRequests),
                compact(day.requests as f64),
            ))
            .child(stat_row(
                self.t(K::OpenAIChartInputTokens),
                compact(day.input_tokens as f64),
            ))
            .child(stat_row(
                self.t(K::OpenAIChartCachedTokens),
                compact(day.cached_input_tokens as f64),
            ))
            .child(stat_row(
                self.t(K::OpenAIChartOutputTokens),
                compact(day.output_tokens as f64),
            ));

        if !day.line_items.is_empty() {
            detail = detail.child(
                div()
                    .pt(px(6.0))
                    .text_size(px(11.0))
                    .text_color(rgb(text_2))
                    .child(self.t(K::OpenAIChartLineItems)),
            );
            let (shown, hidden) = detail_rows(&day.line_items);
            for item in shown {
                detail = detail.child(stat_row(
                    SharedString::from(item.name.clone()),
                    format_usd(item.cost_usd),
                ));
            }
            if hidden > 0 {
                detail = detail.child(api_note(
                    self.t(K::OpenAIChartMore)
                        .replace("{}", &hidden.to_string()),
                ));
            }
        }

        if !day.models.is_empty() {
            detail = detail.child(
                div()
                    .pt(px(6.0))
                    .text_size(px(11.0))
                    .text_color(rgb(text_2))
                    .child(self.t(K::OpenAIChartModels)),
            );
            let (shown, hidden) = detail_rows(&day.models);
            for model in shown {
                let value = format!(
                    "{} · {} {}",
                    compact(model.total_tokens as f64),
                    model.requests,
                    self.t(K::UsageSpendRequests)
                );
                detail = detail.child(stat_row(SharedString::from(model.name.clone()), value));
            }
            if hidden > 0 {
                detail = detail.child(api_note(
                    self.t(K::OpenAIChartMore)
                        .replace("{}", &hidden.to_string()),
                ));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(tabs)
            .child(bars)
            .child(footer)
            .child(api_note(self.t(K::OpenAIChartHint)))
            .child(detail)
    }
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
        let starts = [10_i64, 20, 30];
        assert_eq!(selected_index(&starts, None), Some(2));
        assert_eq!(selected_index(&starts, Some(20)), Some(1));
        assert_eq!(selected_index(&starts, Some(99)), Some(2));
        assert_eq!(selected_index(&[], None), None);
    }

    #[test]
    fn detail_rows_cap_at_five() {
        let items = [1, 2, 3, 4, 5, 6, 7];
        let (shown, hidden) = detail_rows(&items);
        assert_eq!((shown.len(), hidden), (5, 2));
        let (shown, hidden) = detail_rows(&items[..3]);
        assert_eq!((shown.len(), hidden), (3, 0));
    }

    #[test]
    fn utc_date_from_epoch() {
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(1_700_000_000), "2023-11-14");
        assert_eq!(utc_date(951_782_400), "2000-02-29");
    }
}
