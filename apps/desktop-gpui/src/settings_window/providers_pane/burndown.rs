//! Tauri: components/QuotaBurndownChart.tsx. Draws the ideal line, the
//! sampled remaining-percent line and a dot at the latest sample, with the
//! start and reset times and a two-line caption underneath.
use super::*;
use chrono::{DateTime, Local, Utc};
use gpui::{Bounds, Hsla, Path, PathBuilder, Pixels, Point, canvas, point, px, rgb};

// Same geometry as the Tauri chart: a 300 x 76 box with 4 px padding.
const CHART_WIDTH: f32 = 300.0;
const CHART_HEIGHT: f32 = 76.0;
const CHART_PADDING: f32 = 4.0;
const PAD_X: f32 = CHART_PADDING / CHART_WIDTH;
const PAD_Y: f32 = CHART_PADDING / CHART_HEIGHT;
const IDEAL_DASHES: usize = 12;
const DAY_SECS: i64 = 86_400;
const DOT_RADIUS: f32 = 3.0;
const DOT_SIDES: usize = 12;

/// A point as fractions of the chart box: (x from left, y from top).
type Frac = (f32, f32);

/// Tauri `xFor`: time to a horizontal fraction of the box, clamped to the span.
fn x_fraction(t: DateTime<Utc>, start: DateTime<Utc>, end: DateTime<Utc>) -> f32 {
    let span = (end - start).num_milliseconds().max(1) as f64;
    let fraction = ((t - start).num_milliseconds() as f64 / span).clamp(0.0, 1.0) as f32;
    PAD_X + fraction * (1.0 - 2.0 * PAD_X)
}

/// Tauri `yFor`: remaining percent (0-100) to a vertical fraction from the top.
fn y_fraction(remaining: f64) -> f32 {
    let clamped = if remaining.is_nan() {
        0.0
    } else {
        remaining.clamp(0.0, 100.0) as f32
    };
    1.0 - PAD_Y - clamped / 100.0 * (1.0 - 2.0 * PAD_Y)
}

/// Tauri `formatBoundary`: time only, with the weekday and date when the span is a day or more.
fn format_boundary(at: DateTime<Utc>, span_secs: i64) -> String {
    let local = at.with_timezone(&Local);
    let time = local.format("%-I:%M %p").to_string();
    if span_secs >= DAY_SECS {
        format!("{} {}", local.format("%a %b %-d"), time)
    } else {
        time
    }
}

fn lerp(a: Frac, b: Frac, t: f32) -> Frac {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn to_point(bounds: Bounds<Pixels>, (fx, fy): Frac) -> Point<Pixels> {
    point(
        bounds.origin.x + bounds.size.width * fx,
        bounds.origin.y + bounds.size.height * fy,
    )
}

fn stroke_polyline(bounds: Bounds<Pixels>, points: &[Frac], width: Pixels) -> Option<Path> {
    let (first, rest) = points.split_first()?;
    let mut builder = PathBuilder::stroke(width);
    builder.move_to(to_point(bounds, *first));
    for p in rest {
        builder.line_to(to_point(bounds, *p));
    }
    builder.build().ok()
}

fn dot_path(bounds: Bounds<Pixels>, center: Frac) -> Option<Path> {
    let c = to_point(bounds, center);
    let mut builder = PathBuilder::fill();
    for i in 0..DOT_SIDES {
        let angle = std::f32::consts::TAU * i as f32 / DOT_SIDES as f32;
        let p = point(
            c.x + px(DOT_RADIUS * angle.cos()),
            c.y + px(DOT_RADIUS * angle.sin()),
        );
        if i == 0 {
            builder.move_to(p);
        } else {
            builder.line_to(p);
        }
    }
    builder.close();
    builder.build().ok()
}

impl SettingsView {
    pub(crate) fn prov_burndown(&self, id: ProviderId, _cx: &mut Context<Self>) -> Div {
        let Some(burndown) = crate::model::provider_detail(id.cli_name()).and_then(|d| d.burndown)
        else {
            return div().hidden();
        };
        let model = burndown.model;
        let (start, reset) = (model.start, model.reset);
        let Some(last) = model.samples.last().cloned() else {
            return div().hidden();
        };
        if reset <= start {
            return div().hidden();
        }
        let span_secs = (reset - start).num_seconds();
        let palette = crate::theme::current();

        let zero_y = y_fraction(0.0);
        let ideal_from: Frac = (
            x_fraction(model.ideal[0].captured_at, start, reset),
            y_fraction(model.ideal[0].remaining_percent),
        );
        let ideal_to: Frac = (
            x_fraction(model.ideal[1].captured_at, start, reset),
            y_fraction(model.ideal[1].remaining_percent),
        );
        let dash_segments: Vec<[Frac; 2]> = (0..IDEAL_DASHES)
            .map(|i| {
                let n = IDEAL_DASHES as f32;
                [
                    lerp(ideal_from, ideal_to, i as f32 / n),
                    lerp(ideal_from, ideal_to, (i as f32 + 0.5) / n),
                ]
            })
            .collect();
        let samples: Vec<Frac> = model
            .samples
            .iter()
            .map(|s| {
                (
                    x_fraction(s.captured_at, start, reset),
                    y_fraction(s.remaining_percent),
                )
            })
            .collect();
        let dot: Frac = (
            x_fraction(last.captured_at, start, reset),
            y_fraction(last.remaining_percent),
        );

        let grid_color = Hsla::from(rgb(palette.track));
        let ideal_color = Hsla::from(rgb(palette.text_2));
        let line_color = Hsla::from(rgb(palette.accent));

        let chart = canvas(
            move |bounds, _window, _cx| {
                let mut paths: Vec<(Path, Hsla)> = Vec::new();
                if let Some(p) =
                    stroke_polyline(bounds, &[(PAD_X, zero_y), (1.0 - PAD_X, zero_y)], px(1.0))
                {
                    paths.push((p, grid_color));
                }
                for segment in &dash_segments {
                    if let Some(p) = stroke_polyline(bounds, segment, px(1.0)) {
                        paths.push((p, ideal_color));
                    }
                }
                if let Some(p) = stroke_polyline(bounds, &samples, px(2.0)) {
                    paths.push((p, line_color));
                }
                if let Some(p) = dot_path(bounds, dot) {
                    paths.push((p, line_color));
                }
                paths
            },
            |_bounds, paths, window, _cx| {
                for (path, color) in paths {
                    window.paint_path(path, color);
                }
            },
        )
        .w_full()
        .h(px(CHART_HEIGHT));

        let capture_age = crate::model::relative_updated(
            Some(last.captured_at.timestamp() as f64),
            Utc::now().timestamp() as f64,
            self.lang(),
        );
        let caption_one = format!(
            "{}% {}",
            last.remaining_percent.round() as i64,
            self.t(K::PanelLeftSuffix)
        );
        let caption_two = format!("{} · {}", self.t(K::ClaudeSwapHistoricalUsage), capture_age);

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(chart)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(palette.text_2))
                    .child(format_boundary(start, span_secs))
                    .child(format_boundary(reset, span_secs)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text))
                    .child(caption_one),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text_2))
                    .child(caption_two),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    #[test]
    fn y_fraction_maps_top_bottom_and_clamps() {
        assert!((y_fraction(100.0) - PAD_Y).abs() < 1e-6);
        assert!((y_fraction(0.0) - (1.0 - PAD_Y)).abs() < 1e-6);
        assert_eq!(y_fraction(250.0), y_fraction(100.0));
        assert_eq!(y_fraction(-5.0), y_fraction(0.0));
        assert_eq!(y_fraction(f64::NAN), y_fraction(0.0));
    }

    #[test]
    fn x_fraction_maps_start_end_and_clamps() {
        let start = Utc.with_ymd_and_hms(2026, 12, 18, 0, 0, 0).unwrap();
        let end = start + Duration::hours(5);
        assert!((x_fraction(start, start, end) - PAD_X).abs() < 1e-6);
        assert!((x_fraction(end, start, end) - (1.0 - PAD_X)).abs() < 1e-6);
        assert_eq!(
            x_fraction(end + Duration::hours(1), start, end),
            x_fraction(end, start, end)
        );
    }

    #[test]
    fn boundary_has_date_only_for_day_or_longer_spans() {
        let at = Utc.with_ymd_and_hms(2026, 12, 18, 12, 0, 0).unwrap();
        assert!(!format_boundary(at, 18_000).contains("Dec"));
        assert!(format_boundary(at, 7 * DAY_SECS).contains("Dec"));
    }
}
