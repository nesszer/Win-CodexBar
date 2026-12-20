//! Activity: the "Token activity" grid under Usage & Spend.
//! Port of `apps/desktop-tauri/src/surfaces/settings/tabs/TokenActivityGrid.tsx`; the pure logic
//! (day series, merging, levels, scroll and tooltip geometry) lives in `activity/logic.rs`.
//!
//! Ported: the card and its header (title and summary line), the Daily / Weekly / Cumulative tabs,
//! the daily grid with month labels, the weekly and cumulative grids, Earlier/Later paging for both
//! grids, the legend and captions (with the Unavailable marker), hover tooltips, click to select a
//! day (click again to clear it), the empty state, keyboard grid navigation in Daily mode (arrows
//! move the highlight and scroll it into view, Home and End jump to the first and last day; Enter or Space selects it), horizontal mouse-wheel
//! scrolling (a horizontal wheel, or shift + wheel), and a viewport width measured from the scroller.
//!
//! The mode is saved in the `spend_activity_view_mode` settings field (Tauri: localStorage
//! `codexbar.spendActivityViewMode`) and read back on open.
//!
//! Not ported: the aria live region, and the CSS label widths (approximated at
//! 6.5 px per character). The keyboard highlight is not cleared when focus leaves the grid.

mod logic;

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use super::breakdown::small_button;
use super::*;
use logic::{
    CELL_COUNT, DAY_COUNT, Source, SourceDay, WEEK_COUNT, WeekValue, build_series, cumulative,
    daily_level, day_key, grid_frame, latest_day, medium_date, merge_sources, month_label,
    month_markers, normalize_hidden, place_month_labels, scroll_nav, selection_after_activating,
    target_column, tooltip_center_x, tooltip_height, tooltip_origin_y, week_fill,
};

/// Fallback grid viewport width in px, used until the scroller has been measured (first paint).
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

/// The saved settings string for a mode (the same values as the Tauri localStorage key).
pub(crate) fn mode_setting(mode: Mode) -> &'static str {
    match mode {
        Mode::Daily => "daily",
        Mode::Weekly => "weekly",
        Mode::Cumulative => "cumulative",
    }
}

/// The mode for a saved settings string; unknown values show Daily.
pub(crate) fn mode_from_setting(value: &str) -> Mode {
    match value {
        "weekly" => Mode::Weekly,
        "cumulative" => Mode::Cumulative,
        _ => Mode::Daily,
    }
}

/// State kept in `SpendState.activity`.
#[derive(Default)]
pub(crate) struct ActivityState {
    /// Flat cell index (column * 7 + row) under the pointer.
    hovered: Option<usize>,
    /// Selected day as `YYYY-MM-DD` (daily mode only).
    selected: Option<String>,
    /// Horizontal scroll offset in px; `None` pins the grid to the trailing edge (today).
    scroll: Option<f32>,
    /// Keyboard-highlighted cell (Daily mode only).
    keyboard: Option<usize>,
    /// Focus handle for the scroller, created on first render.
    focus: OnceCell<gpui::FocusHandle>,
    /// Measured scroller width in px (0 until the first paint).
    width: Rc<Cell<f32>>,
}

#[cfg(test)]
impl ActivityState {
    pub(crate) fn keyboard_for_test(&self) -> Option<usize> {
        self.keyboard
    }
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
                .text_color(rgb(crate::theme::current().text))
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
    /// The mode shown on the card, read from the saved settings.
    fn activity_mode(&self) -> Mode {
        mode_from_setting(&self.settings.spend_activity_view_mode)
    }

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
        let mode = self.activity_mode();
        let viewport = viewport_px(state);
        let keyboard = if mode == Mode::Daily {
            state.keyboard
        } else {
            None
        };
        let focus = state
            .focus
            .get_or_init(|| cx.focus_handle().tab_stop(true))
            .clone();
        let hovered = state.hovered.or(keyboard);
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

        let frame = grid_frame(viewport);
        let nav = scroll_nav(frame.width, viewport, state.scroll);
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
                color(crate::theme::current().text)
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
                let label = format!(
                    "{}: {}",
                    medium_date(series.day(i)),
                    format_compact(Some(series.cells[i].daily as f64))
                );
                cell = cell
                    .role(Role::Button)
                    .aria_label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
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
                offset + viewport,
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
        let key_series = series.clone();
        let (key_pitch, key_viewport, key_content) = (pitch, viewport, frame.width);
        let width_probe = state.width.clone();
        let probe = gpui::canvas(
            move |bounds, window, _| {
                let measured = f32::from(bounds.size.width);
                if width_probe.get() != measured {
                    width_probe.set(measured);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .w(gpui::relative(1.0))
        .h(gpui::relative(1.0));
        let scroller = div()
            .id("activity-scroller")
            .relative()
            .w(gpui::relative(1.0))
            .h(px(grid_h))
            .overflow_hidden()
            .track_focus(&focus)
            .focus_ring(crate::theme::current().accent)
            .role(Role::Grid)
            .aria_label(self.t(K::TokenActivityTitle))
            .on_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, _, cx| {
                let keys = &ev.keystroke;
                if keys.modifiers.control || keys.modifiers.alt || keys.modifiers.platform {
                    return;
                }
                if this.activity_mode() != Mode::Daily {
                    return;
                }
                let activity = &mut this.spend.activity;
                let key = keys.key.as_str();
                if matches!(key, "enter" | "space" | " ") {
                    if let Some(index) = activity.keyboard
                        && let Some(next) = selection_after_activating(
                            &key_series,
                            index,
                            activity.selected.as_deref(),
                        )
                    {
                        activity.selected = next;
                        cx.notify();
                    }
                    return;
                }
                let bounded = scroll_nav(key_content, key_viewport, activity.scroll).bounded;
                let current = activity
                    .keyboard
                    .unwrap_or_else(|| last_visible_index(bounded, key_viewport, key_pitch));
                let next = match key {
                    "home" => (0..CELL_COUNT).find(|&i| key_series.is_visible(i)),
                    "end" => (0..CELL_COUNT).rev().find(|&i| key_series.is_visible(i)),
                    _ => navigation_candidate(current, key),
                };
                let Some(next) = next else {
                    return;
                };
                if !key_series.is_visible(next) {
                    return;
                }
                activity.keyboard = Some(next);
                activity.hovered = None;
                if let Some(reveal) =
                    reveal_offset(next / DAY_COUNT, key_pitch, key_viewport, bounded)
                {
                    activity.scroll = Some(reveal);
                }
                cx.notify();
            }))
            .on_scroll(cx.listener(move |this, ev: &gpui::ScrollEvent, _, cx| {
                let delta = ev.delta.pixel_delta(px(16.0));
                let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
                let amount = if dx != 0.0 {
                    dx
                } else if ev.modifiers.shift {
                    dy
                } else {
                    return;
                };
                let max = (key_content - key_viewport).max(0.0);
                let current =
                    scroll_nav(key_content, key_viewport, this.spend.activity.scroll).bounded;
                let next = wheel_offset(current, amount, max);
                if (next - current).abs() > 0.01 {
                    this.spend.activity.scroll = Some(next);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.spend.activity.hovered.is_some() {
                    this.spend.activity.hovered = None;
                    cx.notify();
                }
            }))
            .child(inner)
            .child(probe);

        let mut earlier = small_button(
            "activity-earlier",
            format!("‹ {}", self.t(K::TokenActivityEarlier)),
        )
        .focus_ring(crate::theme::current().accent)
        .when(!nav.can_earlier, |d| d.opacity(0.4));
        if nav.can_earlier {
            earlier = earlier.on_click(cx.listener(|this, _, _, cx| this.page_activity(true, cx)));
        }
        let mut later = small_button(
            "activity-later",
            format!("{} ›", self.t(K::TokenActivityLater)),
        )
        .focus_ring(crate::theme::current().accent)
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
                .text_color(rgb(crate::theme::current().text))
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
        let active = self.activity_mode();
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
            let label = self.t(key);
            bar = bar.child(
                div()
                    .id(("activity-mode", i))
                    .focus_ring(crate::theme::current().accent)
                    .w(px(84.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_size(px(13.0))
                    .text_color(if is_active {
                        color(crate::theme::current().text)
                    } else {
                        caption_color()
                    })
                    .when(is_active, |d| d.bg(white(0.06)))
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(is_active)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update(cx, |s| {
                            s.spend_activity_view_mode = mode_setting(mode).to_string()
                        });
                        this.spend.activity.keyboard = None;
                        this.spend.activity.hovered = None;
                        cx.notify();
                    })),
            );
        }
        bar
    }

    /// Earlier / Later: move the viewport one page, as `targetColumn` does in Tauri.
    fn page_activity(&mut self, earlier: bool, cx: &mut Context<Self>) {
        let viewport = viewport_px(&self.spend.activity);
        let frame = grid_frame(viewport);
        let nav = scroll_nav(frame.width, viewport, self.spend.activity.scroll);
        let column = target_column(frame.width, viewport, nav.bounded, earlier);
        self.spend.activity.scroll = Some((column as f32 * frame.pitch).min(nav.max_offset));
        cx.notify();
    }
}

/// Viewport width in px: the measured scroller width, or `VIEWPORT` before the first paint.
fn viewport_px(state: &ActivityState) -> f32 {
    let measured = state.width.get();
    if measured > 0.0 { measured } else { VIEWPORT }
}

/// Keyboard move on the daily grid: up and down within a column, left and right by one week.
fn navigation_candidate(current: usize, key: &str) -> Option<usize> {
    let row = current % DAY_COUNT;
    let col = current / DAY_COUNT;
    match key {
        "up" if row > 0 => Some(current - 1),
        "down" if row + 1 < DAY_COUNT => Some(current + 1),
        "left" if col > 0 => Some(current - DAY_COUNT),
        "right" if col + 1 < WEEK_COUNT => Some(current + DAY_COUNT),
        _ => None,
    }
}

/// Scroll offset that brings `column` fully into view, or None when it already is.
fn reveal_offset(column: usize, pitch: f32, viewport: f32, offset: f32) -> Option<f32> {
    let left = column as f32 * pitch;
    let right = left + pitch;
    if left < offset {
        Some(left)
    } else if right > offset + viewport {
        Some((right - viewport).max(0.0))
    } else {
        None
    }
}

/// Wheel scroll: move the offset by `delta` px (a negative delta scrolls toward later weeks), clamped to 0..=max.
fn wheel_offset(offset: f32, delta: f32, max: f32) -> f32 {
    (offset - delta).clamp(0.0, max.max(0.0))
}

/// Default keyboard start: the last row of the last column under the viewport.
fn last_visible_index(offset: f32, viewport: f32, pitch: f32) -> usize {
    let col = (((offset + viewport) / pitch).ceil().max(1.0) as usize - 1).min(WEEK_COUNT - 1);
    col * DAY_COUNT + DAY_COUNT - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_mode_round_trips() {
        for mode in [Mode::Daily, Mode::Weekly, Mode::Cumulative] {
            assert!(mode_from_setting(mode_setting(mode)) == mode);
        }
        assert!(mode_from_setting("bogus") == Mode::Daily);
    }

    #[test]
    fn navigation_stays_on_the_grid() {
        assert_eq!(navigation_candidate(0, "up"), None);
        assert_eq!(navigation_candidate(0, "down"), Some(1));
        assert_eq!(navigation_candidate(0, "left"), None);
        assert_eq!(navigation_candidate(0, "right"), Some(DAY_COUNT));
        assert_eq!(navigation_candidate(0, "enter"), None);
        let last = CELL_COUNT - 1;
        assert_eq!(navigation_candidate(last, "down"), None);
        assert_eq!(navigation_candidate(last, "right"), None);
        assert_eq!(navigation_candidate(last, "up"), Some(last - 1));
    }

    #[test]
    fn reveal_moves_the_viewport_only_when_needed() {
        // pitch 10, viewport 50: columns 0..=4 fit at offset 0.
        assert_eq!(reveal_offset(4, 10.0, 50.0, 0.0), None);
        assert_eq!(reveal_offset(5, 10.0, 50.0, 0.0), Some(10.0));
        assert_eq!(reveal_offset(1, 10.0, 50.0, 20.0), Some(10.0));
    }

    #[test]
    fn wheel_offset_is_clamped() {
        assert_eq!(wheel_offset(0.0, -30.0, 100.0), 30.0);
        assert_eq!(wheel_offset(90.0, -30.0, 100.0), 100.0);
        assert_eq!(wheel_offset(10.0, 30.0, 100.0), 0.0);
        assert_eq!(wheel_offset(5.0, 0.0, -1.0), 0.0);
    }

    #[test]
    fn last_visible_index_is_on_last_row() {
        assert_eq!(
            last_visible_index(0.0, 50.0, 10.0),
            4 * DAY_COUNT + DAY_COUNT - 1
        );
        assert_eq!(last_visible_index(1000.0, 50.0, 10.0), CELL_COUNT - 1);
    }
}
