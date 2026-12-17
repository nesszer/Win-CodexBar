//! Activity: the "Token activity" grid under Usage & Spend.
//! Port of `apps/desktop-tauri/src/surfaces/settings/tabs/TokenActivityGrid.tsx`; the pure logic
//! (day series, merging, levels, scroll and tooltip geometry) lives in `activity/logic.rs`.
//!
//! Ported: the card and its header (title and summary line), the Daily / Weekly / Cumulative tabs,
//! the daily grid with month labels, the weekly and cumulative grids, Earlier/Later paging for both
//! grids, the legend and captions (with the Unavailable marker), hover tooltips, click to select a
//! day (click again to clear it), and the empty state.
//!
//! Not ported: keyboard grid navigation (arrows, Enter, Space), saving the mode in localStorage,
//! the native `<title>` tooltips and the aria live region, horizontal mouse-wheel scrolling (only
//! the Earlier/Later buttons), measuring the viewport (fixed at 509 px), and the CSS label widths
//! (approximated at 6.5 px per character).

mod logic;

use std::rc::Rc;

use super::breakdown::small_button;
use super::*;
use logic::{
    CELL_COUNT, DAY_COUNT, Source, SourceDay, WEEK_COUNT, WeekValue, build_series, cumulative,
    daily_level, day_key, grid_frame, latest_day, medium_date, merge_sources, month_label,
    month_markers, normalize_hidden, place_month_labels, scroll_nav, selection_after_activating,
    target_column, tooltip_center_x, tooltip_height, tooltip_origin_y, week_fill,
};

/// Width of the scrolling grid viewport, in px (the Tauri grid measures it; GPUI uses this fixed value).
const VIEWPORT: f32 = 509.0;
/// Height of the month-label row above the daily grid.
const DAILY_HEADER: f32 = 21.0;
const MONTH_LABEL_CHAR_WIDTH: f32 = 6.5;
/// Levels 0-4, dark theme (settings-layout.css `.token-activity__cell--l0..l4`).
const LEVEL_COLORS: [u32; 5] = [0x30353a, 0x347d4e, 0x43985d, 0x58b872, 0x7ddf96];
/// Unknown-total cells (`__gap-fill` and `__gap-stroke`).
const GAP_FILL: u32 = 0x282d34;
const GAP_STROKE: u32 = 0x8a959f;
/// `--panel-bg` (rgba(44, 44, 46, 0.95)).
const TOOLTIP_BG: u32 = 0x2c2c2ef2;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Daily,
    Weekly,
    Cumulative,
}

/// State kept in `SpendState.activity`.
#[derive(Default)]
pub(crate) struct ActivityState {
    mode: Mode,
    /// Flat cell index (column * 7 + row) under the pointer.
    hovered: Option<usize>,
    /// Selected day as `YYYY-MM-DD` (daily mode only).
    selected: Option<String>,
    /// Horizontal scroll offset in px; `None` pins the grid to the trailing edge (today).
    scroll: Option<f32>,
}

fn color(v: u32) -> Hsla {
    rgb(v).into()
}

fn source_from_json(source: &Value) -> Source {
    Source {
        provider_id: string(source, "providerId").to_string(),
        days: array(source, "days")
            .iter()
            .map(|day| SourceDay {
                day: string(day, "day").to_string(),
                total_tokens: num(day, "totalTokens"),
                is_scanned: day
                    .get("isScanned")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
            .collect(),
    }
}

fn tooltip_box(title: String, subtitle: String, height: f32) -> Div {
    div()
        .absolute()
        .w(px(TOOLTIP_WIDTH_PX))
        .h(px(height))
        .px(px(8.0))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(1.0))
        .rounded(px(7.0))
        .bg(gpui::rgba(TOOLTIP_BG))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT))
                .child(SharedString::from(title)),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(caption_color())
                .child(SharedString::from(subtitle)),
        )
}

const TOOLTIP_WIDTH_PX: f32 = 148.0;

fn gap_swatch() -> Div {
    div()
        .size_2p5()
        .rounded(px(2.0))
        .border_1()
        .border_color(color(GAP_STROKE))
        .bg(color(GAP_FILL))
}

fn level_swatch(level: u32) -> Div {
    div().size_2p5().rounded(px(2.0)).bg(color(level))
}

impl SettingsView {
    pub(crate) fn token_activity(&self, summary: &Value, cx: &mut Context<Self>) -> Div {
        if !self.tracking() {
            return div();
        }
        let sources: Vec<Source> = array(summary, "tokenActivity")
            .iter()
            .map(source_from_json)
            .collect();
        let hidden = normalize_hidden(&self.settings.spend_dashboard_hidden_source_ids);
        let merged = merge_sources(&sources, &hidden);
        let Some(today) = latest_day(&merged) else {
            return div();
        };
        let series = Rc::new(build_series(&merged, today));
        let state = &self.spend.activity;
        let mode = state.mode;
        let hovered = state.hovered;
        let selected = state.selected.clone();

        let total = series.total();
        let unknown = series.has_unknown_coverage();
        let has_activity = total > 0;
        let coverage = format!(
            "{}: {} / {}",
            self.t(K::TokenActivityCoverage),
            series.covered_day_count(),
            series.visible_day_count()
        );
        let summary_text = match (has_activity, unknown) {
            (true, true) => Some(format!(
                "{} · {}",
                format_compact(Some(total as f64)),
                coverage
            )),
            (true, false) => Some(format!(
                "{} {}",
                format_compact(Some(total as f64)),
                self.t(K::TokenActivityInLastYear)
            )),
            (false, true) => Some(format!(
                "{} · {}",
                self.t(K::TokenActivityUnavailable),
                coverage
            )),
            (false, false) => None,
        };

        let frame = grid_frame(VIEWPORT);
        let nav = scroll_nav(frame.width, VIEWPORT, state.scroll);
        let offset = nav.bounded;
        let pitch = frame.pitch;
        let inset = (pitch - frame.cell) / 2.0;
        let header_h = if mode == Mode::Daily {
            DAILY_HEADER
        } else {
            0.0
        };
        let grid_h = header_h + frame.height;

        let values: Vec<WeekValue> = match mode {
            Mode::Daily => Vec::new(),
            Mode::Weekly => series.weekly(),
            Mode::Cumulative => cumulative(&series.weekly()),
        };
        let column_visible =
            |c: usize| (0..DAY_COUNT).any(|r| series.is_visible(c * DAY_COUNT + r));
        let max_daily = (0..CELL_COUNT)
            .filter(|&i| series.is_visible(i) && series.cells[i].is_covered)
            .map(|i| series.cells[i].daily)
            .max()
            .unwrap_or(0);
        let max_week = values
            .iter()
            .filter(|v| v.is_covered)
            .map(|v| v.value)
            .max()
            .unwrap_or(0);

        // (flat index, x, y, covered, level) for every cell drawn in the grid.
        let mut placements: Vec<(usize, f32, f32, bool, usize)> = Vec::new();
        match mode {
            Mode::Daily => {
                for i in (0..CELL_COUNT).filter(|&i| series.is_visible(i)) {
                    let cell = &series.cells[i];
                    let level = if cell.is_covered {
                        daily_level(cell.daily, max_daily)
                    } else {
                        0
                    };
                    let x = (i / DAY_COUNT) as f32 * pitch + inset;
                    let y = header_h + (i % DAY_COUNT) as f32 * pitch + inset;
                    placements.push((i, x, y, cell.is_covered, level));
                }
            }
            Mode::Weekly | Mode::Cumulative => {
                for c in (0..WEEK_COUNT).filter(|&c| column_visible(c)) {
                    let Some(value) = values.get(c) else { continue };
                    let filled = week_fill(value.value, max_week);
                    for r in 0..DAY_COUNT {
                        let level = if value.is_covered && r >= DAY_COUNT.saturating_sub(filled) {
                            2
                        } else {
                            0
                        };
                        let x = c as f32 * pitch + inset;
                        let y = r as f32 * pitch + inset;
                        placements.push((c * DAY_COUNT + r, x, y, value.is_covered, level));
                    }
                }
            }
        }

        let mut month_els = Vec::new();
        if mode == Mode::Daily {
            let markers = month_markers(&series, month_label);
            let offsets: Vec<f32> = markers.iter().map(|(c, _)| *c as f32 * pitch).collect();
            let widths: Vec<f32> = markers
                .iter()
                .map(|(_, label)| label.chars().count() as f32 * MONTH_LABEL_CHAR_WIDTH)
                .collect();
            let xs = place_month_labels(&offsets, &widths, frame.width);
            for ((_, label), x) in markers.into_iter().zip(xs) {
                month_els.push(
                    div()
                        .absolute()
                        .top(px(0.0))
                        .left(px(x))
                        .text_size(px(12.0))
                        .text_color(caption_color())
                        .whitespace_nowrap()
                        .child(SharedString::from(label)),
                );
            }
        }

        let mut cell_els = Vec::new();
        for (i, x, y, covered, level) in placements {
            let (fill, stroke) = if covered {
                (LEVEL_COLORS[level], LEVEL_COLORS[level])
            } else {
                (GAP_FILL, GAP_STROKE)
            };
            let is_selected = mode == Mode::Daily
                && covered
                && selected.as_deref() == Some(day_key(series.day(i)).as_str());
            let border: Hsla = if is_selected {
                color(TEXT)
            } else if hovered == Some(i) {
                white(0.5)
            } else {
                color(stroke)
            };
            let mut cell = div()
                .id(("activity-cell", i))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(frame.cell))
                .h(px(frame.cell))
                .rounded(px(2.0))
                .border_1()
                .border_color(border)
                .bg(color(fill))
                .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                    if this.spend.activity.hovered != Some(i) {
                        this.spend.activity.hovered = Some(i);
                        cx.notify();
                    }
                }));
            if mode == Mode::Daily && covered {
                let series = series.clone();
                cell = cell.on_click(cx.listener(move |this, _, _, cx| {
                    let next = selection_after_activating(
                        &series,
                        i,
                        this.spend.activity.selected.as_deref(),
                    );
                    if let Some(next) = next {
                        this.spend.activity.selected = next;
                        cx.notify();
                    }
                }));
            }
            cell_els.push(cell);
        }

        let tooltip = hovered.and_then(|h| {
            let col = h / DAY_COUNT;
            let (title, subtitle) = match mode {
                Mode::Daily => {
                    if !series.is_visible(h) {
                        return None;
                    }
                    let cell = &series.cells[h];
                    let title = if cell.is_covered {
                        format_compact(Some(cell.daily as f64))
                    } else {
                        self.t(K::TokenActivityUnavailable).to_string()
                    };
                    (title, medium_date(series.day(h)))
                }
                Mode::Weekly | Mode::Cumulative => {
                    if !column_visible(col) {
                        return None;
                    }
                    let value = values.get(col)?;
                    let title = if value.is_covered {
                        format_compact(Some(value.value as f64))
                    } else {
                        self.t(K::TokenActivityUnavailable).to_string()
                    };
                    (title, medium_date(series.week_start(col)))
                }
            };
            let anchor_x = col as f32 * pitch + pitch / 2.0;
            let anchor_y = (h % DAY_COUNT) as f32 * pitch + pitch / 2.0;
            let height = tooltip_height(frame.height);
            let center = tooltip_center_x(
                anchor_x,
                TOOLTIP_WIDTH_PX,
                frame.width,
                offset,
                offset + VIEWPORT,
            );
            let top = tooltip_origin_y(anchor_y, height, frame.height);
            Some(
                tooltip_box(title, subtitle, height)
                    .left(px(center - TOOLTIP_WIDTH_PX / 2.0))
                    .top(px(header_h + top)),
            )
        });

        let inner = div()
            .absolute()
            .top(px(0.0))
            .left(px(-offset))
            .w(px(frame.width))
            .h(px(grid_h))
            .children(month_els)
            .children(cell_els)
            .children(tooltip);
        let scroller = div()
            .id("activity-scroller")
            .relative()
            .w(px(VIEWPORT))
            .h(px(grid_h))
            .overflow_hidden()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.spend.activity.hovered.is_some() {
                    this.spend.activity.hovered = None;
                    cx.notify();
                }
            }))
            .child(inner);

        let mut earlier = small_button(
            "activity-earlier",
            format!("‹ {}", self.t(K::TokenActivityEarlier)),
        )
        .when(!nav.can_earlier, |d| d.opacity(0.4));
        if nav.can_earlier {
            earlier = earlier.on_click(cx.listener(|this, _, _, cx| this.page_activity(true, cx)));
        }
        let mut later = small_button(
            "activity-later",
            format!("{} ›", self.t(K::TokenActivityLater)),
        )
        .when(!nav.can_later, |d| d.opacity(0.4));
        if nav.can_later {
            later = later.on_click(cx.listener(|this, _, _, cx| this.page_activity(false, cx)));
        }
        let nav_row = div()
            .mt(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .child(earlier)
            .child(later);

        let legend = match mode {
            Mode::Daily => {
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(13.0))
                    .text_color(caption_color())
                    .child(self.t(K::TokenActivityLess));
                for level in LEVEL_COLORS {
                    row = row.child(level_swatch(level));
                }
                row = row.child(self.t(K::TokenActivityMore));
                if unknown {
                    row = row
                        .child(gap_swatch().ml(px(6.0)))
                        .child(self.t(K::TokenActivityUnavailable));
                }
                row
            }
            Mode::Weekly | Mode::Cumulative => {
                let (text, show_gap) = if mode == Mode::Weekly {
                    let gap = (0..WEEK_COUNT)
                        .any(|c| column_visible(c) && values.get(c).is_some_and(|v| !v.is_covered));
                    (self.t(K::TokenActivityEachColumnWeek), gap)
                } else {
                    (self.t(K::TokenActivityRunningTotal), unknown)
                };
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(13.0))
                    .text_color(caption_color())
                    .child(text);
                if show_gap {
                    row = row
                        .child(gap_swatch().ml(px(6.0)))
                        .child(self.t(K::TokenActivityUnavailable));
                }
                row
            }
        };

        let mut header_left = div().flex().flex_col().gap(px(2.0)).child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight(600.0))
                .text_color(rgb(TEXT))
                .child(self.t(K::TokenActivityTitle)),
        );
        if let Some(text) = summary_text {
            header_left = header_left.child(Self::caption(text));
        }
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(header_left)
            .child(self.mode_tabs(cx));

        let body = if has_activity || unknown {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(scroller)
                .child(nav_row)
                .child(legend)
        } else {
            div().child(Self::caption(self.t(K::TokenActivityNoActivity)))
        };

        div()
            .mt(px(28.0))
            .p(px(12.0))
            .bg(white(0.05))
            .border_1()
            .border_color(white(0.08))
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(header)
            .child(body)
    }

    fn mode_tabs(&self, cx: &mut Context<Self>) -> Div {
        let active = self.spend.activity.mode;
        let tabs = [
            (Mode::Daily, K::TokenActivityDaily),
            (Mode::Weekly, K::TokenActivityWeekly),
            (Mode::Cumulative, K::TokenActivityCumulative),
        ];
        let mut bar = div()
            .h(px(30.0))
            .p(px(2.0))
            .gap(px(2.0))
            .flex()
            .bg(white(0.03))
            .border_1()
            .border_color(white(0.06))
            .rounded(px(8.0));
        for (i, (mode, key)) in tabs.into_iter().enumerate() {
            let is_active = mode == active;
            bar = bar.child(
                div()
                    .id(("activity-mode", i))
                    .w(px(84.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_size(px(13.0))
                    .text_color(if is_active {
                        color(TEXT)
                    } else {
                        caption_color()
                    })
                    .when(is_active, |d| d.bg(white(0.06)))
                    .child(self.t(key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.spend.activity.mode = mode;
                        this.spend.activity.hovered = None;
                        cx.notify();
                    })),
            );
        }
        bar
    }

    /// Earlier / Later: move the viewport one page, as `targetColumn` does in Tauri.
    fn page_activity(&mut self, earlier: bool, cx: &mut Context<Self>) {
        let frame = grid_frame(VIEWPORT);
        let nav = scroll_nav(frame.width, VIEWPORT, self.spend.activity.scroll);
        let column = target_column(frame.width, VIEWPORT, nav.bounded, earlier);
        self.spend.activity.scroll = Some((column as f32 * frame.pitch).min(nav.max_offset));
        cx.notify();
    }
}
