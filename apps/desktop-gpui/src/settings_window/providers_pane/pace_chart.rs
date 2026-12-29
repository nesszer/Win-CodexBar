//! Tauri: components/PaceDetailsChart.tsx. A 300 x 76 box under each on-pace budget block: the grid, the ideal
//! line (dashed), the average-so-far line from the start to now, the projection from now to the reset (dashed) and
//! a dot at now, with a three-item legend. The points come from codexbar's pace_chart; the geometry (4 px padding,
//! 0 at the bottom) matches Tauri. Drawn with gpui canvas like burndown.rs.
use super::*;
use codexbar::core::pace_budget::PaceChart;
use gpui::{Bounds, Hsla, Path, PathBuilder, Pixels, Point, canvas, point, px, rgb};

// Same geometry as the Tauri chart: a 300 x 76 box with 4 px padding.
const CHART_WIDTH: f32 = 300.0;
pub(super) const CHART_HEIGHT: f32 = 76.0;
const CHART_PADDING: f32 = 4.0;
pub(super) const PAD_X: f32 = CHART_PADDING / CHART_WIDTH;
pub(super) const PAD_Y: f32 = CHART_PADDING / CHART_HEIGHT;
const DASHES: usize = 12;
const DOT_RADIUS: f32 = 3.0;
const DOT_SIDES: usize = 12;

/// A point as fractions of the chart box: (x from left, y from top).
pub(super) type Frac = (f32, f32);

/// Tauri `chartX`: a percentage of the window to a horizontal fraction of the box.
fn x_fraction(percent: f64) -> f32 {
    PAD_X + (percent.clamp(0.0, 100.0) as f32 / 100.0) * (1.0 - 2.0 * PAD_X)
}

/// Tauri `chartY`: a percentage (0 at the bottom, 100 at the top) to a vertical fraction from the top.
fn y_fraction(percent: f64) -> f32 {
    1.0 - PAD_Y - (percent.clamp(0.0, 100.0) as f32 / 100.0) * (1.0 - 2.0 * PAD_Y)
}

/// Every line the chart draws, as fractions of the box.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ChartGeometry {
    /// Tauri grid: the 0% baseline from the start to the reset.
    grid: [Frac; 2],
    /// Tauri ideal line: 0% at the start to 100% at the reset.
    ideal: [Frac; 2],
    /// Tauri actual line: the average so far, from the start to now.
    actual: [Frac; 2],
    /// Tauri projection: from now to the projected usage at the reset.
    projection: [Frac; 2],
    /// The dot at now.
    now: Frac,
}

fn chart_geometry(chart: &PaceChart) -> ChartGeometry {
    let start: Frac = (x_fraction(0.0), y_fraction(0.0));
    let now: Frac = (
        x_fraction(chart.elapsed_percent),
        y_fraction(chart.used_percent),
    );
    let reset_x = x_fraction(100.0);
    ChartGeometry {
        grid: [start, (reset_x, y_fraction(0.0))],
        ideal: [start, (reset_x, y_fraction(100.0))],
        actual: [start, now],
        projection: [now, (reset_x, y_fraction(chart.projected_percent))],
        now,
    }
}

fn lerp(a: Frac, b: Frac, t: f32) -> Frac {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// Splits a line into short segments, drawn with gaps to look dashed (as burndown.rs does).
pub(super) fn dashed_segments(line: [Frac; 2]) -> Vec<[Frac; 2]> {
    (0..DASHES)
        .map(|i| {
            let n = DASHES as f32;
            [
                lerp(line[0], line[1], i as f32 / n),
                lerp(line[0], line[1], (i as f32 + 0.5) / n),
            ]
        })
        .collect()
}

fn to_point(bounds: Bounds<Pixels>, (fx, fy): Frac) -> Point<Pixels> {
    point(
        bounds.origin.x + bounds.size.width * fx,
        bounds.origin.y + bounds.size.height * fy,
    )
}

pub(super) fn stroke_polyline(
    bounds: Bounds<Pixels>,
    points: &[Frac],
    width: Pixels,
) -> Option<Path> {
    let (first, rest) = points.split_first()?;
    let mut builder = PathBuilder::stroke(width);
    builder.move_to(to_point(bounds, *first));
    for p in rest {
        builder.line_to(to_point(bounds, *p));
    }
    builder.build().ok()
}

pub(super) fn dot_path(bounds: Bounds<Pixels>, center: Frac) -> Option<Path> {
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

/// One legend entry: an 8 x 2 px swatch in the line's colour, then its label.
fn legend_item(color: u32, label: SharedString) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(div().w(px(8.0)).h(px(2.0)).bg(rgb(color)))
        .child(label)
}

impl SettingsView {
    /// Tauri PaceDetailsChart: the chart for one window's pace, drawn under its budget block.
    pub(crate) fn prov_pace_chart(&self, chart: &PaceChart) -> Div {
        let palette = crate::theme::current();
        let geometry = chart_geometry(chart);

        let grid_color = Hsla::from(rgb(palette.track));
        // Tauri draws the ideal line in --chart-credits-fg (green). The palette has no such token, so the
        // closest existing green (reserve) is used.
        let ideal_color = Hsla::from(rgb(palette.reserve));
        let projection_color = Hsla::from(rgb(palette.text_2));
        let line_color = Hsla::from(rgb(palette.accent));

        let canvas_el = canvas(
            move |bounds, _window, _cx| {
                let mut paths: Vec<(Path, Hsla)> = Vec::new();
                if let Some(p) = stroke_polyline(bounds, &geometry.grid, px(1.0)) {
                    paths.push((p, grid_color));
                }
                for segment in dashed_segments(geometry.ideal) {
                    if let Some(p) = stroke_polyline(bounds, &segment, px(1.5)) {
                        paths.push((p, ideal_color));
                    }
                }
                if let Some(p) = stroke_polyline(bounds, &geometry.actual, px(2.0)) {
                    paths.push((p, line_color));
                }
                for segment in dashed_segments(geometry.projection) {
                    if let Some(p) = stroke_polyline(bounds, &segment, px(1.5)) {
                        paths.push((p, projection_color));
                    }
                }
                if let Some(p) = dot_path(bounds, geometry.now) {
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

        let legend = div()
            .flex()
            .gap(px(10.0))
            .text_size(px(9.0))
            .text_color(rgb(palette.text_2))
            .child(legend_item(
                palette.accent,
                self.t(K::PaceChartLegendAverageSoFar),
            ))
            .child(legend_item(
                palette.reserve,
                self.t(K::PaceChartLegendIdealPace),
            ))
            .child(legend_item(
                palette.text_2,
                self.t(K::PaceChartLegendProjection),
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .pt(px(2.0))
            .child(canvas_el)
            .child(legend)
    }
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
        assert!((x_fraction(0.0) * 300.0 - 4.0).abs() < 1e-3);
        assert!(((1.0 - x_fraction(100.0)) * 300.0 - 4.0).abs() < 1e-3);
        assert!((y_fraction(100.0) * 76.0 - 4.0).abs() < 1e-3);
        assert!(((1.0 - y_fraction(0.0)) * 76.0 - 4.0).abs() < 1e-3);
    }

    #[test]
    fn axes_clamp_out_of_range_percentages() {
        assert_eq!(x_fraction(-5.0), x_fraction(0.0));
        assert_eq!(x_fraction(250.0), x_fraction(100.0));
        assert_eq!(y_fraction(-5.0), y_fraction(0.0));
        assert_eq!(y_fraction(250.0), y_fraction(100.0));
    }

    #[test]
    fn geometry_matches_tauri_points() {
        let g = chart_geometry(&chart(50.0, 30.0, 60.0));
        assert_eq!(g.actual[0], (x_fraction(0.0), y_fraction(0.0)));
        assert_eq!(g.now, (x_fraction(50.0), y_fraction(30.0)));
        assert_eq!(g.actual[1], g.now);
        assert_eq!(g.projection[0], g.now);
        assert_eq!(g.projection[1], (x_fraction(100.0), y_fraction(60.0)));
        assert_eq!(g.ideal[1], (x_fraction(100.0), y_fraction(100.0)));
        assert_eq!(g.grid[1], (x_fraction(100.0), y_fraction(0.0)));
    }

    #[test]
    fn dashes_cover_the_whole_line_without_overlap() {
        let segments = dashed_segments([(0.0, 0.0), (1.0, 0.0)]);
        assert_eq!(segments.len(), DASHES);
        assert_eq!(segments[0][0], (0.0, 0.0));
        let last = segments[DASHES - 1];
        assert!((last[1].0 - (1.0 - 0.5 / DASHES as f32)).abs() < 1e-6);
    }
}
