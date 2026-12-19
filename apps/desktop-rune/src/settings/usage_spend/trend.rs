//! Spend trend: the Daily and Hourly bar charts of the Usage & Spend page, ported from
//! apps/desktop-tauri/src/surfaces/settings/tabs/UsageSpendTrendPanel.tsx and
//! apps/desktop-gpui/src/settings_window/usage_pane/trend.rs. Chart math lives in model.rs.

mod model;

use codexbar::locale::LocaleKey as K;
use codexbar::spend_trend::{SpendTrend, SpendTrendSource};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, col, el, row, text};
use rune_kit::Kit;

use super::data;
use crate::settings::{SettingsWin, ui};
use model::{Drill, EmptyState, Range, Section, TrendModel, Unit};

const CHART_H: f32 = 160.0;
const ACCENT: u32 = 0x0a84ff;

/// Trend UI state. Zoom, day, isolation and pins belong to one trend window and reset when it changes.
#[derive(Default)]
pub struct State {
    pub hourly: bool,
    pub focused_day: Option<String>,
    pub isolated: Option<String>,
    pub focused_interval: Option<(i64, i64)>,
    pub pinned_key: Option<i64>,
    window: Option<(String, String)>,
}

impl State {
    fn sync(&mut self, window: (String, String)) {
        if self.window.as_ref() != Some(&window) {
            *self = State {
                hourly: self.hourly,
                window: Some(window),
                ..State::default()
            };
        }
    }
}

fn window_of(trend: &SpendTrend) -> (String, String) {
    (trend.start_day.clone(), trend.end_day.clone())
}

/// The trend from the overview summary, with the sources hidden on the Overview removed.
fn load(s: &SettingsWin) -> Option<SpendTrend> {
    let summary = s
        .panes
        .usage_spend
        .overview
        .summary
        .clone()
        .unwrap_or_else(data::load_summary);
    let mut trend: SpendTrend = serde_json::from_value(summary.get("trend")?.clone()).ok()?;
    hide_sources(&mut trend, &s.settings.spend_dashboard_hidden_source_ids);
    Some(trend)
}

fn hide_sources(trend: &mut SpendTrend, hidden: &[String]) {
    let gone: Vec<String> = trend
        .sources
        .iter()
        .filter(|src| {
            hidden.iter().any(|h| {
                h.eq_ignore_ascii_case(&src.id) || h.eq_ignore_ascii_case(&src.provider_id)
            })
        })
        .map(|src| src.id.clone())
        .collect();
    if gone.is_empty() {
        return;
    }
    trend.sources.retain(|src| !gone.contains(&src.id));
    trend.daily.retain(|point| !gone.contains(&point.source_id));
    trend
        .hourly
        .retain(|point| !gone.contains(&point.source_id));
}

/// Applies one trend edit to the state, after syncing it to the loaded window.
fn edit(s: &mut SettingsWin, change: impl FnOnce(&mut State, &SpendTrend)) {
    let Some(trend) = load(s) else { return };
    let st = &mut s.panes.usage_spend.trend;
    st.sync(window_of(&trend));
    change(st, &trend);
}

fn apply_drill(st: &mut State, drill: Drill) {
    st.pinned_key = None;
    match drill {
        Drill::Interval(range) => {
            st.focused_interval = Some((range.start, range.end));
            st.focused_day = None;
        }
        Drill::Day(day) => {
            st.hourly = true;
            st.focused_day = Some(day);
            st.focused_interval = None;
        }
    }
}

fn bar_press(s: &mut SettingsWin, key: i64) {
    edit(s, move |st, trend| {
        let model = active_model(trend, st);
        let drill = model
            .as_ref()
            .and_then(|model| model::drill_target(model, key, &model::hourly_days(trend)));
        match drill {
            Some(drill) => apply_drill(st, drill),
            None => st.pinned_key = Some(key),
        }
    });
}

fn go_day(s: &mut SettingsWin, day: String) {
    edit(s, move |st, _| {
        st.focused_day = Some(day);
        st.pinned_key = None;
    });
}

fn choose_day(s: &mut SettingsWin, id: &str) {
    go_day(s, id.to_owned());
}

fn choose_bucket(s: &mut SettingsWin, id: &str) {
    if let Ok(key) = id.parse::<i64>() {
        edit(s, move |st, _| st.pinned_key = Some(key));
    }
}

/// The chart for the current state: one hour's buckets, or the daily buckets with any zoom.
fn active_model(trend: &SpendTrend, st: &State) -> Option<TrendModel> {
    let isolated = model::resolve_isolated_source(st.isolated.as_deref(), &trend.sources);
    if st.hourly {
        let days = model::hourly_days(trend);
        let day = model::focused_hourly_day(&days, None, st.focused_day.as_deref())?;
        return model::build_hourly_trend_model(trend, &day, isolated.as_deref());
    }
    let window = model::trend_window(trend);
    let focus = st
        .focused_interval
        .map(|(start, end)| Range { start, end })
        .filter(|range| window.is_some_and(|w| range.start >= w.start && range.end <= w.end));
    model::build_daily_trend_model(trend, focus, isolated.as_deref())
}

fn inspected_key(model: &TrendModel, pinned: Option<i64>) -> Option<i64> {
    pinned
        .filter(|key| model::bucket_at(model, *key).is_some())
        .or_else(|| {
            model
                .peak
                .and_then(|i| model.buckets.get(i))
                .map(|bucket| bucket.key)
        })
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    let Some(trend) = load(s) else {
        return col().key("spend-trend");
    };
    let days = model::hourly_days(&trend);
    let mut st = s.panes.usage_spend.trend.sync_view(&window_of(&trend));
    st.hourly = st.hourly && !days.is_empty();
    let page = col()
        .key("spend-trend")
        .gap(10.0)
        .child(header(s, st.hourly, !days.is_empty()));
    let Some(model) = active_model(&trend, &st) else {
        return page.child(ui::note(&s.t(K::UsageSpendTrendNoData)));
    };
    let page = page
        .child(if st.hourly {
            hourly_nav(s, k, layer, &days, &model)
        } else {
            daily_scope(s, &st, &model)
        })
        .child(legend(s, &trend, &st));
    if model.total.is_none() || trend.sources.is_empty() {
        return page.child(ui::note(&empty_text(s, &trend, &model, &st)));
    }
    let inspected = inspected_key(&model, st.pinned_key);
    page.child(summary_row(s, &model))
        .child(chart(&trend, &model, inspected))
        .child(axis(&model))
        .child(inspector(s, k, layer, &trend, &model, inspected))
}

impl State {
    /// A copy of this state as it applies to a trend window; stale zoom and pins read as unset.
    fn sync_view(&self, window: &(String, String)) -> State {
        let fresh = self.window.as_ref() == Some(window);
        State {
            hourly: self.hourly,
            focused_day: if fresh {
                self.focused_day.clone()
            } else {
                None
            },
            isolated: if fresh { self.isolated.clone() } else { None },
            focused_interval: if fresh { self.focused_interval } else { None },
            pinned_key: if fresh { self.pinned_key } else { None },
            window: None,
        }
    }
}

fn empty_text(s: &SettingsWin, trend: &SpendTrend, model: &TrendModel, st: &State) -> String {
    if trend.sources.is_empty() {
        return s.t(K::UsageSpendTrendNoData);
    }
    match model::empty_state(trend, model, st.isolated.as_deref()) {
        EmptyState::NoUsage => s.t(K::UsageSpendTrendNoUsage),
        EmptyState::Unavailable => s.t(K::UsageSpendTrendUnavailable),
    }
}

fn header(s: &SettingsWin, hourly: bool, has_days: bool) -> El {
    let p = ui::pal();
    let title = if hourly {
        K::UsageSpendHourlyEstimatedSpend
    } else {
        K::UsageSpendEstimatedSpend
    };
    let line = row()
        .key("spend-trend-header")
        .gap(8.0)
        .center_y()
        .child(words(&s.t(title), 13.0, 600.0, p.text))
        .child(el().grow(1.0));
    if has_days {
        line.child(section_toggle(s, hourly))
    } else {
        line
    }
}

fn section_toggle(s: &SettingsWin, hourly: bool) -> El {
    row()
        .key("spend-trend-section")
        .h(30.0)
        .px(2.0)
        .py(2.0)
        .gap(2.0)
        .radius(8.0)
        .fill(ui::tint(0.03))
        .border(1.0, ui::tint(0.06))
        .child(tab(
            s,
            "spend-trend-daily",
            K::UsageSpendTrendDaily,
            !hourly,
            |s: &mut SettingsWin| {
                edit(s, |st, _| {
                    st.hourly = false;
                    st.pinned_key = None;
                });
            },
        ))
        .child(tab(
            s,
            "spend-trend-hourly",
            K::UsageSpendTrendHourly,
            hourly,
            |s: &mut SettingsWin| {
                edit(s, |st, _| {
                    st.hourly = true;
                    st.pinned_key = None;
                });
            },
        ))
}

fn hourly_nav(
    s: &SettingsWin,
    k: &Kit,
    layer: &mut Vec<El>,
    days: &[String],
    model: &TrendModel,
) -> El {
    let p = ui::pal();
    let day = model.day.clone().unwrap_or_default();
    let position = days.iter().position(|d| *d == day);
    let previous = position
        .and_then(|i| i.checked_sub(1))
        .map(|i| days[i].clone());
    let next = position.and_then(|i| days.get(i + 1)).cloned();
    let options: Vec<(String, String)> = days.iter().map(|d| (d.clone(), day_label(d))).collect();
    let hours = model.buckets.iter().filter(|b| b.total > 0.0).count();
    let summary = s.tf(
        K::UsageSpendTrendHourlySummary,
        &[&hours.to_string(), &model.slots.len().to_string()],
    );
    let nav = row()
        .key("spend-trend-nav")
        .gap(8.0)
        .center_y()
        .child(step(
            s,
            "spend-trend-previous",
            K::UsageSpendTrendPreviousDay,
            previous,
        ))
        .child(ui::select(
            k,
            layer,
            "spend-trend-day",
            &options,
            &day,
            choose_day,
        ))
        .child(step(s, "spend-trend-next", K::UsageSpendTrendNextDay, next));
    let zone = model::hourly_time_zone_text(model).unwrap_or_default();
    let zone_line = format!("{}: {zone}", s.t(K::UsageSpendTrendTimeZone));
    col()
        .key("spend-trend-hourly-nav")
        .gap(4.0)
        .child(nav)
        .child(words(&summary, 12.0, 400.0, p.text_2))
        .child(words(&zone_line, 12.0, 400.0, p.text_2))
}

fn step(s: &SettingsWin, key: &str, label: K, target: Option<String>) -> El {
    let enabled = target.is_some();
    action(key, &s.t(label), enabled, move |s: &mut SettingsWin| {
        if let Some(day) = target.clone() {
            go_day(s, day);
        }
    })
}

fn daily_scope(s: &SettingsWin, st: &State, model: &TrendModel) -> El {
    let p = ui::pal();
    let group = match model.unit {
        Unit::Week => K::UsageSpendTrendGroupWeekly,
        Unit::Month => K::UsageSpendTrendGroupMonthly,
        _ => K::UsageSpendTrendGroupDaily,
    };
    let caption = format!("{} · {}", range_text(model.scope), s.t(group));
    let mut line = row()
        .key("spend-trend-scope")
        .gap(8.0)
        .center_y()
        .child(words(&caption, 12.0, 400.0, p.text_2))
        .child(el().grow(1.0));
    if st.focused_interval.is_some() {
        line = line.child(action(
            "spend-trend-overview",
            &s.t(K::UsageSpendTrendOverview),
            true,
            |s: &mut SettingsWin| {
                edit(s, |st, _| {
                    st.focused_interval = None;
                    st.focused_day = None;
                    st.pinned_key = None;
                    st.hourly = false;
                });
            },
        ));
    }
    col()
        .key("spend-trend-daily-scope")
        .gap(4.0)
        .child(line)
        .child(words(
            &s.t(K::UsageSpendTrendExploreHint),
            12.0,
            400.0,
            p.text_2,
        ))
}

fn legend(s: &SettingsWin, trend: &SpendTrend, st: &State) -> El {
    let p = ui::pal();
    let mut chips = row().key("spend-trend-legend").gap(6.0).flex_wrap();
    for src in &trend.sources {
        let selected = st.isolated.as_deref() == Some(src.id.as_str());
        let dimmed = st.isolated.is_some() && !selected;
        let label = model::source_label(src, &trend.sources);
        let id = src.id.clone();
        chips = chips.child(
            row()
                .key(format!("spend-trend-source-{}", src.id))
                .role("button")
                .label(label.clone())
                .focusable(true)
                .h(24.0)
                .px(8.0)
                .gap(6.0)
                .radius(6.0)
                .center_y()
                .border(1.0, ui::tint(0.06))
                .fill(if selected {
                    ui::tint(0.06)
                } else {
                    ui::tint(0.0)
                })
                .on_press(move |s: &mut SettingsWin| {
                    let id = id.clone();
                    edit(s, move |st, _| {
                        st.isolated = model::toggle_isolated_source(st.isolated.as_deref(), &id);
                    });
                })
                .child(
                    el().size(8.0, 8.0)
                        .radius(4.0)
                        .fill(source_color(trend, &src.id)),
                )
                .child(words(
                    &label,
                    12.0,
                    400.0,
                    if dimmed { p.text.alpha(0.45) } else { p.text },
                )),
        );
    }
    col()
        .key("spend-trend-sources")
        .gap(6.0)
        .child(
            row()
                .gap(8.0)
                .child(words(&s.t(K::UsageSpendSources), 12.0, 600.0, p.text_2))
                .child(words(
                    &s.t(K::UsageSpendTrendIsolateHint),
                    12.0,
                    400.0,
                    p.text_2,
                )),
        )
        .child(chips)
}

fn summary_row(s: &SettingsWin, model: &TrendModel) -> El {
    let p = ui::pal();
    let total_label = if model.section == Section::Hourly {
        K::UsageSpendTrendRecordedHourly
    } else {
        K::UsageSpendTrendRecorded
    };
    let total = model.total.map_or_else(String::new, cost_text);
    let mut line = row().key("spend-trend-summary").gap(24.0).child(
        col()
            .gap(2.0)
            .child(words(&s.t(total_label), 12.0, 400.0, p.text_2))
            .child(words(&total, 20.0, 600.0, p.text)),
    );
    if let Some(peak) = model.peak.and_then(|i| model.buckets.get(i)) {
        let peak_text = format!(
            "{} · {}",
            bucket_text(model, peak.key),
            cost_text(peak.total)
        );
        line = line.child(
            col()
                .gap(2.0)
                .child(words(
                    &s.t(K::UsageSpendTrendHighest),
                    12.0,
                    400.0,
                    p.text_2,
                ))
                .child(words(&peak_text, 13.0, 500.0, p.text)),
        );
    }
    line
}

fn chart(trend: &SpendTrend, model: &TrendModel, inspected: Option<i64>) -> El {
    let y_max = model.y_max.max(f64::MIN_POSITIVE);
    let mut bars = row().key("spend-trend-chart").h(CHART_H).gap(2.0);
    for slot in &model.slots {
        let key = slot.key;
        let mut bar = col()
            .key(format!("spend-trend-bar-{key}"))
            .role("button")
            .label(bucket_text(model, key))
            .focusable(true)
            .grow(1.0)
            .h(CHART_H)
            .radius(3.0)
            .fill(if inspected == Some(key) {
                ui::tint(0.05)
            } else {
                ui::tint(0.0)
            })
            .on_press(move |s: &mut SettingsWin| bar_press(s, key))
            .child(el().grow(1.0));
        if let Some(bucket) = model::bucket_at(model, key) {
            let mut segments: Vec<&model::Segment> = bucket.segments.iter().collect();
            segments.sort_by(|a, b| b.start.total_cmp(&a.start));
            for seg in segments {
                let height = ((seg.end - seg.start) / y_max * f64::from(CHART_H)) as f32;
                bar = bar.child(
                    el().h(height.max(1.0))
                        .fill(source_color(trend, &seg.source_id)),
                );
            }
        }
        bars = bars.child(bar);
    }
    bars
}

fn axis(model: &TrendModel) -> El {
    let p = ui::pal();
    let ticks = if model.section == Section::Hourly {
        model::hourly_ticks(model)
    } else {
        model::daily_ticks(model, |slot| ordinal_label(slot.start))
    };
    let mut axis = row().key("spend-trend-axis").gap(2.0).h(16.0);
    for slot in &model.slots {
        let (from, to) = model::slot_fraction(model, slot);
        let label = ticks
            .iter()
            .find(|tick| tick.position >= from && tick.position < to)
            .map(|tick| tick.label.clone())
            .unwrap_or_default();
        axis = axis.child(el().grow(1.0).child(words(&label, 10.0, 400.0, p.text_2)));
    }
    axis
}

fn inspector(
    s: &SettingsWin,
    k: &Kit,
    layer: &mut Vec<El>,
    trend: &SpendTrend,
    model: &TrendModel,
    inspected: Option<i64>,
) -> El {
    let p = ui::pal();
    let Some(bucket) = inspected.and_then(|key| model::bucket_at(model, key)) else {
        return col().key("spend-trend-inspector");
    };
    let options: Vec<(String, String)> = model
        .buckets
        .iter()
        .map(|b| (b.key.to_string(), bucket_text(model, b.key)))
        .collect();
    let picker = ui::select(
        k,
        layer,
        "spend-trend-bucket",
        &options,
        &bucket.key.to_string(),
        choose_bucket,
    );
    let drill = model::drill_target(model, bucket.key, &model::hourly_days(trend));
    let details_label = match drill {
        Some(Drill::Day(_)) => K::UsageSpendTrendHourly,
        _ => K::UsageSpendTrendShowDetails,
    };
    let key = bucket.key;
    let details = action(
        "spend-trend-details",
        &s.t(details_label),
        drill.is_some(),
        move |s: &mut SettingsWin| bar_press(s, key),
    );
    let mut segments = col().key("spend-trend-segments").gap(4.0);
    for seg in &bucket.segments {
        let label = trend
            .sources
            .iter()
            .find(|src| src.id == seg.source_id)
            .map_or_else(
                || seg.source_id.clone(),
                |src| model::source_label(src, &trend.sources),
            );
        segments = segments.child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    el().size(8.0, 8.0)
                        .radius(4.0)
                        .fill(source_color(trend, &seg.source_id)),
                )
                .child(words(&label, 12.0, 400.0, p.text))
                .child(el().grow(1.0))
                .child(words(&cost_text(seg.cost), 12.0, 400.0, p.text_2)),
        );
    }
    let caption = format!(
        "{} · {}",
        bucket_text(model, bucket.key),
        cost_text(bucket.total)
    );
    col()
        .key("spend-trend-inspector")
        .gap(8.0)
        .child(words(&caption, 13.0, 500.0, p.text))
        .child(picker)
        .child(row().child(details))
        .child(segments)
}

/// A press-able button in the Usage & Spend style; a disabled one keeps its look and ignores presses.
fn action(
    key: &str,
    label: &str,
    enabled: bool,
    on: impl Fn(&mut SettingsWin) + Send + Sync + 'static,
) -> El {
    let p = ui::pal();
    let mut button = el()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .px(12.0)
        .py(5.0)
        .radius(6.0)
        .fill(if enabled {
            ui::tint(0.08)
        } else {
            ui::tint(0.04)
        });
    if enabled {
        button = button.focusable(true).hover(ui::tint(0.14)).on_press(on);
    }
    button.child(
        words(
            label,
            12.5,
            600.0,
            if enabled { p.text } else { p.text.alpha(0.4) },
        )
        .a11y_hidden(),
    )
}

fn tab(
    s: &SettingsWin,
    key: &str,
    label: K,
    active: bool,
    on: impl Fn(&mut SettingsWin) + Send + Sync + 'static,
) -> El {
    let p = ui::pal();
    let label = s.t(label);
    el().key(key.to_owned())
        .role("button")
        .label(label.as_str())
        .focusable(true)
        .grow(1.0)
        .h(26.0)
        .radius(6.0)
        .center_y()
        .fill(if active {
            ui::tint(0.06)
        } else {
            ui::tint(0.0)
        })
        .on_press(on)
        .child(words(
            &label,
            13.0,
            if active { 600.0 } else { 400.0 },
            p.text,
        ))
}

fn words(value: &str, size: f32, weight: f32, color: Color) -> El {
    text(value).font(TextStyle::new(size, weight)).color(color)
}

fn cost_text(value: f64) -> String {
    format!("\u{24}{value:.2}")
}

fn day_label(day: &str) -> String {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map(|date| date.format("%b %-d").to_string())
        .unwrap_or_else(|_| day.to_owned())
}

fn ordinal_label(ordinal: i64) -> String {
    day_label(&model::day_key(ordinal))
}

fn range_text(range: Range) -> String {
    format!(
        "{} – {}",
        ordinal_label(range.start),
        ordinal_label(range.end - 1)
    )
}

fn bucket_text(model: &TrendModel, key: i64) -> String {
    let Some(slot) = model::slot_at(model, key) else {
        return String::new();
    };
    if model.section == Section::Hourly {
        let day = model.day.as_deref().map(day_label).unwrap_or_default();
        return format!("{} · {}", day, model::hour_text(slot));
    }
    match model.unit {
        Unit::Week | Unit::Month => model::slot_interval(model, key)
            .map(range_text)
            .unwrap_or_default(),
        _ => ordinal_label(key),
    }
}

fn provider_rgb(provider_id: &str) -> Option<u32> {
    Some(match provider_id.to_ascii_lowercase().as_str() {
        "claude" => 0xcc7c5e,
        "codex" => 0x49a3b0,
        "gemini" => 0xab87ea,
        "cursor" => 0xf54e00,
        "copilot" => 0xa855f7,
        "jetbrains" | "jetbrains ai" => 0xff3399,
        "antigravity" => 0x60ba7e,
        "augment" => 0x1aa049,
        "amp" => 0xf34e3f,
        "factory" | "droid" => 0xff6b35,
        "kimi" | "minimax" => 0xfe603c,
        "kimik2" | "kimi k2" => 0x4c00ff,
        "kiro" => 0x9046ff,
        "opencode" => 0x3b82f6,
        "vertexai" => 0x4285f4,
        "zai" => 0xe85a6a,
        "alibaba" => 0xff6a00,
        "nanogpt" => 0x687fa1,
        "mistral" => 0xff5229,
        "codebuff" => 0x00ff95,
        "deepseek" => 0x4d6bfe,
        _ => return None,
    })
}

/// Sibling sources of one provider get hue steps of 61.2 degrees, in id order.
fn source_color(trend: &SpendTrend, source_id: &str) -> Color {
    let Some(source) = trend.sources.iter().find(|src| src.id == source_id) else {
        return color_of(ACCENT);
    };
    let base = provider_rgb(&source.provider_id).unwrap_or(ACCENT);
    let mut siblings: Vec<&SpendTrendSource> = trend
        .sources
        .iter()
        .filter(|src| src.provider_id == source.provider_id)
        .collect();
    siblings.sort_by(|a, b| a.id.cmp(&b.id));
    let index = siblings
        .iter()
        .position(|src| src.id == source.id)
        .unwrap_or(0);
    color_of(shift_hue(base, 61.2 * index as f32))
}

fn color_of(rgb: u32) -> Color {
    Color::srgb(rgb)
}

fn shift_hue(rgb: u32, degrees: f32) -> u32 {
    let r = ((rgb >> 16) & 0xff) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xff) as f32 / 255.0;
    let b = (rgb & 0xff) as f32 / 255.0;
    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let hue = (hue + degrees).rem_euclid(360.0);
    let x = delta * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = max - delta;
    let (r1, g1, b1) = match (hue / 60.0) as u32 {
        0 => (delta, x, 0.0),
        1 => (x, delta, 0.0),
        2 => (0.0, delta, x),
        3 => (0.0, x, delta),
        4 => (x, 0.0, delta),
        _ => (delta, 0.0, x),
    };
    let channel = |v: f32| ((v + m) * 255.0).round() as u32;
    (channel(r1) << 16) | (channel(g1) << 8) | channel(b1)
}
