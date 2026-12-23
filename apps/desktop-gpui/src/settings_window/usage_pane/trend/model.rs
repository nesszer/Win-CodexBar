//! Usage & Spend trend model: pure logic, no GPUI types.
//! Ports apps/desktop-tauri/src/lib/spendTrendModel.ts: day, week and month buckets,
//! the visible window and domain, stacking, peak and y-max, hourly frames, drill
//! targets, empty states, source isolation, source labels, UTC offsets and tick positions.
//! Not here: text (the panel formats it), colours, and the OS first weekday
//! (FIRST_WEEKDAY is a fixed Sunday, the en-US default).

use std::collections::{BTreeMap, BTreeSet};

use codexbar::spend_trend::{SpendTrend, SpendTrendSource};

/// First day of the week, 0 = Sunday (en-US default).
pub const FIRST_WEEKDAY: i64 = 0;
const WEEKLY_AFTER_DAYS: i64 = 45;
const MONTHLY_AFTER_DAYS: i64 = 180;
const VISIBLE_DAYS: i64 = 31;
const MS_PER_MINUTE: i64 = 60_000;
const MS_PER_HOUR: i64 = 3_600_000;
const MS_PER_DAY: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Day,
    Week,
    Month,
    Hour,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Daily,
    Hourly,
}

/// Daily ranges are day ordinals (days since 1970-01-01); hourly ranges are epoch milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub start: i64,
    pub end: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub key: i64,
    pub start: i64,
    pub end: i64,
    pub offset_minutes: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub source_id: String,
    pub cost: f64,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    pub key: i64,
    pub segments: Vec<Segment>,
    pub total: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrendModel {
    pub section: Section,
    pub unit: Unit,
    pub scope: Range,
    pub domain: Range,
    pub slots: Vec<Slot>,
    pub buckets: Vec<Bucket>,
    /// None when there are no drawable buckets.
    pub total: Option<f64>,
    /// Index into \`buckets\` of the first bucket with the largest total.
    pub peak: Option<usize>,
    pub y_max: f64,
    /// Local day of an hourly model.
    pub day: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drill {
    Interval(Range),
    Day(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyState {
    NoUsage,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub position: f64,
    pub label: String,
    pub anchor: Anchor,
}

type Grouped = BTreeMap<i64, BTreeMap<String, f64>>;

// ---- calendar -------------------------------------------------------------

/// Parses a strict YYYY-MM-DD day into an ordinal (days since 1970-01-01).
pub fn day_ordinal(key: &str) -> Option<i64> {
    let bytes = key.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return None;
    }
    let y: i64 = key[0..4].parse().ok()?;
    let m: i64 = key[5..7].parse().ok()?;
    let d: i64 = key[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || d < 1 {
        return None;
    }
    let ordinal = days_from_civil(y, m, d);
    (civil_from_days(ordinal) == (y, m, d)).then_some(ordinal)
}

pub fn day_key(ordinal: i64) -> String {
    let (y, m, d) = civil_from_days(ordinal);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Sunday = 0.
fn weekday(ordinal: i64) -> i64 {
    (ordinal + 4).rem_euclid(7)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(ordinal: i64) -> (i64, i64, i64) {
    let z = ordinal + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Bucket size for a window of \`days\` days.
pub fn overview_unit(days: i64) -> Unit {
    if days > MONTHLY_AFTER_DAYS {
        Unit::Month
    } else if days > WEEKLY_AFTER_DAYS {
        Unit::Week
    } else {
        Unit::Day
    }
}

pub fn unit_start(ordinal: i64, unit: Unit, first_weekday: i64) -> i64 {
    match unit {
        Unit::Week => ordinal - (weekday(ordinal) - first_weekday).rem_euclid(7),
        Unit::Month => {
            let (y, m, _) = civil_from_days(ordinal);
            days_from_civil(y, m, 1)
        }
        Unit::Day | Unit::Hour => ordinal,
    }
}

pub fn unit_end(ordinal: i64, unit: Unit, first_weekday: i64) -> i64 {
    let start = unit_start(ordinal, unit, first_weekday);
    match unit {
        Unit::Week => start + 7,
        Unit::Month => {
            let (y, m, _) = civil_from_days(start);
            let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
            days_from_civil(ny, nm, 1)
        }
        Unit::Day | Unit::Hour => start + 1,
    }
}

/// Inclusive trend days as a half-open range; None when a day is invalid or the end is before the start.
pub fn trend_window(trend: &SpendTrend) -> Option<Range> {
    let start = day_ordinal(&trend.start_day)?;
    let end = day_ordinal(&trend.end_day)?;
    (end >= start).then_some(Range {
        start,
        end: end + 1,
    })
}

/// Epoch milliseconds of an RFC 3339 instant.
fn instant(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// Some for a finite positive cost, None otherwise.
fn drawable(cost: Option<f64>) -> Option<f64> {
    cost.filter(|c| c.is_finite() && *c > 0.0)
}

// ---- model building -------------------------------------------------------

fn add_cost(grouped: &mut Grouped, key: i64, source_id: &str, cost: f64) {
    *grouped
        .entry(key)
        .or_default()
        .entry(source_id.to_string())
        .or_insert(0.0) += cost;
}

/// Stacks each bucket's sources in id order; a bucket's segments start where the previous one ends.
fn stack(grouped: &Grouped) -> Vec<Bucket> {
    grouped
        .iter()
        .filter_map(|(key, by_source)| {
            let mut cursor = 0.0;
            let segments: Vec<Segment> = by_source
                .iter()
                .map(|(id, cost)| {
                    let start = cursor;
                    cursor += cost;
                    Segment {
                        source_id: id.clone(),
                        cost: *cost,
                        start,
                        end: cursor,
                    }
                })
                .collect();
            cursor.is_finite().then_some(Bucket {
                key: *key,
                segments,
                total: cursor,
            })
        })
        .collect()
}

fn finish_model(
    section: Section,
    unit: Unit,
    scope: Range,
    domain: Range,
    slots: Vec<Slot>,
    day: Option<String>,
    grouped: &Grouped,
) -> TrendModel {
    let buckets = stack(grouped);
    let mut peak: Option<usize> = None;
    for (index, bucket) in buckets.iter().enumerate() {
        if peak.is_none_or(|p| bucket.total > buckets[p].total) {
            peak = Some(index);
        }
    }
    let total = if buckets.is_empty() {
        None
    } else {
        let sum: f64 = buckets.iter().map(|b| b.total).sum();
        sum.is_finite().then_some(sum)
    };
    let peak_total = peak.map_or(0.0, |p| buckets[p].total);
    let padded = peak_total * 1.15;
    let y_max = 0.01_f64.max(if padded.is_finite() {
        padded
    } else {
        peak_total
    });
    TrendModel {
        section,
        unit,
        scope,
        domain,
        slots,
        buckets,
        total,
        peak,
        y_max,
        day,
    }
}

fn make_slots(domain: Range, unit: Unit, first_weekday: i64) -> Vec<Slot> {
    let mut slots = Vec::new();
    let mut cursor = domain.start;
    while cursor < domain.end {
        let end = unit_end(cursor, unit, first_weekday);
        slots.push(Slot {
            key: cursor,
            start: cursor,
            end,
            offset_minutes: 0,
        });
        cursor = end;
    }
    slots
}

/// Daily overview over the window, or over \`focus\` when a slot was drilled into.
/// \`source_id\` keeps only that source.
pub fn build_daily_trend_model(
    trend: &SpendTrend,
    focus: Option<Range>,
    source_id: Option<&str>,
) -> Option<TrendModel> {
    let window = trend_window(trend)?;
    let scope = focus.unwrap_or(window);
    let unit = overview_unit(scope.end - scope.start);
    let fw = FIRST_WEEKDAY;
    let domain = Range {
        start: unit_start(scope.start, unit, fw),
        end: unit_end(scope.end - 1, unit, fw),
    };
    let slots = make_slots(domain, unit, fw);
    let mut grouped: Grouped = BTreeMap::new();
    for point in &trend.daily {
        if source_id.is_some_and(|id| id != point.source_id) {
            continue;
        }
        let Some(ordinal) = day_ordinal(&point.day) else {
            continue;
        };
        let Some(cost) = drawable(point.cost_usd) else {
            continue;
        };
        if ordinal < scope.start || ordinal >= scope.end {
            continue;
        }
        add_cost(
            &mut grouped,
            unit_start(ordinal, unit, fw),
            &point.source_id,
            cost,
        );
    }
    Some(finish_model(
        Section::Daily,
        unit,
        scope,
        domain,
        slots,
        None,
        &grouped,
    ))
}

/// Hourly chart for one local day. Each hour runs until the next hour's start, or the frame end.
pub fn build_hourly_trend_model(
    trend: &SpendTrend,
    day: &str,
    source_id: Option<&str>,
) -> Option<TrendModel> {
    let frame = trend.hourly_days.iter().find(|f| f.day == day)?;
    let start = instant(&frame.start)?;
    let end = instant(&frame.end)?;
    if end <= start {
        return None;
    }
    let starts: Vec<Option<i64>> = frame.hours.iter().map(|h| instant(&h.start)).collect();
    let mut slots = Vec::new();
    for (index, hour) in frame.hours.iter().enumerate() {
        let Some(slot_start) = starts[index] else {
            continue;
        };
        let next = starts[index + 1..].iter().find_map(|s| *s).unwrap_or(end);
        slots.push(Slot {
            key: slot_start,
            start: slot_start,
            end: next,
            offset_minutes: hour.offset_minutes,
        });
    }
    let domain = Range { start, end };
    let mut grouped: Grouped = BTreeMap::new();
    for point in &trend.hourly {
        if source_id.is_some_and(|id| id != point.source_id) {
            continue;
        }
        let Some(hour) = instant(&point.hour) else {
            continue;
        };
        let Some(cost) = drawable(point.cost_usd) else {
            continue;
        };
        if hour < start || hour >= end {
            continue;
        }
        add_cost(&mut grouped, hour, &point.source_id, cost);
    }
    Some(finish_model(
        Section::Hourly,
        Unit::Hour,
        domain,
        domain,
        slots,
        Some(day.to_string()),
        &grouped,
    ))
}

/// Days whose frame has at least one costed hour inside the frame.
pub fn hourly_days(trend: &SpendTrend) -> Vec<String> {
    trend
        .hourly_days
        .iter()
        .filter(|frame| {
            let (Some(start), Some(end)) = (instant(&frame.start), instant(&frame.end)) else {
                return false;
            };
            trend.hourly.iter().any(|p| {
                p.cost_usd.is_some() && instant(&p.hour).is_some_and(|h| h >= start && h < end)
            })
        })
        .map(|frame| frame.day.clone())
        .collect()
}

/// The selected day if it has hours, else the focused day, else the last day.
pub fn focused_hourly_day(
    days: &[String],
    selected: Option<&str>,
    focused: Option<&str>,
) -> Option<String> {
    let has = |candidate: &str| days.iter().any(|d| d == candidate);
    selected
        .filter(|s| has(s))
        .or_else(|| focused.filter(|f| has(f)))
        .map(str::to_string)
        .or_else(|| days.last().cloned())
}

// ---- interaction ----------------------------------------------------------

pub fn slot_at(model: &TrendModel, key: i64) -> Option<&Slot> {
    model.slots.iter().find(|s| s.key == key)
}

pub fn bucket_at(model: &TrendModel, key: i64) -> Option<&Bucket> {
    model.buckets.iter().find(|b| b.key == key)
}

/// The slot's range clipped to the scope; None when nothing is left.
pub fn slot_interval(model: &TrendModel, key: i64) -> Option<Range> {
    let slot = slot_at(model, key)?;
    let start = slot.start.max(model.scope.start);
    let end = slot.end.min(model.scope.end);
    (end > start).then_some(Range { start, end })
}

/// Clicking a daily bar drills into its interval (week or month) or into its day's hours (day).
pub fn drill_target(model: &TrendModel, key: i64, days_with_hours: &[String]) -> Option<Drill> {
    if model.section != Section::Daily {
        return None;
    }
    if model.unit != Unit::Day {
        return slot_interval(model, key).map(Drill::Interval);
    }
    let day = day_key(key);
    days_with_hours.contains(&day).then_some(Drill::Day(day))
}

pub fn empty_state(trend: &SpendTrend, model: &TrendModel, source_id: Option<&str>) -> EmptyState {
    if model.section != Section::Daily {
        return EmptyState::Unavailable;
    }
    let sources: Vec<&SpendTrendSource> = trend
        .sources
        .iter()
        .filter(|s| source_id.is_none_or(|id| s.id == id))
        .collect();
    let days = model.scope.end - model.scope.start;
    if sources.is_empty() || days <= 0 {
        return EmptyState::Unavailable;
    }
    if sources.iter().all(|s| s.known_zero) {
        return EmptyState::NoUsage;
    }
    let zeros: BTreeSet<String> = trend
        .daily
        .iter()
        .filter(|p| p.cost_usd == Some(0.0))
        .map(|p| format!("{}|{}", p.source_id, p.day))
        .collect();
    let every_day_zero = (model.scope.start..model.scope.end).all(|ordinal| {
        let day = day_key(ordinal);
        sources
            .iter()
            .all(|s| zeros.contains(&format!("{}|{}", s.id, day)))
    });
    if every_day_zero {
        EmptyState::NoUsage
    } else {
        EmptyState::Unavailable
    }
}

/// Clicking the isolated source again clears isolation; another id isolates it.
pub fn toggle_isolated_source(current: Option<&str>, id: &str) -> Option<String> {
    if current == Some(id) {
        None
    } else {
        Some(id.to_string())
    }
}

/// Keeps the isolated id only while a source with that id exists.
pub fn resolve_isolated_source(
    current: Option<&str>,
    sources: &[SpendTrendSource],
) -> Option<String> {
    current
        .filter(|id| sources.iter().any(|s| s.id == *id))
        .map(str::to_string)
}

/// Display name, numbered by id order when several sources share it.
pub fn source_label(source: &SpendTrendSource, sources: &[SpendTrendSource]) -> String {
    let mut same: Vec<&SpendTrendSource> = sources
        .iter()
        .filter(|s| s.display_name == source.display_name)
        .collect();
    if same.len() < 2 {
        return source.display_name.clone();
    }
    same.sort_by(|a, b| a.id.cmp(&b.id));
    let index = same.iter().position(|s| s.id == source.id).unwrap_or(0);
    format!("{} · {}", source.display_name, index + 1)
}

// ---- time text and ticks --------------------------------------------------

pub fn utc_offset_text(minutes: i32) -> String {
    if minutes == 0 {
        return "UTC".to_string();
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    let abs = minutes.abs();
    format!("UTC{sign}{:02}:{:02}", abs / 60, abs % 60)
}

/// "UTC+01:00", or "UTC+01:00 → UTC+02:00" when the day changes offset.
pub fn hourly_time_zone_text(model: &TrendModel) -> Option<String> {
    let first = utc_offset_text(model.slots.first()?.offset_minutes);
    let last = utc_offset_text(model.slots.last()?.offset_minutes);
    Some(if first == last {
        first
    } else {
        format!("{first} → {last}")
    })
}

/// (hour, minute) of an instant shifted by the offset.
fn local_parts(instant_ms: i64, offset_minutes: i32) -> (i64, i64) {
    let local = (instant_ms + i64::from(offset_minutes) * MS_PER_MINUTE).rem_euclid(MS_PER_DAY);
    (local / MS_PER_HOUR, (local % MS_PER_HOUR) / MS_PER_MINUTE)
}

pub fn clock_text(instant_ms: i64, offset_minutes: i32) -> String {
    let (hour, minute) = local_parts(instant_ms, offset_minutes);
    format!("{hour:02}:{minute:02}")
}

/// "01:00 UTC+01:00" for an hour slot.
pub fn hour_text(slot: &Slot) -> String {
    format!(
        "{} {}",
        clock_text(slot.start, slot.offset_minutes),
        utc_offset_text(slot.offset_minutes)
    )
}

/// Ticks every 4 local hours on the hour, plus a closing "24:00".
pub fn hourly_ticks(model: &TrendModel) -> Vec<Tick> {
    let span = (model.domain.end - model.domain.start) as f64;
    if span <= 0.0 {
        return Vec::new();
    }
    let mut ticks: Vec<Tick> = model
        .slots
        .iter()
        .filter_map(|slot| {
            let (hour, minute) = local_parts(slot.start, slot.offset_minutes);
            (minute == 0 && hour % 4 == 0).then(|| Tick {
                position: (slot.start - model.domain.start) as f64 / span,
                label: clock_text(slot.start, slot.offset_minutes),
                anchor: if slot.start == model.domain.start {
                    Anchor::Start
                } else {
                    Anchor::Middle
                },
            })
        })
        .collect();
    ticks.push(Tick {
        position: 1.0,
        label: "24:00".to_string(),
        anchor: Anchor::End,
    });
    ticks
}

/// Fraction of the domain where a slot starts, and the fraction it spans.
pub fn slot_fraction(model: &TrendModel, slot: &Slot) -> (f64, f64) {
    let span = (model.domain.end - model.domain.start) as f64;
    if span <= 0.0 {
        return (0.0, 0.0);
    }
    (
        (slot.start - model.domain.start) as f64 / span,
        (slot.end - slot.start) as f64 / span,
    )
}

pub fn visible_day_count(model: &TrendModel) -> i64 {
    let count = if model.section == Section::Hourly {
        1
    } else {
        model.domain.end - model.domain.start
    };
    if model.unit == Unit::Day {
        count.min(VISIBLE_DAYS)
    } else {
        count
    }
}

/// Label every Nth slot so the axis carries about four labels per month or week.
pub fn tick_stride(model: &TrendModel) -> usize {
    let days = visible_day_count(model) as f64;
    let stride = match model.unit {
        Unit::Month => (days / 30.0 / 4.0).ceil(),
        Unit::Week => (days / 7.0 / 4.0).ceil(),
        _ => {
            if days > 14.0 {
                7.0
            } else if days > 7.0 {
                3.0
            } else {
                1.0
            }
        }
    };
    stride.max(1.0) as usize
}

/// Labelled ticks for a daily chart, centred on their slot.
pub fn daily_ticks(model: &TrendModel, label: impl Fn(&Slot) -> String) -> Vec<Tick> {
    let stride = tick_stride(model);
    model
        .slots
        .iter()
        .step_by(stride)
        .map(|slot| {
            let (start, width) = slot_fraction(model, slot);
            Tick {
                position: start + width / 2.0,
                label: label(slot),
                anchor: Anchor::Middle,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::spend_trend::{
        SpendTrendDailyPoint, SpendTrendHourSlot, SpendTrendHourlyDay, SpendTrendHourlyPoint,
    };

    fn source(id: &str, name: &str, known_zero: bool) -> SpendTrendSource {
        SpendTrendSource {
            id: id.into(),
            provider_id: id.split(':').next().unwrap_or(id).into(),
            display_name: name.into(),
            known_zero,
        }
    }

    fn daily(source_id: &str, day: &str, cost: Option<f64>) -> SpendTrendDailyPoint {
        SpendTrendDailyPoint {
            source_id: source_id.into(),
            day: day.into(),
            cost_usd: cost,
        }
    }

    fn trend(
        start: &str,
        end: &str,
        sources: Vec<SpendTrendSource>,
        daily: Vec<SpendTrendDailyPoint>,
    ) -> SpendTrend {
        SpendTrend {
            start_day: start.into(),
            end_day: end.into(),
            time_zone: "UTC".into(),
            sources,
            daily,
            hourly: Vec::new(),
            hourly_days: Vec::new(),
        }
    }

    fn ord(day: &str) -> i64 {
        day_ordinal(day).expect("valid test day")
    }

    fn claude_codex() -> Vec<SpendTrendSource> {
        vec![
            source("claude", "Claude", false),
            source("codex", "Codex", false),
        ]
    }

    fn fixture() -> SpendTrend {
        trend(
            "2026-03-01",
            "2026-03-30",
            claude_codex(),
            vec![
                daily("codex", "2026-03-02", Some(2.0)),
                daily("claude", "2026-03-02", Some(3.0)),
                daily("codex", "2026-03-05", Some(5.0)),
                daily("claude", "2026-03-06", None),
                daily("claude", "2026-03-07", Some(0.0)),
                daily("codex", "2026-02-28", Some(99.0)),
            ],
        )
    }

    fn bare(unit: Unit, days: i64) -> TrendModel {
        TrendModel {
            section: Section::Daily,
            unit,
            scope: Range {
                start: 0,
                end: days,
            },
            domain: Range {
                start: 0,
                end: days,
            },
            slots: Vec::new(),
            buckets: Vec::new(),
            total: None,
            peak: None,
            y_max: 0.01,
            day: None,
        }
    }

    fn iso_hour(ms: i64) -> String {
        let (y, m, d) = civil_from_days(ms.div_euclid(MS_PER_DAY));
        let hour = ms.rem_euclid(MS_PER_DAY) / MS_PER_HOUR;
        format!("{y:04}-{m:02}-{d:02}T{hour:02}:00:00Z")
    }

    /// 2026-03-29 in Europe/Berlin: 23 local hours; the clock jumps at 01:00 UTC.
    fn berlin_day() -> SpendTrend {
        let base = instant("2026-03-28T23:00:00Z").expect("base");
        let hours: Vec<SpendTrendHourSlot> = (0..23)
            .map(|i| SpendTrendHourSlot {
                start: iso_hour(base + i * MS_PER_HOUR),
                offset_minutes: if i < 2 { 60 } else { 120 },
            })
            .collect();
        let frame = SpendTrendHourlyDay {
            day: "2026-03-29".into(),
            start: "2026-03-28T23:00:00Z".into(),
            end: "2026-03-29T22:00:00Z".into(),
            hours,
        };
        let empty = SpendTrendHourlyDay {
            day: "2026-04-01".into(),
            start: "2026-04-01T00:00:00Z".into(),
            end: "2026-04-02T00:00:00Z".into(),
            hours: Vec::new(),
        };
        let point = |src: &str, hour: &str, cost: f64| SpendTrendHourlyPoint {
            source_id: src.into(),
            hour: hour.into(),
            cost_usd: Some(cost),
        };
        SpendTrend {
            start_day: "2026-03-28".into(),
            end_day: "2026-03-29".into(),
            time_zone: "Europe/Berlin".into(),
            sources: claude_codex(),
            daily: Vec::new(),
            hourly: vec![
                point("claude", "2026-03-29T00:00:00Z", 1.5),
                point("claude", "2026-03-29T01:00:00Z", 2.0),
                point("codex", "2026-03-29T01:00:00Z", 0.5),
                point("claude", "2026-03-29T22:00:00Z", 9.0),
            ],
            hourly_days: vec![frame, empty],
        }
    }

    #[test]
    fn day_ordinals_are_strict_and_round_trip() {
        assert_eq!(day_key(ord("2024-02-29")), "2024-02-29");
        assert_eq!(day_ordinal("2026-02-29"), None);
        assert_eq!(day_ordinal("2026-3-1"), None);
    }

    #[test]
    fn unit_switches_at_45_and_180_days() {
        assert_eq!(overview_unit(45), Unit::Day);
        assert_eq!(overview_unit(46), Unit::Week);
        assert_eq!(overview_unit(180), Unit::Week);
        assert_eq!(overview_unit(181), Unit::Month);
    }

    #[test]
    fn week_and_month_edges() {
        // 2026-04-15 is a Wednesday.
        assert_eq!(
            unit_start(ord("2026-04-15"), Unit::Week, 1),
            ord("2026-04-13")
        );
        assert_eq!(
            unit_start(ord("2026-04-15"), Unit::Week, 0),
            ord("2026-04-12")
        );
        assert_eq!(
            unit_end(ord("2026-04-15"), Unit::Week, 1),
            ord("2026-04-20")
        );
        let feb_start = unit_start(ord("2024-02-10"), Unit::Month, FIRST_WEEKDAY);
        assert_eq!(feb_start, ord("2024-02-01"));
        assert_eq!(
            unit_end(feb_start, Unit::Month, FIRST_WEEKDAY) - feb_start,
            29
        );
    }

    #[test]
    fn daily_model_stacks_sources_and_picks_first_peak() {
        let model = build_daily_trend_model(&fixture(), None, None).expect("model");
        assert_eq!(model.unit, Unit::Day);
        assert_eq!(model.slots.len(), 30);
        let keys: Vec<i64> = model.buckets.iter().map(|b| b.key).collect();
        assert_eq!(keys, vec![ord("2026-03-02"), ord("2026-03-05")]);
        assert_eq!(
            model.buckets[0].segments,
            vec![
                Segment {
                    source_id: "claude".into(),
                    cost: 3.0,
                    start: 0.0,
                    end: 3.0
                },
                Segment {
                    source_id: "codex".into(),
                    cost: 2.0,
                    start: 3.0,
                    end: 5.0
                },
            ]
        );
        assert_eq!(model.total, Some(10.0));
        assert_eq!(model.peak, Some(0));
        assert!((model.y_max - 5.75).abs() < 1e-9);
    }

    #[test]
    fn isolating_a_source_keeps_only_its_points() {
        let model = build_daily_trend_model(&fixture(), None, Some("claude")).expect("model");
        assert_eq!(model.buckets.len(), 1);
        assert_eq!(model.buckets[0].key, ord("2026-03-02"));
        assert_eq!(model.total, Some(3.0));
        assert_eq!(model.slots.len(), 30);
    }

    #[test]
    fn no_drawable_points_leave_no_total_or_peak() {
        let t = trend(
            "2026-03-01",
            "2026-03-03",
            claude_codex(),
            vec![
                daily("claude", "2026-03-02", None),
                daily("codex", "2026-03-03", Some(0.0)),
            ],
        );
        let model = build_daily_trend_model(&t, None, None).expect("model");
        assert!(model.buckets.is_empty());
        assert_eq!((model.total, model.peak), (None, None));
    }

    #[test]
    fn partial_first_week_is_clipped_to_the_window() {
        // 2026-03-04 (Wed) to 2026-05-02: 60 days, so weekly buckets. Sunday 2026-03-01 starts the first one.
        let t = trend(
            "2026-03-04",
            "2026-05-02",
            claude_codex(),
            vec![
                daily("codex", "2026-03-02", Some(50.0)),
                daily("codex", "2026-03-05", Some(4.0)),
            ],
        );
        let model = build_daily_trend_model(&t, None, None).expect("model");
        assert_eq!(model.unit, Unit::Week);
        assert_eq!(
            (model.slots[0].start, model.slots[0].end),
            (ord("2026-03-01"), ord("2026-03-08"))
        );
        assert_eq!(model.buckets.len(), 1);
        assert_eq!(model.buckets[0].total, 4.0);
        assert_eq!(
            drill_target(&model, model.slots[0].key, &[]),
            Some(Drill::Interval(Range {
                start: ord("2026-03-04"),
                end: ord("2026-03-08")
            }))
        );
    }

    #[test]
    fn focused_build_uses_day_units() {
        let t = trend(
            "2026-03-01",
            "2026-04-29",
            claude_codex(),
            vec![daily("codex", "2026-03-10", Some(1.0))],
        );
        let focus = Range {
            start: ord("2026-03-01"),
            end: ord("2026-03-31"),
        };
        let model = build_daily_trend_model(&t, Some(focus), None).expect("model");
        assert_eq!(model.unit, Unit::Day);
        assert_eq!(model.slots.len(), 30);
    }

    #[test]
    fn day_drill_needs_an_hourly_day() {
        let model = build_daily_trend_model(&fixture(), None, None).expect("model");
        let key = ord("2026-03-29");
        assert_eq!(drill_target(&model, key, &[]), None);
        assert_eq!(
            drill_target(&model, key, &["2026-03-29".to_string()]),
            Some(Drill::Day("2026-03-29".into()))
        );
    }

    #[test]
    fn tick_stride_thins_long_axes() {
        assert_eq!(tick_stride(&bare(Unit::Day, 7)), 1);
        assert_eq!(tick_stride(&bare(Unit::Day, 8)), 3);
        assert_eq!(tick_stride(&bare(Unit::Day, 15)), 7);
        assert_eq!(tick_stride(&bare(Unit::Day, 60)), 7);
        assert_eq!(tick_stride(&bare(Unit::Week, 28)), 1);
        assert_eq!(tick_stride(&bare(Unit::Week, 29)), 2);
        assert_eq!(tick_stride(&bare(Unit::Month, 120)), 1);
        assert_eq!(tick_stride(&bare(Unit::Month, 121)), 2);
    }

    #[test]
    fn daily_ticks_follow_the_stride() {
        let model = build_daily_trend_model(&fixture(), None, None).expect("model");
        let ticks = daily_ticks(&model, |slot| day_key(slot.key));
        assert_eq!(ticks.len(), 5);
        assert_eq!(ticks[1].label, "2026-03-08");
    }

    #[test]
    fn hourly_model_handles_the_spring_forward_day() {
        let t = berlin_day();
        let model = build_hourly_trend_model(&t, "2026-03-29", None).expect("model");
        assert_eq!(model.slots.len(), 23);
        assert_eq!(model.total, Some(4.0));
        assert_eq!(
            hourly_time_zone_text(&model).as_deref(),
            Some("UTC+01:00 → UTC+02:00")
        );
        assert_eq!(hour_text(&model.slots[1]), "01:00 UTC+01:00");
        assert_eq!(hour_text(&model.slots[2]), "03:00 UTC+02:00");
        let labels: Vec<String> = hourly_ticks(&model).into_iter().map(|t| t.label).collect();
        assert_eq!(
            labels,
            [
                "00:00", "04:00", "08:00", "12:00", "16:00", "20:00", "24:00"
            ]
        );
        let codex = build_hourly_trend_model(&t, "2026-03-29", Some("codex")).expect("model");
        assert_eq!(codex.total, Some(0.5));
        assert!(build_hourly_trend_model(&t, "2026-03-01", None).is_none());
    }

    #[test]
    fn hourly_days_skip_frames_without_costed_hours() {
        let t = berlin_day();
        assert_eq!(hourly_days(&t), vec!["2026-03-29".to_string()]);
        let days = vec!["a".to_string(), "b".to_string()];
        assert_eq!(
            focused_hourly_day(&days, Some("a"), Some("b")),
            Some("a".into())
        );
        assert_eq!(focused_hourly_day(&days, None, Some("a")), Some("a".into()));
        assert_eq!(focused_hourly_day(&days, Some("z"), None), Some("b".into()));
        assert_eq!(focused_hourly_day(&[], None, None), None);
    }

    #[test]
    fn utc_offsets_format_with_sign_and_minutes() {
        assert_eq!(utc_offset_text(0), "UTC");
        assert_eq!(utc_offset_text(330), "UTC+05:30");
        assert_eq!(utc_offset_text(-420), "UTC-07:00");
    }

    #[test]
    fn empty_state_separates_no_usage_from_unavailable() {
        let all_zero = trend(
            "2026-03-01",
            "2026-03-03",
            claude_codex(),
            vec![
                daily("claude", "2026-03-01", Some(0.0)),
                daily("claude", "2026-03-02", Some(0.0)),
                daily("claude", "2026-03-03", Some(0.0)),
            ],
        );
        let model = build_daily_trend_model(&all_zero, None, Some("claude")).expect("model");
        assert_eq!(
            empty_state(&all_zero, &model, Some("claude")),
            EmptyState::NoUsage
        );

        let gap = trend(
            "2026-03-01",
            "2026-03-03",
            claude_codex(),
            vec![
                daily("claude", "2026-03-01", Some(0.0)),
                daily("claude", "2026-03-02", Some(0.0)),
            ],
        );
        let model = build_daily_trend_model(&gap, None, Some("claude")).expect("model");
        assert_eq!(
            empty_state(&gap, &model, Some("claude")),
            EmptyState::Unavailable
        );

        let knowns = trend(
            "2026-03-01",
            "2026-03-03",
            vec![source("claude", "Claude", true)],
            Vec::new(),
        );
        let model = build_daily_trend_model(&knowns, None, None).expect("model");
        assert_eq!(empty_state(&knowns, &model, None), EmptyState::NoUsage);

        let none = trend("2026-03-01", "2026-03-03", Vec::new(), Vec::new());
        let model = build_daily_trend_model(&none, None, None).expect("model");
        assert_eq!(empty_state(&none, &model, None), EmptyState::Unavailable);

        let berlin = berlin_day();
        let hourly = build_hourly_trend_model(&berlin, "2026-03-29", None).expect("model");
        assert_eq!(empty_state(&berlin, &hourly, None), EmptyState::Unavailable);
    }

    #[test]
    fn isolation_toggles_and_resolves() {
        assert_eq!(
            toggle_isolated_source(None, "codex"),
            Some("codex".to_string())
        );
        assert_eq!(
            toggle_isolated_source(Some("codex"), "claude"),
            Some("claude".to_string())
        );
        assert_eq!(toggle_isolated_source(Some("codex"), "codex"), None);
        assert_eq!(
            resolve_isolated_source(Some("codex"), &claude_codex()),
            Some("codex".to_string())
        );
        assert_eq!(
            resolve_isolated_source(Some("codex"), &[source("claude", "Claude", false)]),
            None
        );
    }

    #[test]
    fn duplicate_display_names_are_numbered_by_id() {
        let sources = vec![
            source("codex:b", "Codex", false),
            source("codex:a", "Codex", false),
            source("claude", "Claude", false),
        ];
        assert_eq!(source_label(&sources[0], &sources), "Codex · 2");
        assert_eq!(source_label(&sources[1], &sources), "Codex · 1");
        assert_eq!(source_label(&sources[2], &sources), "Claude");
    }
}
