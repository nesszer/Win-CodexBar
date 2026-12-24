//! Bounded local Muse session history.
//!
//! Muse's subscription endpoint exposes quota windows but not historical token
//! usage.  The CLI records durable model turns in date-partitioned JSONL files;
//! this module reads those files without credentials and keeps only a bounded,
//! provider-owned cache of parsed events.

mod cache;
mod parse;
mod pricing;

use cache::{CachedFile, FileStamp, digest_bytes, file_stamp, load_cache, save_cache};
use parse::{parse_line, read_bounded_line_hashed};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::spend_contract::{CustomPricing, LocalCostEstimate, LocalHistoryCoverage};

const CACHE_VERSION: u32 = 3;
const CACHE_FILE: &str = "muse-sessions-v1.json";
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 20_000;
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_RETAINED_EVENT_BYTES: usize = 16 * 1024 * 1024;
const SCAN_BUDGET: Duration = Duration::from_secs(30);

#[cfg(test)]
thread_local! {
    static PARSE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn reset_parse_calls() {
    PARSE_CALLS.with(|calls| calls.set(0));
}

#[cfg(test)]
fn parse_calls() -> usize {
    PARSE_CALLS.with(std::cell::Cell::get)
}

#[derive(Debug, Clone, PartialEq)]
pub struct DailyUsage {
    pub day: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub request_count: u32,
    pub models: Vec<(String, u64)>,
    pub cost_usd: Option<f64>,
    pub unpriced_count: u32,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub daily: Vec<DailyUsage>,
    pub total_tokens: Option<u64>,
    pub today_tokens: Option<u64>,
    pub session_count: usize,
    pub top_model: Option<String>,
    pub coverage: LocalHistoryCoverage,
    pub cost_estimate: LocalCostEstimate,
    /// False when two records share an event id but disagree. The first count
    /// is then arbitrary, so nothing from the scan is published.
    pub trustworthy: bool,
}

impl From<Report> for crate::spend_contract::LocalTokenHistorySummary {
    fn from(report: Report) -> Self {
        if !report.trustworthy {
            return Self::withheld();
        }
        Self {
            total_tokens: report.total_tokens.unwrap_or(0),
            session_count: report.session_count,
            coverage: report.coverage,
            cost_estimate: report.cost_estimate,
            ..Default::default()
        }
        .with_lower_bound_if_partial()
    }
}

impl Report {
    pub fn is_available(&self) -> bool {
        self.trustworthy && self.coverage != LocalHistoryCoverage::Unavailable
    }

    pub fn is_complete(&self) -> bool {
        self.coverage == LocalHistoryCoverage::Complete
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Event {
    id: String,
    day: String,
    model: String,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    reasoning_tokens: u64,
    total_tokens: u64,
}
impl Event {
    fn is_valid(&self) -> bool {
        !self.id.is_empty()
            && !self.model.is_empty()
            && self.cache_read_tokens <= self.input_tokens
            && self.cache_write_tokens <= self.input_tokens
            && self.reasoning_tokens <= self.output_tokens
            && self.input_tokens.checked_add(self.output_tokens) == Some(self.total_tokens)
    }
}

struct ScanState<'a> {
    started: SystemTime,
    files: usize,
    bytes: u64,
    retained_event_bytes: usize,
    cancelled: Option<&'a AtomicBool>,
}

impl ScanState<'_> {
    fn check(&self) -> bool {
        if self
            .cancelled
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return true;
        }
        SystemTime::now()
            .duration_since(self.started)
            .map(|elapsed| elapsed >= SCAN_BUDGET)
            .unwrap_or(false)
    }

    fn charge_file(&mut self, bytes: u64) -> bool {
        if self.check() || self.files >= MAX_FILES {
            return false;
        }
        self.files += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.bytes <= MAX_TOTAL_BYTES
    }

    fn charge_event(&mut self, event: &Event) -> bool {
        let estimate = 512usize.saturating_add(
            event
                .id
                .len()
                .saturating_add(event.model.len())
                .saturating_mul(6),
        );
        self.retained_event_bytes = self.retained_event_bytes.saturating_add(estimate);
        self.retained_event_bytes <= MAX_RETAINED_EVENT_BYTES
    }
}

fn sessions_root() -> PathBuf {
    if let Some(path) = std::env::var_os("MUSE_SESSIONS_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local").join("share"))
        .join("muse")
        .join("sessions")
}

fn cache_root() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("CodexBar")
}

/// Daily token totals for the last `days` calendar days, ascending. A complete
/// scan gets a zero slot for each day that has no events. A partial scan keeps
/// only the reported days, because an unscanned day is unknown, not idle. An
/// empty report stays empty, so the chart keeps its empty state when no local
/// history exists.
pub fn token_history_slots(report: &Report, days: u32) -> Vec<(String, u64)> {
    let end = crate::cost_reporting_period::cost_bucket_zone().date(Utc::now());
    fill_token_slots(&report.daily, report.is_complete(), end, days)
}

fn fill_token_slots(
    daily: &[DailyUsage],
    complete: bool,
    end: NaiveDate,
    days: u32,
) -> Vec<(String, u64)> {
    if !complete {
        return daily
            .iter()
            .map(|day| (day.day.clone(), day.total_tokens))
            .collect();
    }
    if daily.is_empty() {
        return Vec::new();
    }
    let tokens_by_day: HashMap<&str, u64> = daily
        .iter()
        .map(|day| (day.day.as_str(), day.total_tokens))
        .collect();
    (0..days)
        .rev()
        .map(|days_ago| {
            let day = (end - chrono::Duration::days(i64::from(days_ago))).to_string();
            let tokens = tokens_by_day.get(day.as_str()).copied().unwrap_or(0);
            (day, tokens)
        })
        .collect()
}

fn day_window(days: u32) -> (String, String) {
    let days = crate::cost_reporting_period::clamp_window_days(days);
    let today = crate::cost_reporting_period::cost_bucket_zone().date(Utc::now());
    (
        (today - chrono::Duration::days(i64::from(days - 1))).to_string(),
        today.to_string(),
    )
}

fn discover(root: &Path, state: &mut ScanState) -> (Vec<PathBuf>, bool) {
    let mut files = Vec::new();
    let mut complete = true;
    let years = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return (files, false),
    };
    for year in years {
        let year = match year {
            Ok(entry) => entry,
            Err(_) => {
                complete = false;
                continue;
            }
        };
        if state.check() {
            return (files, false);
        }
        let year_name = year.file_name().to_string_lossy().into_owned();
        if year_name.len() != 4 || year_name.parse::<u32>().is_err() {
            continue;
        }
        let months = match fs::read_dir(year.path()) {
            Ok(entries) => entries,
            Err(_) => {
                complete = false;
                continue;
            }
        };
        for month in months {
            let month = match month {
                Ok(entry) => entry,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            let month_name = month.file_name().to_string_lossy().into_owned();
            let Ok(month_number) = month_name.parse::<u32>() else {
                continue;
            };
            if month_name.len() != 2 || !(1..=12).contains(&month_number) {
                continue;
            }
            let days = match fs::read_dir(month.path()) {
                Ok(entries) => entries,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            for day in days {
                let day = match day {
                    Ok(entry) => entry,
                    Err(_) => {
                        complete = false;
                        continue;
                    }
                };
                let day_name = day.file_name().to_string_lossy().into_owned();
                let Ok(day_number) = day_name.parse::<u32>() else {
                    continue;
                };
                if day_name.len() != 2 || !(1..=31).contains(&day_number) {
                    continue;
                }
                let sessions = match fs::read_dir(day.path()) {
                    Ok(entries) => entries,
                    Err(_) => {
                        complete = false;
                        continue;
                    }
                };
                for session in sessions {
                    let session = match session {
                        Ok(entry) => entry,
                        Err(_) => {
                            complete = false;
                            continue;
                        }
                    };
                    if state.check() || files.len() >= MAX_FILES {
                        return (files, false);
                    }
                    let path = session.path().join("session.jsonl");
                    match fs::metadata(&path) {
                        Ok(metadata) if metadata.is_file() => files.push(path),
                        Ok(_) => {}
                        Err(_) => complete = false,
                    }
                }
            }
        }
    }
    (files, complete)
}

struct ParsedFile {
    events: Vec<Event>,
    complete: bool,
    digest: Option<String>,
    since_day: Option<String>,
    until_day: Option<String>,
}

fn parse_file(
    path: &Path,
    stamp: &FileStamp,
    state: &mut ScanState,
    since: &str,
    until: &str,
) -> ParsedFile {
    #[cfg(test)]
    PARSE_CALLS.with(|calls| calls.set(calls.get() + 1));
    let incomplete = |events: Vec<Event>, since_day, until_day| ParsedFile {
        events,
        complete: false,
        digest: None,
        since_day,
        until_day,
    };
    if stamp.length > MAX_FILE_BYTES || !state.charge_file(stamp.length) {
        return incomplete(Vec::new(), None, None);
    }
    let Ok(file) = fs::File::open(path) else {
        return incomplete(Vec::new(), None, None);
    };
    let mut reader = BufReader::new(file);
    let mut events = Vec::new();
    let mut hasher = Sha256::new();
    let mut complete = true;
    let mut saw_in_window_event = false;
    let mut saw_invalid_line = false;
    let mut since_day = None;
    let mut until_day = None;
    loop {
        let line = match read_bounded_line_hashed(&mut reader, MAX_LINE_BYTES, &mut hasher) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(_) => return incomplete(events, since_day, until_day),
        };
        if line.is_empty() {
            complete = false;
            if state.check() {
                return incomplete(events, since_day, until_day);
            }
            continue;
        }
        match parse_line(&line) {
            Ok(Some(event)) => {
                if event.day.as_str() < since {
                    since_day = Some(since.to_string());
                    continue;
                }
                if event.day.as_str() > until {
                    until_day = Some(until.to_string());
                    continue;
                }
                saw_in_window_event = true;
                if !state.charge_event(&event) {
                    return incomplete(events, since_day, until_day);
                }
                events.push(event);
            }
            Ok(None) => {}
            Err(()) => saw_invalid_line = true,
        }
        if state.check() {
            return incomplete(events, since_day, until_day);
        }
    }
    if saw_invalid_line && saw_in_window_event {
        complete = false;
    }
    let stable = file_stamp(path).as_ref() == Some(stamp);
    let digest = stable.then(|| format!("{:x}", hasher.finalize()));
    ParsedFile {
        events,
        complete,
        digest,
        since_day,
        until_day,
    }
}

fn add_checked(target: &mut u64, value: u64) -> bool {
    if let Some(next) = target.checked_add(value) {
        *target = next;
        true
    } else {
        false
    }
}

pub fn scan(days: u32, cancel: Option<&AtomicBool>) -> Report {
    let (since, until) = day_window(days);
    let root = sessions_root();
    let cache = cache_root();
    let custom_pricing = CustomPricing::load();
    scan_in_with_pricing(&root, &cache, &since, &until, cancel, &custom_pricing)
}

pub fn scan_in(
    root: &Path,
    cache_root: &Path,
    since: &str,
    until: &str,
    cancel: Option<&AtomicBool>,
) -> Report {
    scan_in_with_pricing(
        root,
        cache_root,
        since,
        until,
        cancel,
        &CustomPricing::default(),
    )
}

/// A scan that cannot vouch for its rows: known to be incomplete, no numbers.
fn withheld_report() -> Report {
    Report {
        daily: Vec::new(),
        total_tokens: None,
        today_tokens: None,
        session_count: 0,
        top_model: None,
        coverage: LocalHistoryCoverage::Partial,
        cost_estimate: LocalCostEstimate::default(),
        trustworthy: false,
    }
}

fn scan_in_with_pricing(
    root: &Path,
    cache_root: &Path,
    since: &str,
    until: &str,
    cancel: Option<&AtomicBool>,
    custom_pricing: &CustomPricing,
) -> Report {
    // Only a missing root is empty; any other failure hides usage.
    let metadata = fs::metadata(root);
    if let Err(error) = &metadata
        && !matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        )
    {
        return withheld_report();
    }
    if !metadata.is_ok_and(|metadata| metadata.is_dir()) {
        return Report {
            daily: Vec::new(),
            total_tokens: None,
            today_tokens: None,
            session_count: 0,
            top_model: None,
            coverage: LocalHistoryCoverage::Unavailable,
            cost_estimate: LocalCostEstimate::default(),
            trustworthy: true,
        };
    }
    let mut state = ScanState {
        started: SystemTime::now(),
        files: 0,
        bytes: 0,
        retained_event_bytes: 0,
        cancelled: cancel,
    };
    let mut cache_data = load_cache(cache_root, root);
    // A different line limit can change which records the parser sees, even at the same stamp.
    let mut cache_changed = cache_data.line_byte_limit != Some(MAX_LINE_BYTES);
    if cache_data.line_byte_limit != Some(MAX_LINE_BYTES) {
        cache_data.files.clear();
    }
    cache_data.line_byte_limit = Some(MAX_LINE_BYTES);
    let (paths, discovery_complete) = discover(root, &mut state);
    let paths_discovered = paths.len();
    let discovered: HashSet<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let mut seen = HashMap::<String, Event>::new();
    let mut days = BTreeMap::<String, DailyUsage>::new();
    let mut report_estimate = LocalCostEstimate::default();
    let mut complete = discovery_complete;
    let mut contradictory = false;
    let mut sessions_with_usage = 0_usize;
    for path in paths {
        let key = path.to_string_lossy().into_owned();
        let Some(stamp) = file_stamp(&path) else {
            complete = false;
            let entry = CachedFile {
                stamp: None,
                events: Vec::new(),
                complete: false,
                digest: String::new(),
                since_day: None,
                until_day: None,
            };
            if cache_data.files.get(&key) != Some(&entry) {
                cache_data.files.insert(key, entry);
                cache_changed = true;
            }
            continue;
        };
        let cached = cache_data
            .files
            .get(&key)
            .filter(|entry| entry.stamp.as_ref() == Some(&stamp) && entry.covers(since, until))
            .filter(|entry| entry.events.iter().all(Event::is_valid))
            .filter(|entry| {
                digest_bytes(&path, &stamp, &mut state).as_deref() == Some(entry.digest.as_str())
            })
            .cloned();
        let (events, file_complete) = if let Some(entry) = cached {
            (entry.events, entry.complete)
        } else {
            let ParsedFile {
                events,
                complete: file_complete,
                digest,
                since_day,
                until_day,
            } = parse_file(&path, &stamp, &mut state, since, until);
            let entry = match digest {
                Some(digest) => CachedFile {
                    stamp: Some(stamp.clone()),
                    events: events.clone(),
                    complete: file_complete,
                    digest,
                    since_day,
                    until_day,
                },
                None => CachedFile {
                    stamp: None,
                    events: Vec::new(),
                    complete: false,
                    digest: String::new(),
                    since_day: None,
                    until_day: None,
                },
            };
            if cache_data.files.get(&key) != Some(&entry) {
                cache_data.files.insert(key, entry);
                cache_changed = true;
            }
            (events, file_complete)
        };
        complete &= file_complete;
        let mut file_had_usage = false;
        for event in events
            .into_iter()
            .filter(|event| event.day.as_str() >= since && event.day.as_str() <= until)
        {
            if let Some(previous) = seen.get(&event.id) {
                if previous != &event {
                    complete = false;
                    contradictory = true;
                }
                continue;
            }
            file_had_usage = true;
            seen.insert(event.id.clone(), event.clone());
            let day = days.entry(event.day.clone()).or_insert_with(|| DailyUsage {
                day: event.day.clone(),
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 0,
                request_count: 0,
                models: Vec::new(),
                cost_usd: None,
                unpriced_count: 0,
            });
            let model_idx = day
                .models
                .iter()
                .position(|(model, _)| model == &event.model);
            let model_total = model_idx.map(|idx| day.models[idx].1).unwrap_or(0);
            let valid = add_checked(&mut day.input_tokens, event.input_tokens)
                && add_checked(&mut day.output_tokens, event.output_tokens)
                && add_checked(&mut day.cache_read_tokens, event.cache_read_tokens)
                && add_checked(&mut day.cache_write_tokens, event.cache_write_tokens)
                && add_checked(&mut day.reasoning_tokens, event.reasoning_tokens)
                && add_checked(&mut day.total_tokens, event.total_tokens)
                && day
                    .request_count
                    .checked_add(1)
                    .map(|next| {
                        day.request_count = next;
                        true
                    })
                    .unwrap_or(false)
                && model_total
                    .checked_add(event.total_tokens)
                    .map(|next| {
                        if let Some(idx) = model_idx {
                            day.models[idx].1 = next;
                        } else {
                            day.models.push((event.model.clone(), next));
                        }
                        true
                    })
                    .unwrap_or(false);
            complete &= valid;
            let cost = pricing::estimate(&event, custom_pricing);
            report_estimate.record_list_price(Some(&event.model), cost);
            let mut priced = false;
            if let Some(cost) = cost {
                let subtotal = day.cost_usd.unwrap_or(0.0) + cost;
                if subtotal.is_finite() {
                    day.cost_usd = Some(subtotal);
                    priced = true;
                } else {
                    complete = false;
                }
            }
            if !priced {
                day.unpriced_count = day.unpriced_count.saturating_add(1);
            }
        }
        if file_had_usage {
            sessions_with_usage = sessions_with_usage.saturating_add(1);
        }
        if state.check() {
            complete = false;
            break;
        }
    }
    // A finished directory walk tells us which files disappeared even when coverage
    // stays partial or the scan later stops on its budget; unvisited paths are still
    // in `discovered`, so they are kept.
    if discovery_complete {
        let before = cache_data.files.len();
        cache_data.files.retain(|path, _| discovered.contains(path));
        if cache_data.files.len() < before {
            cache_changed = true;
        }
    }
    if cache_changed {
        save_cache(cache_root, root, cache_data);
    }

    if contradictory {
        return withheld_report();
    }

    let mut daily: Vec<_> = days.into_values().collect();
    daily.sort_by(|a, b| a.day.cmp(&b.day));
    let total_tokens = daily
        .iter()
        .try_fold(0u64, |total, day| total.checked_add(day.total_tokens));
    if total_tokens.is_none() {
        complete = false;
    }
    let today = daily
        .last()
        .filter(|day| day.day == until)
        .map(|day| day.total_tokens);
    let mut model_totals = BTreeMap::<String, u64>::new();
    for day in &daily {
        for (model, total) in &day.models {
            *model_totals.entry(model.clone()).or_default() = model_totals
                .get(model)
                .copied()
                .unwrap_or(0)
                .saturating_add(*total);
        }
    }
    let top_model = model_totals
        .into_iter()
        .max_by_key(|(_, total)| *total)
        .map(|(model, _)| model);
    let coverage = if paths_discovered == 0 {
        if discovery_complete {
            LocalHistoryCoverage::Unavailable
        } else {
            LocalHistoryCoverage::Partial
        }
    } else if complete {
        LocalHistoryCoverage::Complete
    } else {
        LocalHistoryCoverage::Partial
    };
    Report {
        daily,
        total_tokens,
        today_tokens: today,
        session_count: sessions_with_usage,
        top_model,
        coverage,
        cost_estimate: report_estimate,
        trustworthy: true,
    }
}

#[cfg(test)]
mod slot_tests {
    use super::*;

    fn day(day: &str, total_tokens: u64) -> DailyUsage {
        DailyUsage {
            day: day.to_string(),
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens,
            request_count: 1,
            models: Vec::new(),
            cost_usd: None,
            unpriced_count: 0,
        }
    }

    #[test]
    fn token_slots_keep_every_calendar_day_with_zero_for_idle_days() {
        let end = NaiveDate::from_ymd_opt(2026, 9, 10).unwrap();
        let daily = [day("2026-09-05", 100), day("2026-09-08", 50)];

        let slots = fill_token_slots(&daily, true, end, 7);

        assert_eq!(
            slots,
            vec![
                ("2026-09-04".to_string(), 0),
                ("2026-09-05".to_string(), 100),
                ("2026-09-06".to_string(), 0),
                ("2026-09-07".to_string(), 0),
                ("2026-09-08".to_string(), 50),
                ("2026-09-09".to_string(), 0),
                ("2026-09-10".to_string(), 0),
            ]
        );
    }

    #[test]
    fn token_slots_stay_empty_without_local_history() {
        let end = NaiveDate::from_ymd_opt(2026, 9, 10).unwrap();

        assert!(fill_token_slots(&[], true, end, 30).is_empty());
    }

    #[test]
    fn partial_scan_keeps_only_reported_days() {
        let end = NaiveDate::from_ymd_opt(2026, 9, 10).unwrap();
        let daily = [day("2026-09-05", 100), day("2026-09-08", 50)];

        let slots = fill_token_slots(&daily, false, end, 7);

        assert_eq!(
            slots,
            vec![
                ("2026-09-05".to_string(), 100),
                ("2026-09-08".to_string(), 50),
            ]
        );
    }
}

#[cfg(test)]
include!("tests.rs");
