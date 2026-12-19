//! Quota burndown: remaining quota across the window against the ideal line.

use chrono::{DateTime, Local, Utc};
use codexbar::core::QuotaBurndownModel;
use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{Color, El, col, row, text};
use rune_kit::{Kit, LineChart};

use crate::settings::SettingsWin;
use crate::settings::ui;

const CHART_H: f32 = 76.0;
const DAY_SECS: i64 = 86_400;

/// Burndown group, or None when the model has no span or no samples.
pub fn group(s: &SettingsWin, model: &QuotaBurndownModel, k: &Kit) -> Option<El> {
    let span = (model.reset - model.start).num_seconds();
    if model.samples.is_empty() || span <= 0 {
        return None;
    }
    let labels: Vec<String> = model
        .samples
        .iter()
        .map(|sample| format_boundary(sample.captured_at, span))
        .collect();
    let remaining: Vec<f32> = model
        .samples
        .iter()
        .map(|x| x.remaining_percent as f32)
        .collect();
    let ideal: Vec<f32> = model
        .samples
        .iter()
        .map(|x| ideal_at(model, x.captured_at))
        .collect();
    let chart = LineChart::new("burndown")
        .labels(labels)
        .series_colored("ideal", ideal, Color::srgb(0x9c9c9c))
        .series_colored("remaining", remaining, Color::srgb(0x0a84ff))
        .range(0.0, 100.0)
        .height(CHART_H)
        .build(k);
    let muted = ui::pal().text_2;
    let bounds = row().gap(8.0).children(vec![
        text(format_boundary(model.start, span))
            .font(TextStyle::new(11.0, 400.0))
            .color(muted)
            .grow(1.0),
        text(format_boundary(model.reset, span))
            .font(TextStyle::new(11.0, 400.0))
            .color(muted),
    ]);
    let title = s.t(K::BurndownChartTitle);
    Some(ui::group(
        "burndown",
        Some(title.as_str()),
        vec![col().gap(6.0).children(vec![chart, bounds])],
        None,
    ))
}

/// Linear ideal remaining percent at `at`, between the model's two ideal points.
fn ideal_at(model: &QuotaBurndownModel, at: DateTime<Utc>) -> f32 {
    let total = (model.reset - model.start).num_milliseconds() as f64;
    let frac = if total > 0.0 {
        ((at - model.start).num_milliseconds() as f64 / total).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let [from, to] = &model.ideal;
    (from.remaining_percent + (to.remaining_percent - from.remaining_percent) * frac) as f32
}

/// Local clock time; the date is added when the window spans a day or more.
fn format_boundary(at: DateTime<Utc>, span_secs: i64) -> String {
    let local = at.with_timezone(&Local);
    if span_secs >= DAY_SECS {
        local.format("%a %b %-d %-I:%M %p").to_string()
    } else {
        local.format("%-I:%M %p").to_string()
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn boundary_adds_the_date_for_multi_day_spans() {
        let at = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        assert!(format_boundary(at, 2 * DAY_SECS).len() > format_boundary(at, 3600).len());
    }
}
