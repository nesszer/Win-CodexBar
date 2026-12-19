//! Pace chart under an on-pace budget block (GPUI pace_chart.rs; Tauri PaceDetailsChart).

use codexbar::core::pace_budget::PaceChart;
use codexbar::locale::LocaleKey as K;
use rune::shape::{LineCap, Shape};
use rune::tok::TextStyle;
use rune::{Color, El, canvas_with, col, el, row, text};

use super::RESERVE;
use crate::settings::SettingsWin;
use crate::settings::ui;

const CHART_W: f32 = 300.0;
const CHART_H: f32 = 76.0;
const PAD: f32 = 4.0;
const DASHES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    start: [f32; 2],
    now: [f32; 2],
    reset_x: f32,
    zero_y: f32,
    full_y: f32,
    projected_y: f32,
}

fn x_at(percent: f64) -> f32 {
    PAD + percent.clamp(0.0, 100.0) as f32 / 100.0 * (CHART_W - 2.0 * PAD)
}

fn y_at(percent: f64) -> f32 {
    (CHART_H - PAD) - percent.clamp(0.0, 100.0) as f32 / 100.0 * (CHART_H - 2.0 * PAD)
}

fn geometry(chart: &PaceChart) -> Geometry {
    Geometry {
        start: [x_at(0.0), y_at(0.0)],
        now: [x_at(chart.elapsed_percent), y_at(chart.used_percent)],
        reset_x: x_at(100.0),
        zero_y: y_at(0.0),
        full_y: y_at(100.0),
        projected_y: y_at(chart.projected_percent),
    }
}

/// Each dash fills the first half of its slot, so dashes never touch.
fn dashed_segments(a: [f32; 2], b: [f32; 2]) -> Vec<([f32; 2], [f32; 2])> {
    let lerp = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let slot = 1.0 / DASHES as f32;
    (0..DASHES)
        .map(|i| {
            let from = i as f32 * slot;
            (lerp(from), lerp(from + slot / 2.0))
        })
        .collect()
}

fn legend_item(color: Color, label: String) -> El {
    row()
        .gap(4.0)
        .center_y()
        .child(el().size(8.0, 2.0).fill(color))
        .child(
            text(label)
                .font(TextStyle::new(9.0, 400.0))
                .color(ui::pal().text_2),
        )
}

pub fn pace_chart(s: &SettingsWin, chart: &PaceChart) -> El {
    let pal = ui::pal();
    let geo = geometry(chart);
    let accent = pal.accent;
    let text_2 = pal.text_2;
    let track = pal.track;
    let reserve = Color::srgb(RESERVE);
    let plot = canvas_with(move |_size, _scale| {
        let mut shape = Shape::new().line(
            geo.start,
            [geo.reset_x, geo.zero_y],
            1.0,
            LineCap::Butt,
            track,
        );
        for (a, b) in dashed_segments(geo.start, [geo.reset_x, geo.full_y]) {
            shape = shape.line(a, b, 1.5, LineCap::Butt, reserve);
        }
        shape = shape.line(geo.start, geo.now, 2.0, LineCap::Butt, accent);
        for (a, b) in dashed_segments(geo.now, [geo.reset_x, geo.projected_y]) {
            shape = shape.line(a, b, 1.5, LineCap::Butt, text_2);
        }
        let [dot_x, dot_y] = geo.now;
        shape.rounded_rect([dot_x - 3.0, dot_y - 3.0, 6.0, 6.0], 3.0, accent)
    })
    .size(CHART_W, CHART_H);
    let legend = row()
        .gap(10.0)
        .child(legend_item(accent, s.t(K::PaceChartLegendAverageSoFar)))
        .child(legend_item(reserve, s.t(K::PaceChartLegendIdealPace)))
        .child(legend_item(text_2, s.t(K::PaceChartLegendProjection)));
    col().gap(5.0).pt(2.0).child(plot).child(legend)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart(elapsed: f64, used: f64, projected: f64) -> PaceChart {
        PaceChart {
            elapsed_percent: elapsed,
            used_percent: used,
            projected_percent: projected,
        }
    }

    #[test]
    fn axes_keep_the_tauri_four_pixel_padding() {
        assert_eq!(x_at(0.0), 4.0);
        assert_eq!(x_at(100.0), 296.0);
        assert_eq!(y_at(0.0), 72.0);
        assert_eq!(y_at(100.0), 4.0);
    }

    #[test]
    fn axes_clamp_out_of_range_percentages() {
        assert_eq!(x_at(-5.0), x_at(0.0));
        assert_eq!(x_at(150.0), x_at(100.0));
        assert_eq!(y_at(120.0), y_at(100.0));
    }

    #[test]
    fn geometry_matches_tauri_points() {
        let g = geometry(&chart(50.0, 30.0, 60.0));
        assert_eq!(g.start, [4.0, 72.0]);
        assert_eq!(g.now[0], 150.0);
        assert!((g.now[1] - 51.6).abs() < 1e-3);
        assert_eq!(g.reset_x, 296.0);
        assert_eq!(g.full_y, 4.0);
        assert!((g.projected_y - 31.2).abs() < 1e-3);
    }

    #[test]
    fn dashes_stay_in_order_without_overlap() {
        let segments = dashed_segments([0.0, 0.0], [120.0, 0.0]);
        assert_eq!(segments.len(), DASHES);
        assert_eq!(segments[0].0, [0.0, 0.0]);
        for pair in segments.windows(2) {
            assert!(pair[0].1[0] <= pair[1].0[0]);
        }
        assert!(segments.last().is_some_and(|(_, end)| end[0] <= 120.0));
    }
}
