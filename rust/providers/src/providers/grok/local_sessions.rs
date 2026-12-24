//! Local Grok CLI session activity for Usage & Spend (upstream #3085, #5605).
//!
//! Reads completed turns from the agent-host and legacy session layouts and
//! estimates API-equivalent costs at public rates or custom-pricing overrides.
//! Scans are bounded and reuse unchanged decoded turns in a process-local cache.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Days, Local, NaiveDate, TimeZone};
use serde_json::{Map, Value};

use crate::spend_contract::{
    CustomPricing, LocalCostEstimate, LocalHistoryCoverage, LocalTokenHistorySummary,
};

use super::local_pricing;

#[path = "local_subagents.rs"]
mod local_subagents;

const MAX_ENTRIES: usize = 20_000;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PASS_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 20_000;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
const SCAN_BUDGET: Duration = Duration::from_secs(5);
/// A turn at the cutoff may contain work that finished just before midnight.
const MAX_FOLD_GAP_SECS: i64 = 30 * 60;

#[derive(Debug, Clone, PartialEq)]
pub struct DailyBucket {
    pub day: String,
    pub total_tokens: u64,
    pub session_count: u32,
    pub models: Vec<String>,
    pub cost_usd: Option<f64>,
    pub unpriced_count: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub session_count: u32,
    pub total_tokens: u64,
    pub daily: Vec<DailyBucket>,
    pub cost_estimate: LocalCostEstimate,
    pub coverage: LocalHistoryCoverage,
    pub lower_bound: bool,
}

impl Summary {
    pub fn history(&self) -> LocalTokenHistorySummary {
        LocalTokenHistorySummary {
            total_tokens: self.total_tokens,
            session_count: self.session_count as usize,
            coverage: self.coverage,
            cost_estimate: self.cost_estimate.clone(),
            lower_bound: self.lower_bound,
        }
        .with_lower_bound_if_partial()
    }
}

pub fn summarize(lookback_days: u32) -> Summary {
    let pricing = CustomPricing::load();
    summarize_with_pricing(
        &grok_home(),
        lookback_days,
        Local::now(),
        &pricing,
        MAX_PASS_BYTES,
    )
}

fn grok_home() -> PathBuf {
    std::env::var("GROK_HOME")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".grok")))
        .unwrap_or_else(|| PathBuf::from(".grok"))
}

#[cfg(test)]
fn summarize_root(home: &Path, lookback_days: u32, now: DateTime<Local>) -> Summary {
    let pricing = CustomPricing::default();
    summarize_with_pricing(home, lookback_days, now, &pricing, MAX_PASS_BYTES)
}

fn summarize_with_pricing(
    home: &Path,
    lookback_days: u32,
    now: DateTime<Local>,
    pricing: &CustomPricing,
    remaining_bytes: u64,
) -> Summary {
    let mut scan = Scan {
        pricing,
        pricing_fingerprint: pricing_fingerprint(pricing),
        remaining_bytes,
        partial: false,
        deadline: Instant::now() + SCAN_BUDGET,
    };
    let (first_day, today) = calendar_day_window(now, lookback_days);
    let window_start = local_midnight(first_day, now);
    let window_end = today
        .checked_add_days(Days::new(1))
        .map(|day| local_midnight(day, now))
        .unwrap_or(now);
    let window = Window {
        start: window_start,
        end: window_end,
    };
    let scan_window = Window {
        start: window_start - chrono::Duration::seconds(MAX_FOLD_GAP_SECS),
        end: window_end,
    };
    let mut sessions = scan.sessions(home, &scan_window);
    local_subagents::reconcile_children(&mut scan, &mut sessions, &scan_window);
    let mut total_tokens = 0u64;
    let mut days: BTreeMap<String, Day> = BTreeMap::new();
    let mut cost_estimate = LocalCostEstimate::default();
    let mut session_count = 0u32;
    for session in sessions.values() {
        let mut session_days = BTreeSet::new();
        let mut session_has_turn = false;
        for turn in &session.turns {
            if !window.contains(turn.ended_at) {
                continue;
            }
            let Some(next) = total_tokens.checked_add(turn.tokens) else {
                scan.partial = true;
                continue;
            };
            total_tokens = next;
            scan.partial |= turn.partial;
            let day = turn.ended_at.format("%Y-%m-%d").to_string();
            days.entry(day.clone()).or_default().add(turn);
            session_days.insert(day);
            session_has_turn = true;
            let model = (turn.models.len() == 1).then(|| turn.models[0].as_str());
            cost_estimate.record_list_price(model, turn.cost_usd);
        }
        if session_has_turn {
            session_count = session_count.saturating_add(1);
        }
        for day in session_days {
            if let Some(bucket) = days.get_mut(&day) {
                bucket.sessions = bucket.sessions.saturating_add(1);
            }
        }
    }
    let daily: Vec<DailyBucket> = days
        .into_iter()
        .map(|(day, bucket)| bucket.bucket(day))
        .collect();
    let coverage = if scan.partial {
        LocalHistoryCoverage::Partial
    } else if daily.is_empty() {
        LocalHistoryCoverage::Unavailable
    } else {
        LocalHistoryCoverage::Complete
    };
    Summary {
        session_count,
        total_tokens,
        daily,
        cost_estimate,
        coverage,
        lower_bound: coverage == LocalHistoryCoverage::Partial && total_tokens > 0,
    }
}

#[derive(Clone, Copy)]
struct Window {
    start: DateTime<Local>,
    end: DateTime<Local>,
}

impl Window {
    fn contains(self, instant: DateTime<Local>) -> bool {
        instant >= self.start && instant < self.end
    }
}

#[derive(Default)]
struct Day {
    sessions: u32,
    tokens: u64,
    models: BTreeMap<String, u32>,
    cost_usd: f64,
    estimated: u32,
    unpriced: u32,
}

impl Day {
    fn add(&mut self, turn: &Turn) {
        self.tokens = self.tokens.saturating_add(turn.tokens);
        for model in &turn.models {
            *self.models.entry(model.clone()).or_default() += 1;
        }
        if let Some(cost) = turn.cost_usd {
            self.cost_usd += cost;
            self.estimated = self.estimated.saturating_add(1);
        } else {
            self.unpriced = self.unpriced.saturating_add(1);
        }
    }

    fn bucket(self, day: String) -> DailyBucket {
        let mut models: Vec<(String, u32)> = self.models.into_iter().collect();
        models.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        DailyBucket {
            day,
            total_tokens: self.tokens,
            session_count: self.sessions,
            models: models.into_iter().map(|(model, _)| model).collect(),
            cost_usd: (self.estimated > 0).then_some(self.cost_usd),
            unpriced_count: self.unpriced,
        }
    }
}

#[derive(Debug, Clone)]
struct Turn {
    ended_at: DateTime<Local>,
    tokens: u64,
    models: Vec<String>,
    partial: bool,
    cost_usd: Option<f64>,
}

type TurnKey = (DateTime<Local>, u64, Vec<String>);

#[derive(Debug, Clone, Default)]
struct Session {
    turns: Vec<Turn>,
    parent: Option<String>,
    signals: bool,
}

impl Session {
    fn merge_migrated_turns(&mut self, newer: &Session) {
        let mut copies: BTreeMap<TurnKey, Vec<&Turn>> = BTreeMap::new();
        for turn in &newer.turns {
            copies
                .entry((turn.ended_at, turn.tokens, turn.models.clone()))
                .or_default()
                .push(turn);
        }
        for turn in &mut self.turns {
            let key = (turn.ended_at, turn.tokens, turn.models.clone());
            let Some(copy) = copies.get_mut(&key).and_then(Vec::pop) else {
                continue;
            };
            if copy.cost_usd.is_some() {
                turn.cost_usd = copy.cost_usd;
            }
            turn.partial |= copy.partial;
        }
        for remaining in copies.into_values() {
            self.turns.extend(remaining.into_iter().cloned());
        }
    }
}

fn root_is_missing(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

struct Scan<'a> {
    pricing: &'a CustomPricing,
    pricing_fingerprint: String,
    remaining_bytes: u64,
    partial: bool,
    deadline: Instant,
}

impl Scan<'_> {
    fn sessions(&mut self, home: &Path, window: &Window) -> BTreeMap<String, Session> {
        let mut result = BTreeMap::new();
        let mut visited = 0usize;
        let mut stopped = false;
        for (relative, depth) in [("agent-host/sessions", 1usize), ("sessions", 2usize)] {
            if stopped {
                break;
            }
            let root = home.join(relative);
            match fs::metadata(&root) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => continue,
                Err(error) => {
                    // Only a missing root is empty; any other failure hides usage.
                    self.partial |= !root_is_missing(&error);
                    continue;
                }
            }
            self.walk(
                &root,
                1,
                depth,
                &mut visited,
                &mut stopped,
                &mut result,
                window,
            );
        }
        result
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "recursive session walk passes its shared scan state"
    )]
    fn walk(
        &mut self,
        dir: &Path,
        level: usize,
        target_depth: usize,
        visited: &mut usize,
        stopped: &mut bool,
        result: &mut BTreeMap<String, Session>,
        window: &Window,
    ) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => {
                self.partial = true;
                return;
            }
        };
        for entry in entries {
            if *stopped {
                return;
            }
            let Ok(entry) = entry else {
                self.partial = true;
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            *visited += 1;
            if *visited > MAX_ENTRIES || Instant::now() >= self.deadline {
                self.partial = true;
                *stopped = true;
                return;
            }
            let path = entry.path();
            if level == target_depth {
                if path.is_dir() {
                    self.visit_session(&path, target_depth == 2, result, window);
                }
            } else if path.is_dir() {
                self.walk(
                    &path,
                    level + 1,
                    target_depth,
                    visited,
                    stopped,
                    result,
                    window,
                );
            }
        }
    }

    fn visit_session(
        &mut self,
        dir: &Path,
        legacy: bool,
        result: &mut BTreeMap<String, Session>,
        window: &Window,
    ) {
        let Some(id) = dir.file_name().and_then(|name| name.to_str()) else {
            return;
        };
        let id = id.to_string();
        let mut session = self.read(&dir.join("usage.json"), window, legacy);
        if legacy && session.is_none() && !result.contains_key(&id) {
            session = self.read(&dir.join("signals.json"), window, true);
        }
        let Some(mut session) = session else {
            return;
        };
        if session.turns.is_empty() {
            return;
        }
        if let Some(other) = result.get(&id) {
            session.merge_migrated_turns(other);
        }
        result.insert(id, session);
    }

    fn read(&mut self, path: &Path, window: &Window, legacy: bool) -> Option<Session> {
        let signals = path.file_name().and_then(|name| name.to_str()) == Some("signals.json");
        let stamp = FileStamp::read_at(path)?;
        let modified = stamp.modified_local()?;
        if modified < window.start || (signals && modified >= window.end) {
            return None;
        }
        let metadata_path = path.parent()?.join("summary.json");
        let summary_stamp = if legacy {
            FileStamp::read_at(&metadata_path)
        } else {
            None
        };
        let fingerprint = if signals {
            String::new()
        } else {
            self.pricing_fingerprint.clone()
        };
        if let Some(cached) = cache_get(path)
            && cached.stamp == stamp
            && cached.summary == summary_stamp
            && cached.pricing == fingerprint
        {
            self.partial |= cached.partial;
            return (!cached.session.turns.is_empty()).then_some(cached.session);
        }
        if stamp.size > MAX_FILE_BYTES || stamp.size > self.remaining_bytes {
            // A skipped log is not a legacy session. Signals would move its
            // lifetime total into today.
            self.partial = true;
            return Some(Session::default());
        }
        let json = self.object(path, &stamp)?;
        let pricing = self.pricing;
        let (turns, mut incomplete) = if signals {
            let turns = signals_turns(&json, modified);
            let incomplete = turns.is_empty();
            (turns, incomplete)
        } else {
            let records = json.get("turns").and_then(Value::as_array);
            let turns: Vec<Turn> = records
                .map(|records| {
                    records
                        .iter()
                        .filter_map(|record| {
                            record.as_object().and_then(|_| usage_turn(record, pricing))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let incomplete = records.is_none_or(|records| records.len() != turns.len());
            (turns, incomplete)
        };
        let mut session = Session {
            turns: turns.clone(),
            parent: None,
            signals,
        };
        if !turns.is_empty()
            && let Some(ref summary_stamp) = summary_stamp
        {
            let Some(info) = self.object(&metadata_path, summary_stamp) else {
                return (!turns.is_empty()).then_some(session);
            };
            if info
                .get("session_kind")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind.starts_with("subagent"))
            {
                match info.get("parent_session_id").and_then(Value::as_str) {
                    Some(parent) => session.parent = Some(parent.to_string()),
                    None => incomplete = true,
                }
            }
        }
        self.partial |= incomplete;
        let cost = usize::try_from(stamp.size)
            .unwrap_or(usize::MAX)
            .saturating_add(turns.len().saturating_mul(128));
        cache_put(
            path,
            CachedFile {
                stamp,
                summary: summary_stamp,
                pricing: fingerprint,
                session: session.clone(),
                partial: incomplete,
            },
            cost,
        );
        (!turns.is_empty()).then_some(session)
    }

    fn object(&mut self, path: &Path, stamp: &FileStamp) -> Option<Value> {
        if stamp.size > MAX_FILE_BYTES || stamp.size > self.remaining_bytes {
            self.partial = true;
            return None;
        }
        let file = match stamp.open_for_reading(path) {
            Some(file) => file,
            None => {
                self.partial = true;
                return None;
            }
        };
        self.remaining_bytes -= stamp.size;
        let mut data = Vec::new();
        if (&file)
            .take(stamp.size.saturating_add(1))
            .read_to_end(&mut data)
            .is_err()
        {
            self.partial = true;
            return None;
        }
        if data.len() as u64 != stamp.size || FileStamp::read_at(path).as_ref() != Some(stamp) {
            self.partial = true;
            return None;
        }
        let Ok(json) = serde_json::from_slice::<Value>(&data) else {
            self.partial = true;
            return None;
        };
        if !json.is_object() {
            self.partial = true;
            return None;
        }
        Some(json)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    identity: String,
    size: u64,
    modified_secs: i64,
    modified_nanos: i64,
    changed_secs: i64,
    changed_nanos: i64,
}

impl FileStamp {
    fn read_at(path: &Path) -> Option<Self> {
        let metadata = fs::symlink_metadata(path).ok()?;
        Self::from_metadata(&metadata)
    }

    #[cfg(unix)]
    fn from_metadata(metadata: &fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;

        if !metadata.file_type().is_file() {
            return None;
        }
        Some(Self {
            identity: format!("{}:{}", metadata.dev(), metadata.ino()),
            size: metadata.size(),
            modified_secs: metadata.mtime(),
            modified_nanos: metadata.mtime_nsec(),
            changed_secs: metadata.ctime(),
            changed_nanos: metadata.ctime_nsec(),
        })
    }

    #[cfg(not(unix))]
    fn from_metadata(metadata: &fs::Metadata) -> Option<Self> {
        if !metadata.file_type().is_file() {
            return None;
        }
        let modified = metadata
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        let identity = metadata
            .created()
            .ok()
            .and_then(|created| created.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|created| created.as_nanos().to_string())
            .unwrap_or_default();
        Some(Self {
            identity,
            size: metadata.len(),
            modified_secs: i64::try_from(modified.as_secs()).ok()?,
            modified_nanos: i64::from(modified.subsec_nanos()),
            changed_secs: 0,
            changed_nanos: 0,
        })
    }

    fn modified_local(&self) -> Option<DateTime<Local>> {
        DateTime::from_timestamp(self.modified_secs, 0).map(|time| time.with_timezone(&Local))
    }

    fn open_for_reading(&self, path: &Path) -> Option<File> {
        if !fs::symlink_metadata(path).ok()?.file_type().is_file() {
            return None;
        }
        let file = File::open(path).ok()?;
        let metadata = file.metadata().ok()?;
        (Self::from_metadata(&metadata)? == *self).then_some(file)
    }
}

#[derive(Debug, Clone)]
struct CachedFile {
    stamp: FileStamp,
    summary: Option<FileStamp>,
    pricing: String,
    session: Session,
    partial: bool,
}

struct Cache {
    files: HashMap<PathBuf, (CachedFile, usize)>,
    cost: usize,
}

static FILES: LazyLock<Mutex<Cache>> = LazyLock::new(|| {
    Mutex::new(Cache {
        files: HashMap::new(),
        cost: 0,
    })
});

fn cache_get(path: &Path) -> Option<CachedFile> {
    let cache = FILES.lock().ok()?;
    cache.files.get(path).map(|(cached, _)| cached.clone())
}

fn cache_put(path: &Path, cached: CachedFile, cost: usize) {
    let Ok(mut cache) = FILES.lock() else {
        return;
    };
    if let Some((_, old_cost)) = cache.files.remove(path) {
        cache.cost = cache.cost.saturating_sub(old_cost);
    }
    cache.cost = cache.cost.saturating_add(cost);
    cache.files.insert(path.to_path_buf(), (cached, cost));
    if cache.files.len() > MAX_CACHE_ENTRIES || cache.cost > MAX_CACHE_BYTES {
        cache.files.clear();
        cache.cost = 0;
    }
}

fn pricing_fingerprint(pricing: &CustomPricing) -> String {
    if pricing.entries.is_empty() {
        return "none".to_string();
    }
    let mut keys: Vec<&String> = pricing.entries.keys().collect();
    keys.sort();
    let mut fingerprint = String::new();
    for key in keys {
        let rates = &pricing.entries[key];
        let mut parts = vec![key.clone()];
        for rate in [
            rates.input,
            rates.output,
            rates.cache_read,
            rates.cache_write,
        ] {
            match rate {
                Some(value) => parts.push(format!("{:x}", value.to_bits())),
                None => parts.push("-".to_string()),
            }
        }
        fingerprint.push_str(&parts.join(":"));
        fingerprint.push(';');
    }
    fingerprint
}

pub(super) fn counter(value: &Value) -> Option<u64> {
    let Value::Number(number) = value else {
        return None;
    };
    let count = number.as_u64()?;
    (count <= i64::MAX as u64).then_some(count)
}

fn counter_or_zero(usage: &Map<String, Value>, key: &str) -> Option<u64> {
    match usage.get(key) {
        None => Some(0),
        Some(value) => counter(value),
    }
}

pub(super) fn model_tokens(row: &Map<String, Value>) -> Option<u64> {
    if let Some(total) = row.get("totalTokens") {
        return counter(total);
    }
    let input = counter(row.get("inputTokens")?)?;
    let output = counter(row.get("outputTokens")?)?;
    let sum = input.checked_add(output)?;
    (sum <= i64::MAX as u64).then_some(sum)
}

pub(super) fn model_usage_rows(record: &Value) -> Option<&Map<String, Value>> {
    let usage = record.get("modelUsage")?.as_object()?;
    usage.values().all(Value::is_object).then_some(usage)
}

fn usage_turn(record: &Value, pricing: &CustomPricing) -> Option<Turn> {
    let ended_at = DateTime::parse_from_rfc3339(record.get("endedAt")?.as_str()?)
        .ok()?
        .with_timezone(&Local);
    let usage = model_usage_rows(record);
    let usage_models: Vec<String> = usage
        .map(|usage| usage.keys().cloned().collect())
        .unwrap_or_default();
    let total_tokens = if let Some(total) = record.get("totalTokens") {
        counter(total)?
    } else {
        let usage = usage?;
        if usage.is_empty() {
            return None;
        }
        let mut sum = 0u64;
        for row in usage.values() {
            let tokens = model_tokens(row.as_object()?)?;
            sum = sum.checked_add(tokens)?;
            if sum > i64::MAX as u64 {
                return None;
            }
        }
        sum
    };
    let primary: Vec<String> = record
        .get("primaryModelId")
        .and_then(Value::as_str)
        .map(|model| vec![model.to_string()])
        .unwrap_or_default();
    let raw_models = if usage_models.is_empty() {
        primary
    } else {
        usage_models
    };
    let mut models: Vec<String> = raw_models
        .into_iter()
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        .collect();
    let cost_usd = local_pricing::estimate(record, &models, total_tokens, pricing);
    models.sort();
    let partial = record.get("usageIsIncomplete") == Some(&Value::Bool(true));
    Some(Turn {
        ended_at,
        tokens: total_tokens,
        models,
        partial,
        cost_usd,
    })
}

fn signals_turns(json: &Value, modified: DateTime<Local>) -> Vec<Turn> {
    let Some(object) = json.as_object() else {
        return Vec::new();
    };
    if !object.contains_key("totalTokensBeforeCompaction")
        && !object.contains_key("contextTokensUsed")
    {
        return Vec::new();
    }
    let Some(before) = counter_or_zero(object, "totalTokensBeforeCompaction") else {
        return Vec::new();
    };
    let Some(context) = counter_or_zero(object, "contextTokensUsed") else {
        return Vec::new();
    };
    let Some(total) = before.checked_add(context) else {
        return Vec::new();
    };
    if total > i64::MAX as u64 {
        return Vec::new();
    }
    let primary = object.get("primaryModelId").and_then(Value::as_str);
    let models_used = object
        .get("modelsUsed")
        .and_then(Value::as_array)
        .and_then(|values| values.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
        .unwrap_or_default();
    let models = primary
        .into_iter()
        .chain(models_used)
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        .collect();
    vec![Turn {
        ended_at: modified,
        tokens: total,
        models,
        partial: false,
        cost_usd: None,
    }]
}

#[cfg(test)]
fn signals_turn(session: &Path, first_day: NaiveDate, last_day: NaiveDate) -> Option<Turn> {
    let path = session.join("signals.json");
    let stamp = FileStamp::read_at(&path)?;
    let modified = stamp.modified_local()?;
    let start = local_midnight(first_day, modified);
    let end = last_day
        .checked_add_days(Days::new(1))
        .map(|day| local_midnight(day, modified))
        .unwrap_or(modified);
    if modified < start || modified >= end {
        return None;
    }
    let json: Value = serde_json::from_str(&fs::read_to_string(&path).ok()?).ok()?;
    signals_turns(&json, modified).into_iter().next()
}

/// Inclusive local-date window covering `max(1, days)` days through today.
fn calendar_day_window(now: DateTime<Local>, days: u32) -> (NaiveDate, NaiveDate) {
    let today = now.date_naive();
    let first_day = today
        .checked_sub_days(Days::new(u64::from(days.saturating_sub(1))))
        .unwrap_or(NaiveDate::MIN);
    (first_day, today)
}

fn local_midnight(day: NaiveDate, fallback: DateTime<Local>) -> DateTime<Local> {
    day.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .unwrap_or(fallback)
}

#[cfg(test)]
#[path = "local_sessions_tests.rs"]
mod tests;
