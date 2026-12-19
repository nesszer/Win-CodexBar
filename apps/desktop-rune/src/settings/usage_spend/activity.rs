//! Token activity: the 12-month heatmap on the Usage & Spend page, ported from
//! apps/desktop-tauri/src/surfaces/settings/tabs/TokenActivityGrid.tsx and
//! apps/desktop-gpui/src/settings_window/usage_pane/activity.rs. Calendar and bucket math lives in logic.rs.

mod logic;

use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, col, el, row, text};
use rune_kit::Kit;
use serde_json::Value;

use super::data;
use crate::settings::{SettingsWin, ui};
use logic::{
    CELL_COUNT, CELL_SPACING, DAY_COUNT, GridFrame, Series, Source, SourceDay, build_series,
    cumulative, daily_level, day_key, day_number, grid_frame, latest_day, medium_date,
    merge_sources, month_label, month_markers, normalize_hidden, place_month_labels,
    selection_after_activating, week_fill,
};

/// Width the grid is laid out in. 53 week columns fit it, so the GPUI horizontal scroller is not needed.
const VIEWPORT: f32 = 720.0;
const DAILY_HEADER: f32 = 21.0;
const MONTH_LABEL_CHAR_WIDTH: f32 = 6.5;
const LEVEL_COLORS: [u32; 5] = [0x30353a, 0x347d4e, 0x43985d, 0x58b872, 0x7ddf96];
const GAP_FILL: u32 = 0x282d34;
const BAR_LEVEL: usize = 2;

/// Which view of the grid is shown. Session-only: the Rust settings have no field for it yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Daily,
    Weekly,
    Cumulative,
}

/// Token activity UI state. Only this piece edits it.
#[derive(Default)]
pub struct State {
    pub mode: Mode,
    pub selected: Option<String>,
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, _k: &Kit, _layer: &mut Vec<El>) -> El {
    let summary = load_summary(s);
    let page = col().key("token-activity").gap(10.0);
    if !tracking_on(s, &summary) {
        return page;
    }
    let Some(series) = series_of(s, &summary) else {
        return page.child(ui::note(&s.t(K::TokenActivityNoActivity)));
    };
    let state = &s.panes.usage_spend.activity;
    let p = ui::pal();
    let mut page = page
        .child(header(s, &series))
        .child(mode_tabs(s, state.mode))
        .child(grid(s, &series, state.mode, state.selected.as_deref()));
    if series.total() == 0 {
        page = page.child(ui::note(&s.t(K::TokenActivityNoActivity)));
    }
    page = page.child(legend(s, state.mode));
    if let Some(detail) = state
        .selected
        .as_deref()
        .and_then(|key| selected_detail(s, &series, key))
    {
        page = page.child(words(&detail, 12.0, 400.0, p.text_2));
    }
    page
}

fn load_summary(s: &SettingsWin) -> Value {
    s.panes
        .usage_spend
        .overview
        .summary
        .clone()
        .unwrap_or_else(data::load_summary)
}

fn tracking_on(s: &SettingsWin, summary: &Value) -> bool {
    s.settings.cost_usage_enabled
        && summary.get("costTrackingEnabled").and_then(Value::as_bool) != Some(false)
}

fn source_from_json(source: &Value) -> Source {
    Source {
        provider_id: data::string(source, "providerId").to_owned(),
        days: data::array(source, "days")
            .iter()
            .map(|day| SourceDay {
                day: data::string(day, "day").to_owned(),
                total_tokens: data::num(day, "totalTokens"),
                is_scanned: day
                    .get("isScanned")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
            .collect(),
    }
}

/// The daily series for the sources the Overview has not hidden, ending on the latest day.
fn series_of(s: &SettingsWin, summary: &Value) -> Option<Series> {
    let sources: Vec<Source> = data::array(summary, "tokenActivity")
        .iter()
        .map(source_from_json)
        .collect();
    let hidden = normalize_hidden(&s.settings.spend_dashboard_hidden_source_ids);
    let merged = merge_sources(&sources, &hidden);
    let today = latest_day(&merged)?;
    Some(build_series(&merged, today))
}

fn value_text(s: &SettingsWin, covered: bool, value: u64) -> String {
    if covered {
        data::format_compact(Some(value as f64))
    } else {
        s.t(K::TokenActivityUnavailable)
    }
}

/// Port of `summary_text` in GPUI: the total, its coverage, or the unavailable state.
fn summary_text(s: &SettingsWin, series: &Series) -> Option<String> {
    let total = data::format_compact(Some(series.total() as f64));
    let unknown = series.has_unknown_coverage();
    let coverage = format!(
        "{}: {} / {}",
        s.t(K::TokenActivityCoverage),
        series.covered_day_count(),
        series.visible_day_count()
    );
    match (series.total() > 0, unknown) {
        (true, true) => Some(format!("{total} · {coverage}")),
        (true, false) => Some(format!("{total} {}", s.t(K::TokenActivityInLastYear))),
        (false, true) => Some(format!("{} · {coverage}", s.t(K::TokenActivityUnavailable))),
        (false, false) => None,
    }
}

fn header(s: &SettingsWin, series: &Series) -> El {
    let p = ui::pal();
    let mut line = row()
        .gap(8.0)
        .child(words(&s.t(K::TokenActivityTitle), 13.0, 600.0, p.text));
    if let Some(summary) = summary_text(s, series) {
        line = line.child(words(&summary, 12.0, 400.0, p.text_2));
    }
    line
}

fn mode_tabs(s: &SettingsWin, active: Mode) -> El {
    row()
        .gap(4.0)
        .child(mode_tab(s, Mode::Daily, K::TokenActivityDaily, active))
        .child(mode_tab(s, Mode::Weekly, K::TokenActivityWeekly, active))
        .child(mode_tab(
            s,
            Mode::Cumulative,
            K::TokenActivityCumulative,
            active,
        ))
}

fn mode_tab(s: &SettingsWin, mode: Mode, label: K, active: Mode) -> El {
    let p = ui::pal();
    let label = s.t(label);
    let is_active = mode == active;
    el().key(format!("token-activity-mode-{mode:?}").to_lowercase())
        .role("button")
        .label(label.as_str())
        .focusable(true)
        .px(10.0)
        .h(24.0)
        .radius(6.0)
        .center_y()
        .fill(if is_active {
            ui::tint(0.06)
        } else {
            ui::tint(0.0)
        })
        .on_press(move |s: &mut SettingsWin| s.panes.usage_spend.activity.mode = mode)
        .child(words(
            &label,
            12.5,
            if is_active { 600.0 } else { 400.0 },
            p.text,
        ))
}

fn grid(s: &SettingsWin, series: &Series, mode: Mode, selected: Option<&str>) -> El {
    let frame = grid_frame(VIEWPORT);
    let body = match mode {
        Mode::Daily => daily_grid(s, series, &frame, selected),
        Mode::Weekly | Mode::Cumulative => weekly_bars(series, mode, &frame),
    };
    col().key("token-activity-scroll").scroll_x().child(body)
}

fn daily_grid(s: &SettingsWin, series: &Series, frame: &GridFrame, selected: Option<&str>) -> El {
    let p = ui::pal();
    let max = (0..CELL_COUNT)
        .filter(|&i| series.is_visible(i) && series.cells[i].is_covered)
        .map(|i| series.cells[i].daily)
        .max()
        .unwrap_or(0);
    let inset = CELL_SPACING / 2.0;
    let mut area = el()
        .key("token-activity-grid")
        .size(frame.width, DAILY_HEADER + frame.height);
    let markers = month_markers(series, month_label);
    let offsets: Vec<f32> = markers
        .iter()
        .map(|(column, _)| *column as f32 * frame.pitch)
        .collect();
    let widths: Vec<f32> = markers
        .iter()
        .map(|(_, name)| name.chars().count() as f32 * MONTH_LABEL_CHAR_WIDTH)
        .collect();
    for ((_, name), left) in markers
        .iter()
        .zip(place_month_labels(&offsets, &widths, frame.width))
    {
        area = area.child(words(name, 11.0, 400.0, p.text_2).absolute(left, 0.0));
    }
    for index in 0..CELL_COUNT {
        if !series.is_visible(index) {
            continue;
        }
        let cell = &series.cells[index];
        let day = series.day(index);
        let key = day_key(day);
        let x = (index / DAY_COUNT) as f32 * frame.pitch + inset;
        let y = DAILY_HEADER + (index % DAY_COUNT) as f32 * frame.pitch + inset;
        let fill = if cell.is_covered {
            LEVEL_COLORS[daily_level(cell.daily, max)]
        } else {
            GAP_FILL
        };
        let mut tile = el()
            .absolute(x, y)
            .size(frame.cell, frame.cell)
            .radius(2.0)
            .fill(Color::srgb(fill));
        if cell.is_covered {
            let value = value_text(s, true, cell.daily);
            tile = tile
                .key(format!("token-activity-day-{key}"))
                .role("button")
                .label(format!("{}: {value}", medium_date(day)))
                .focusable(true)
                .on_press(move |s: &mut SettingsWin| select_day(s, index));
        }
        if selected == Some(key.as_str()) {
            tile = tile.border(1.5, p.text);
        }
        area = area.child(tile);
    }
    area
}

fn select_day(s: &mut SettingsWin, index: usize) {
    let Some(series) = series_of(s, &load_summary(s)) else {
        return;
    };
    let current = s.panes.usage_spend.activity.selected.clone();
    if let Some(next) = selection_after_activating(&series, index, current.as_deref()) {
        s.panes.usage_spend.activity.selected = next;
    }
}

/// Weekly and cumulative views: one column per week, filled from the bottom.
fn weekly_bars(series: &Series, mode: Mode, frame: &GridFrame) -> El {
    let weeks = series.weekly();
    let values = if mode == Mode::Cumulative {
        cumulative(&weeks)
    } else {
        weeks
    };
    let max = values.iter().map(|week| week.value).max().unwrap_or(0);
    let inset = CELL_SPACING / 2.0;
    let mut area = el()
        .key("token-activity-bars")
        .size(frame.width, frame.height);
    for (column, week) in values.iter().enumerate() {
        let x = column as f32 * frame.pitch + inset;
        let (filled, color) = if week.is_covered {
            (week_fill(week.value, max), LEVEL_COLORS[BAR_LEVEL])
        } else {
            (1, GAP_FILL)
        };
        for slot in 0..filled {
            let y = (DAY_COUNT - 1 - slot) as f32 * frame.pitch + inset;
            area = area.child(
                el().absolute(x, y)
                    .size(frame.cell, frame.cell)
                    .radius(2.0)
                    .fill(Color::srgb(color)),
            );
        }
    }
    area
}

fn legend(s: &SettingsWin, mode: Mode) -> El {
    let p = ui::pal();
    let mut line = row()
        .gap(4.0)
        .child(words(&s.t(K::TokenActivityLess), 11.0, 400.0, p.text_2));
    for color in LEVEL_COLORS {
        line = line.child(el().size(10.0, 10.0).radius(2.0).fill(Color::srgb(color)));
    }
    line = line.child(words(&s.t(K::TokenActivityMore), 11.0, 400.0, p.text_2));
    let caption = match mode {
        Mode::Daily => None,
        Mode::Weekly => Some(s.t(K::TokenActivityEachColumnWeek)),
        Mode::Cumulative => Some(s.t(K::TokenActivityRunningTotal)),
    };
    let mut block = col().gap(6.0).child(line);
    if let Some(caption) = caption {
        block = block.child(words(&caption, 11.0, 400.0, p.text_2));
    }
    block
}

/// Stands in for GPUI's hover tooltip: the selected day's date and value.
fn selected_detail(s: &SettingsWin, series: &Series, key: &str) -> Option<String> {
    let number = day_number(key)?;
    let index = (0..CELL_COUNT).find(|&i| series.is_visible(i) && series.day(i) == number)?;
    let cell = &series.cells[index];
    Some(format!(
        "{} · {}",
        medium_date(number),
        value_text(s, cell.is_covered, cell.daily)
    ))
}

fn words(value: &str, size: f32, weight: f32, color: Color) -> El {
    text(value).font(TextStyle::new(size, weight)).color(color)
}
