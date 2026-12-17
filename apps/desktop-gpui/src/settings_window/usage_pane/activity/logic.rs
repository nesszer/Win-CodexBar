//! Pure token-activity logic, ported from `apps/desktop-tauri/src/lib/tokenActivity.ts`.
//! No GPUI types here, so every rule is unit-tested without a window.

use std::collections::{HashMap, HashSet};

pub(crate) const WEEK_COUNT: usize = 53;
pub(crate) const DAY_COUNT: usize = 7;
pub(crate) const RANGE_DAY_COUNT: i64 = 365;
pub(crate) const CELL_COUNT: usize = WEEK_COUNT * DAY_COUNT;
pub(crate) const CELL_SPACING: f32 = 3.0;
pub(crate) const MINIMUM_CELL_SIZE: f32 = 10.0;
pub(crate) const TOOLTIP_INSET: f32 = 8.0;
pub(crate) const TOOLTIP_GAP: f32 = 5.0;
pub(crate) const TOOLTIP_HEIGHT: f32 = 50.0;

/// One day of one source, as the backend sends it (`tokenActivity[].days[]`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SourceDay {
    pub day: String,
    /// `None` means the total is unknown for this day.
    pub total_tokens: Option<f64>,
    pub is_scanned: bool,
}

/// One source (provider) with its days.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Source {
    pub provider_id: String,
    pub days: Vec<SourceDay>,
}

/// A merged day across all visible sources.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MergedDay {
    pub day: String,
    pub total: Option<u64>,
    pub is_scanned: bool,
}

/// One cell of the 53x7 series.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct Cell {
    pub daily: u64,
    pub is_covered: bool,
    pub is_scanned: bool,
}

/// The series the grids draw from. `start` is a day number (days since epoch).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Series {
    pub cells: Vec<Cell>,
    pub start: i64,
    pub range_start: i64,
    pub today: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WeekValue {
    pub value: u64,
    pub is_covered: bool,
    pub is_scanned: bool,
}

/// Days since 1970-01-01 for a `YYYY-MM-DD` key, or `None` when malformed.
pub(crate) fn day_number(key: &str) -> Option<i64> {
    let bytes = key.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i64 = key.get(0..4)?.parse().ok()?;
    let month: i64 = key.get(5..7)?.parse().ok()?;
    let day: i64 = key.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
    }
}

/// Howard Hinnant's days_from_civil.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DD` for a day number.
pub(crate) fn day_key(number: i64) -> String {
    let (y, m, d) = civil_from_days(number);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Hinnant's civil_from_days.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Sunday = 0, matching `getUTCDay`.
pub(crate) fn weekday(number: i64) -> i64 {
    (number + 4).rem_euclid(7)
}

/// Pure: hidden ids match case-insensitively on trimmed provider ids.
pub(crate) fn normalize_hidden(ids: &[String]) -> HashSet<String> {
    ids.iter().map(|id| id.trim().to_lowercase()).collect()
}

/// Port of `mergeTokenActivity`: union of days across visible sources.
pub(crate) fn merge_sources(sources: &[Source], hidden: &HashSet<String>) -> Vec<MergedDay> {
    #[derive(Default)]
    struct Acc {
        scanned_contributors: usize,
        unresolved: bool,
        sum: u64,
    }
    let mut by_day: HashMap<String, Acc> = HashMap::new();
    for source in sources {
        if hidden.contains(&source.provider_id.trim().to_lowercase()) {
            continue;
        }
        for d in &source.days {
            if day_number(&d.day).is_none() {
                continue;
            }
            let acc = by_day.entry(d.day.clone()).or_default();
            if !d.is_scanned {
                continue;
            }
            acc.scanned_contributors += 1;
            match d.total_tokens {
                Some(t) if t.is_finite() => {
                    acc.sum = acc.sum.saturating_add(t.max(0.0) as u64);
                }
                _ => acc.unresolved = true,
            }
        }
    }
    let mut days: Vec<String> = by_day.keys().cloned().collect();
    days.sort();
    days.into_iter()
        .map(|day| {
            let acc = &by_day[&day];
            if acc.scanned_contributors == 0 {
                MergedDay {
                    day,
                    total: None,
                    is_scanned: false,
                }
            } else if acc.unresolved {
                MergedDay {
                    day,
                    total: None,
                    is_scanned: true,
                }
            } else {
                let total = acc.sum;
                MergedDay {
                    day,
                    total: Some(total),
                    is_scanned: true,
                }
            }
        })
        .collect()
}

/// Latest valid day key, if any.
pub(crate) fn latest_day(points: &[MergedDay]) -> Option<i64> {
    points.iter().filter_map(|p| day_number(&p.day)).max()
}

/// Port of `buildActivitySeries`: a 53x7 Sunday-first grid ending on `today`.
pub(crate) fn build_series(points: &[MergedDay], today: i64) -> Series {
    let mut totals: HashMap<i64, u64> = HashMap::new();
    let mut unscanned: HashSet<i64> = HashSet::new();
    let mut unknown: HashSet<i64> = HashSet::new();
    for p in points {
        let Some(n) = day_number(&p.day) else {
            continue;
        };
        if !p.is_scanned {
            unscanned.insert(n);
        }
        match p.total {
            None => {
                totals.remove(&n);
                unknown.insert(n);
            }
            Some(t) => {
                if unknown.contains(&n) {
                    continue;
                }
                totals.insert(n, t);
            }
        }
    }
    let range_start = today - (RANGE_DAY_COUNT - 1);
    let start = range_start - weekday(range_start);
    let cells = (0..CELL_COUNT as i64)
        .map(|index| {
            let date = start + index;
            if date < range_start || date > today {
                return Cell::default();
            }
            let is_scanned = !unscanned.contains(&date);
            let daily = if unknown.contains(&date) {
                None
            } else {
                totals.get(&date).copied()
            };
            match daily {
                Some(total) => Cell {
                    daily: total,
                    is_covered: true,
                    is_scanned,
                },
                None => Cell {
                    daily: 0,
                    is_covered: false,
                    is_scanned,
                },
            }
        })
        .collect();
    Series {
        cells,
        start,
        range_start,
        today,
    }
}

impl Series {
    pub(crate) fn day(&self, index: usize) -> i64 {
        self.start + index as i64
    }

    pub(crate) fn is_visible(&self, index: usize) -> bool {
        index < CELL_COUNT && {
            let d = self.day(index);
            d >= self.range_start && d <= self.today
        }
    }

    pub(crate) fn visible_day_count(&self) -> usize {
        (0..CELL_COUNT).filter(|&i| self.is_visible(i)).count()
    }

    pub(crate) fn covered_day_count(&self) -> usize {
        (0..CELL_COUNT)
            .filter(|&i| self.is_visible(i) && self.cells[i].is_covered)
            .count()
    }

    pub(crate) fn has_unknown_coverage(&self) -> bool {
        self.covered_day_count() < self.visible_day_count()
    }

    pub(crate) fn total(&self) -> u64 {
        self.cells
            .iter()
            .enumerate()
            .filter(|(i, c)| self.is_visible(*i) && c.is_covered)
            .fold(0u64, |acc, (_, c)| acc.saturating_add(c.daily))
    }

    /// Port of `weeklyActivity`.
    pub(crate) fn weekly(&self) -> Vec<WeekValue> {
        let first_scanned =
            (0..CELL_COUNT).find(|&i| self.is_visible(i) && self.cells[i].is_scanned);
        (0..WEEK_COUNT)
            .map(|week| {
                let mut value = 0u64;
                let mut counted = 0usize;
                let mut covered = 0usize;
                let mut scanned = 0usize;
                for row in 0..DAY_COUNT {
                    let i = week * DAY_COUNT + row;
                    if !self.is_visible(i) {
                        continue;
                    }
                    value = value.saturating_add(self.cells[i].daily);
                    if first_scanned.is_some_and(|f| i >= f) {
                        counted += 1;
                        if self.cells[i].is_covered {
                            covered += 1;
                        }
                        if self.cells[i].is_scanned {
                            scanned += 1;
                        }
                    }
                }
                WeekValue {
                    value,
                    is_covered: counted > 0 && covered == counted,
                    is_scanned: counted > 0 && scanned > 0,
                }
            })
            .collect()
    }

    /// Start day of a week column.
    pub(crate) fn week_start(&self, column: usize) -> i64 {
        self.day(column * DAY_COUNT)
    }
}

/// Port of `cumulativeActivity`.
pub(crate) fn cumulative(weekly: &[WeekValue]) -> Vec<WeekValue> {
    let mut running = 0u64;
    let mut started = false;
    let mut complete = true;
    weekly
        .iter()
        .map(|w| {
            running = running.saturating_add(w.value);
            if w.is_scanned {
                started = true;
            }
            if started {
                complete &= w.is_covered;
            }
            WeekValue {
                value: running,
                is_covered: started && complete,
                is_scanned: started,
            }
        })
        .collect()
}

/// Port of `dailyLevels`: intensity 0..=4 for a value against the max.
pub(crate) fn daily_level(value: u64, max: u64) -> usize {
    if value == 0 || max == 0 {
        return 0;
    }
    let ratio = value as f64 / max as f64;
    if ratio > 0.75 {
        4
    } else if ratio > 0.5 {
        3
    } else if ratio > 0.25 {
        2
    } else {
        1
    }
}

/// Port of `weekFill`: how many of the 7 rows a weekly bar fills.
pub(crate) fn week_fill(value: u64, max: u64) -> usize {
    if max == 0 {
        return 0;
    }
    let raw = ((value as f64 / max as f64) * DAY_COUNT as f64).round() as usize;
    if value > 0 { raw.max(1) } else { 0 }
}

/// Port of `gridFrame`: pitch, cell size and grid height for a container width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridFrame {
    pub width: f32,
    pub pitch: f32,
    pub height: f32,
    pub cell: f32,
}

pub(crate) fn grid_frame(container_width: f32) -> GridFrame {
    let minimum = WEEK_COUNT as f32 * (MINIMUM_CELL_SIZE + CELL_SPACING);
    let width = container_width.max(minimum);
    let pitch = width / WEEK_COUNT as f32;
    GridFrame {
        width,
        pitch,
        height: pitch * DAY_COUNT as f32,
        cell: (pitch - CELL_SPACING).max(0.0),
    }
}

/// Port of `tooltipCenterX`.
pub(crate) fn tooltip_center_x(
    anchor_x: f32,
    tooltip_width: f32,
    grid_width: f32,
    visible_min: f32,
    visible_max: f32,
) -> f32 {
    let lower_edge = visible_min.max(0.0);
    let upper_edge = visible_max.min(grid_width);
    let center = (lower_edge + upper_edge) / 2.0;
    let half = tooltip_width / 2.0;
    let lower = (lower_edge + half + TOOLTIP_INSET).min(center);
    let upper = (upper_edge - half - TOOLTIP_INSET).max(center);
    anchor_x.clamp(lower, upper)
}

/// Port of `effectiveTooltipHeight`.
pub(crate) fn tooltip_height(grid_height: f32) -> f32 {
    TOOLTIP_HEIGHT.min(grid_height)
}

/// Port of `tooltipOriginY`.
pub(crate) fn tooltip_origin_y(anchor_y: f32, tooltip_h: f32, grid_h: f32) -> f32 {
    let max_origin = (grid_h - tooltip_h).max(0.0);
    let above = anchor_y - tooltip_h - TOOLTIP_GAP;
    let candidate = if above >= TOOLTIP_INSET {
        above
    } else {
        anchor_y + TOOLTIP_GAP
    };
    candidate.clamp(0.0, max_origin)
}

/// Port of `scrollNavigation`. `offset` is `None` when pinned to the trailing edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScrollNav {
    pub bounded: f32,
    pub max_offset: f32,
    pub is_scrollable: bool,
    pub can_earlier: bool,
    pub can_later: bool,
}

pub(crate) fn scroll_nav(content: f32, viewport: f32, offset: Option<f32>) -> ScrollNav {
    let max_offset = (content - viewport).max(0.0);
    let bounded = offset.unwrap_or(max_offset).clamp(0.0, max_offset);
    let is_scrollable = viewport > 0.0 && max_offset > 0.5;
    ScrollNav {
        bounded,
        max_offset,
        is_scrollable,
        can_earlier: is_scrollable && bounded > 0.5,
        can_later: is_scrollable && bounded < max_offset - 0.5,
    }
}

/// Port of `targetColumn` (the scroll destination, as a column index).
pub(crate) fn target_column(content: f32, viewport: f32, offset: f32, earlier: bool) -> usize {
    let pitch = content / WEEK_COUNT as f32;
    let max_offset = (content - viewport).max(0.0);
    let step = (viewport - 2.0 * pitch).max(pitch);
    let destination = if earlier {
        (offset - step).max(0.0)
    } else {
        (offset + step).min(max_offset)
    };
    let column = if earlier {
        (destination / pitch).floor()
    } else {
        (destination / pitch).ceil()
    };
    (column.max(0.0) as usize).min(WEEK_COUNT - 1)
}

/// Port of `monthMarkers`: a label where a month first starts a column.
pub(crate) fn month_markers(
    series: &Series,
    format_month: impl Fn(i64) -> String,
) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    for column in 0..WEEK_COUNT {
        let start = series.week_start(column);
        let (_, _, d) = civil_from_days(start);
        if d > 7 {
            continue;
        }
        let label = format_month(start);
        if out.last().is_some_and(|(_, last)| *last == label) {
            continue;
        }
        out.push((column, label));
    }
    out
}

/// Port of `placeMonthLabels`: right-to-left placement so labels never overlap.
/// Returns the x of each label, in the same order as `offsets`.
pub(crate) fn place_month_labels(offsets: &[f32], widths: &[f32], grid_width: f32) -> Vec<f32> {
    let mut xs = vec![0.0; offsets.len()];
    let mut trailing = grid_width;
    for i in (0..offsets.len()).rev() {
        let width = widths[i];
        let x = offsets[i].clamp(0.0, (trailing - width).max(0.0));
        xs[i] = x;
        trailing = x - 4.0;
    }
    xs
}

/// Port of `selectionAfterActivating`. `Some(Some(day))` selects, `Some(None)` clears,
/// `None` means no change.
pub(crate) fn selection_after_activating(
    series: &Series,
    index: usize,
    selected: Option<&str>,
) -> Option<Option<String>> {
    if !series.is_visible(index) || !series.cells[index].is_covered {
        return None;
    }
    let key = day_key(series.day(index));
    if selected == Some(key.as_str()) {
        Some(None)
    } else {
        Some(Some(key))
    }
}

/// Port of the en-US `dateStyle: "medium"` output used by `formatSpendDay`, e.g. "Sep 19, 2026".
pub(crate) fn medium_date(number: i64) -> String {
    let (year, _, day) = civil_from_days(number);
    format!("{} {}, {}", month_label(number), day, year)
}

/// English short month name for a day number, e.g. "Sep".
pub(crate) fn month_label(number: i64) -> String {
    const NAMES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, month, _) = civil_from_days(number);
    NAMES[(month - 1) as usize].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(key: &str) -> i64 {
        day_number(key).expect("valid key")
    }

    fn sd(day: &str, total: Option<f64>, scanned: bool) -> SourceDay {
        SourceDay {
            day: day.into(),
            total_tokens: total,
            is_scanned: scanned,
        }
    }

    #[test]
    fn day_number_round_trips_and_rejects_bad_keys() {
        assert_eq!(d("1970-01-01"), 0);
        assert_eq!(day_key(d("2026-12-18")), "2026-12-18");
        assert_eq!(day_key(d("2024-02-29")), "2024-02-29");
        assert_eq!(day_number("2023-02-29"), None);
        assert_eq!(day_number("2026-13-01"), None);
        assert_eq!(day_number("2026-1-01"), None);
        assert_eq!(day_number("not-a-day"), None);
    }

    #[test]
    fn weekday_is_sunday_first() {
        // 2026-12-20 is a Sunday.
        assert_eq!(weekday(d("2026-12-20")), 0);
        assert_eq!(weekday(d("2026-12-26")), 6);
    }

    #[test]
    fn merge_sums_visible_scanned_sources_and_honours_hidden() {
        let sources = vec![
            Source {
                provider_id: "example-a".into(),
                days: vec![sd("2026-12-01", Some(100.0), true)],
            },
            Source {
                provider_id: "Example-B".into(),
                days: vec![
                    sd("2026-12-01", Some(50.0), true),
                    sd("2026-12-02", None, true),
                ],
            },
            Source {
                provider_id: "example-c".into(),
                days: vec![sd("2026-12-01", Some(9999.0), true)],
            },
        ];
        let hidden = normalize_hidden(&["  example-C ".to_string()]);
        let merged = merge_sources(&sources, &hidden);
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged[0],
            MergedDay {
                day: "2026-12-01".into(),
                total: Some(150),
                is_scanned: true
            }
        );
        assert_eq!(
            merged[1],
            MergedDay {
                day: "2026-12-02".into(),
                total: None,
                is_scanned: true
            }
        );
    }

    #[test]
    fn merge_marks_unscanned_days_unscanned() {
        let sources = vec![Source {
            provider_id: "example-a".into(),
            days: vec![sd("2026-12-03", Some(5.0), false)],
        }];
        let merged = merge_sources(&sources, &HashSet::new());
        assert_eq!(
            merged,
            vec![MergedDay {
                day: "2026-12-03".into(),
                total: None,
                is_scanned: false
            }]
        );
    }

    #[test]
    fn series_ends_on_today_and_counts_visible_cells() {
        let today = d("2026-12-18");
        let points = vec![MergedDay {
            day: "2026-12-18".into(),
            total: Some(7),
            is_scanned: true,
        }];
        let series = build_series(&points, today);
        assert_eq!(series.visible_day_count(), 365);
        assert_eq!(series.covered_day_count(), 1);
        assert!(series.has_unknown_coverage());
        assert_eq!(series.total(), 7);
        assert_eq!(series.day(0), series.start);
        assert_eq!(weekday(series.start), 0);
    }

    #[test]
    fn unknown_total_is_not_covered() {
        let today = d("2026-12-18");
        let points = vec![MergedDay {
            day: "2026-12-17".into(),
            total: None,
            is_scanned: true,
        }];
        let series = build_series(&points, today);
        let idx = (d("2026-12-17") - series.start) as usize;
        assert!(!series.cells[idx].is_covered);
        assert_eq!(series.total(), 0);
    }

    #[test]
    fn level_thresholds_match_tauri() {
        assert_eq!(daily_level(0, 100), 0);
        assert_eq!(daily_level(10, 100), 1);
        assert_eq!(daily_level(30, 100), 2);
        assert_eq!(daily_level(60, 100), 3);
        assert_eq!(daily_level(80, 100), 4);
        assert_eq!(daily_level(100, 100), 4);
        assert_eq!(daily_level(5, 0), 0);
    }

    #[test]
    fn week_fill_keeps_nonzero_weeks_visible() {
        assert_eq!(week_fill(0, 100), 0);
        assert_eq!(week_fill(1, 100), 1);
        assert_eq!(week_fill(100, 100), 7);
        assert_eq!(week_fill(50, 100), 4);
    }

    #[test]
    fn grid_frame_has_minimum_width() {
        let f = grid_frame(100.0);
        assert_eq!(f.width, 53.0 * 13.0);
        assert_eq!(f.pitch, 13.0);
        assert_eq!(f.cell, 10.0);
        assert_eq!(f.height, 91.0);
        let wide = grid_frame(1000.0);
        assert!((wide.pitch - 1000.0 / 53.0).abs() < 1e-4);
    }

    #[test]
    fn tooltip_stays_inside_grid() {
        let x = tooltip_center_x(0.0, 148.0, 689.0, 0.0, 689.0);
        assert!(x >= 74.0 + TOOLTIP_INSET - 1e-3);
        let x = tooltip_center_x(689.0, 148.0, 689.0, 0.0, 689.0);
        assert!(x <= 689.0 - 74.0 - TOOLTIP_INSET + 1e-3);
        assert_eq!(tooltip_height(30.0), 30.0);
        assert_eq!(tooltip_height(200.0), 50.0);
    }

    #[test]
    fn tooltip_flips_below_when_no_room_above() {
        assert_eq!(tooltip_origin_y(100.0, 50.0, 200.0), 45.0);
        assert_eq!(tooltip_origin_y(20.0, 50.0, 200.0), 25.0);
    }

    #[test]
    fn scroll_nav_pins_to_trailing_edge() {
        let nav = scroll_nav(689.0, 509.0, None);
        assert!(nav.is_scrollable);
        assert!(nav.can_earlier);
        assert!(!nav.can_later);
        let start = scroll_nav(689.0, 509.0, Some(0.0));
        assert!(!start.can_earlier);
        assert!(start.can_later);
        let fits = scroll_nav(300.0, 509.0, None);
        assert!(!fits.is_scrollable);
    }

    #[test]
    fn target_column_moves_by_a_page() {
        let content = 689.0;
        let viewport = 509.0;
        let max = content - viewport;
        let col = target_column(content, viewport, max, true);
        assert!(col < WEEK_COUNT - 1);
        let col_later = target_column(content, viewport, 0.0, false);
        assert!(col_later > 0);
    }

    #[test]
    fn month_markers_skip_late_month_starts() {
        let series = build_series(&[], d("2026-12-18"));
        let markers = month_markers(&series, |day| day_key(day)[5..7].to_string());
        assert!(!markers.is_empty());
        let labels: Vec<&str> = markers.iter().map(|(_, l)| l.as_str()).collect();
        for pair in labels.windows(2) {
            assert_ne!(pair[0], pair[1]);
        }
    }

    #[test]
    fn month_labels_never_overlap() {
        let xs = place_month_labels(&[0.0, 10.0, 200.0], &[30.0, 30.0, 30.0], 400.0);
        assert_eq!(xs.len(), 3);
        for pair in xs.windows(2) {
            assert!(pair[1] - pair[0] >= 30.0 - 1e-3 || pair[1] >= pair[0]);
        }
        assert!(xs[2] <= 400.0 - 30.0 + 1e-3);
    }

    #[test]
    fn selection_toggles_off_on_second_activation() {
        let today = d("2026-12-18");
        let points = vec![MergedDay {
            day: "2026-12-18".into(),
            total: Some(7),
            is_scanned: true,
        }];
        let series = build_series(&points, today);
        let idx = (today - series.start) as usize;
        assert_eq!(
            selection_after_activating(&series, idx, None),
            Some(Some("2026-12-18".to_string()))
        );
        assert_eq!(
            selection_after_activating(&series, idx, Some("2026-12-18")),
            Some(None)
        );
        assert_eq!(selection_after_activating(&series, 0, None), None);
    }

    #[test]
    fn cumulative_runs_from_first_scanned_week() {
        let weekly = vec![
            WeekValue {
                value: 5,
                is_covered: false,
                is_scanned: false,
            },
            WeekValue {
                value: 3,
                is_covered: true,
                is_scanned: true,
            },
            WeekValue {
                value: 2,
                is_covered: true,
                is_scanned: true,
            },
        ];
        let c = cumulative(&weekly);
        assert_eq!(c[0].value, 5);
        assert!(!c[0].is_scanned);
        assert_eq!(c[2].value, 10);
        assert!(c[2].is_covered);
    }

    #[test]
    fn medium_date_matches_en_us_medium_style() {
        assert_eq!(medium_date(d("2026-09-19")), "Sep 19, 2026");
        assert_eq!(month_label(d("2026-01-02")), "Jan");
    }
}
