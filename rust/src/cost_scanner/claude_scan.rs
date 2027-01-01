//! Reading one Claude transcript file into usage records, and folding those
//! records into summaries, daily buckets and quota history.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use chrono::{DateTime, NaiveDate, Utc};

use super::claude_breakdowns::ClaudeBreakdowns;
use super::claude_incomplete::ClaudeIncompleteTracker;
use super::claude_pricing::ClaudeScanPricingResolver;
use super::claude_transcript_cache::{ClaudeTranscriptRow, cached_transcript};
use super::claude_usage::{ClaudeCountedKeys, ClaudeUsageDedupKey, session_key_from_path};
use super::window::ScanWindow;
use super::{
    ClaudeFileScanResult, ClaudeRecordWalk, ClaudeUsageRecord, CostSummary, is_cancelled, today,
};
use crate::claude_quota_history::{
    ClaudeHistoryAttribution, ClaudeQuotaDedupKey, ClaudeQuotaHistoryRecord,
};
use crate::cost_reporting_period::cost_bucket_zone;

/// One reporting window while one transcript is read. The shared counted map
/// holds one bit per window, so a row outside a shorter window never hides its
/// copy inside it.
pub(super) struct ClaudeFileWindow<'a> {
    /// Handed to `on_record`, so the caller knows which window counted the row.
    pub(super) index: usize,
    pub(super) cutoff: &'a DateTime<Utc>,
    pub(super) incomplete: &'a mut ClaudeIncompleteTracker,
    /// What the transcript added to this window.
    pub(super) result: ClaudeFileScanResult,
}

#[cfg(test)]
pub(super) fn scan_claude_file_with_pricing<F>(
    path: &Path,
    cutoff: &DateTime<Utc>,
    seen: &mut HashSet<ClaudeUsageDedupKey>,
    cancel: Option<&AtomicBool>,
    pricing: &mut ClaudeScanPricingResolver,
    incomplete: &mut ClaudeIncompleteTracker,
    mut on_record: F,
) -> ClaudeFileScanResult
where
    F: FnMut(&ClaudeUsageRecord),
{
    let mut counted = ClaudeCountedKeys::default();
    for key in seen.iter() {
        counted.insert(key.id(), 1);
    }
    let mut windows = [ClaudeFileWindow {
        index: 0,
        cutoff,
        incomplete,
        result: ClaudeFileScanResult::default(),
    }];
    scan_claude_file_windows(
        path,
        &mut windows,
        &mut counted,
        cancel,
        pricing,
        true,
        |_, record| {
            if let Some(key) = &record.dedup_key {
                seen.insert(key.clone());
            }
            on_record(record);
            true
        },
    );
    windows[0].result
}

/// Read one transcript once and hand each usage row to every window that counts
/// it. A row `on_record` cannot aggregate (it returns `false`) leaves that
/// window incomplete.
pub(super) fn scan_claude_file_windows(
    path: &Path,
    windows: &mut [ClaudeFileWindow<'_>],
    counted: &mut ClaudeCountedKeys,
    cancel: Option<&AtomicBool>,
    pricing: &mut ClaudeScanPricingResolver,
    keep_keys: bool,
    mut on_record: impl FnMut(usize, &ClaudeUsageRecord) -> bool,
) {
    let transcript = cached_transcript(path);
    let mut transcript = transcript.lock().unwrap_or_else(PoisonError::into_inner);
    let read_failures = u32::from(transcript.refresh(path, SystemTime::now(), cancel).is_err());
    for window in windows.iter_mut() {
        window.result.read_failures = read_failures;
        window.result.malformed_lines = transcript.malformed_lines();
    }
    // One record is reused for every row of the file; its session and folder
    // strings are rewritten only when a counted row changes origin.
    let mut record = ClaudeUsageRecord {
        model: String::new(),
        pricing_known: false,
        timestamp: None,
        dedup_key: None,
        input: 0,
        output: 0,
        cache_create: 0,
        cache_read: 0,
        cost: None,
        session_id: None,
        cwd: None,
    };
    let mut origin = None;
    for (row, key_id) in transcript.rows_with_ids() {
        if is_cancelled(cancel) {
            break;
        }
        match row {
            ClaudeTranscriptRow::Preliminary {
                dedup_key,
                model,
                timestamp,
            } => {
                for window in windows.iter_mut() {
                    window.result.incomplete_requests =
                        window.result.incomplete_requests.saturating_add(1);
                    window
                        .incomplete
                        .record(dedup_key.clone(), model, *timestamp, window.cutoff);
                }
            }
            ClaudeTranscriptRow::Usage(row) => {
                let mut admitted = 0u8;
                for window in windows.iter() {
                    if row.timestamp.is_none_or(|at| at >= *window.cutoff) {
                        admitted |= 1u8 << window.index;
                    }
                }
                if admitted == 0 {
                    continue;
                }
                let new = match key_id {
                    Some(key_id) => {
                        let bits = counted.entry(key_id).or_insert(0);
                        let new = admitted & !*bits;
                        *bits |= admitted;
                        new
                    }
                    None => admitted,
                };
                if new == 0 {
                    continue;
                }
                row.fill_record(&mut record, pricing, keep_keys);
                if origin != Some((&row.session_id, &row.cwd)) {
                    record.session_id = row
                        .session_id
                        .as_deref()
                        .map(str::to_string)
                        .or_else(|| session_key_from_path(path));
                    record.cwd = row.cwd.as_deref().map(str::to_string);
                    origin = Some((&row.session_id, &row.cwd));
                }
                for window in windows.iter_mut() {
                    if new & (1u8 << window.index) == 0 {
                        continue;
                    }
                    window.result.counted += 1;
                    if !on_record(window.index, &record) {
                        window.result.aggregation_failures =
                            window.result.aggregation_failures.saturating_add(1);
                    }
                }
            }
        }
    }
}

/// Builds the summary of one Claude window from the rows of a walk.
pub(super) struct ClaudeSummaryBuilder {
    cutoff: DateTime<Utc>,
    summary: CostSummary,
    breakdowns: ClaudeBreakdowns,
}

impl ClaudeSummaryBuilder {
    pub(super) fn new(window: &ScanWindow) -> Self {
        Self {
            cutoff: window.cutoff,
            summary: CostSummary {
                period_start: Some(window.start),
                period_end: Some(window.end),
                ..CostSummary::default()
            },
            breakdowns: ClaudeBreakdowns::default(),
        }
    }

    pub(super) fn add(&mut self, record: &ClaudeUsageRecord) -> bool {
        self.breakdowns.add_record(record);
        add_claude_record_to_summary(&mut self.summary, record)
    }

    /// Finish with the result of the walk that supplied the rows.
    pub(super) fn finish(
        self,
        walk: ClaudeRecordWalk,
        include_pi_sessions: bool,
        cancel: Option<&AtomicBool>,
    ) -> CostSummary {
        let Self {
            cutoff,
            mut summary,
            mut breakdowns,
        } = self;
        summary.sessions_count = walk.files_with_usage;
        walk.incomplete.apply_to(&mut summary);

        // OMP / pi-compatible anthropic rows, deduped across shared files.
        // A mapped account directory owns only its own transcripts.
        if include_pi_sessions && !walk.account_mapped {
            let mut seen_pi = HashSet::new();
            let mut pi_breakdowns = crate::pi_session_cost::PiBreakdowns::default();
            crate::pi_session_cost::scan_pi_compatible_into_with_breakdowns(
                &mut summary,
                crate::pi_session_cost::PiMappedProvider::Claude,
                cutoff,
                cancel,
                &mut seen_pi,
                &mut pi_breakdowns,
            );
            // Pi/OMP usage has no native Claude session: session grouping
            // omits it (the text report warns) and project grouping folds it
            // into the unnamed project, one row like upstream.
            let (pi_sessions, _) = pi_breakdowns.into_rows();
            if !pi_sessions.is_empty() {
                summary.claude_pi_merged = true;
                for session in &pi_sessions {
                    breakdowns.add_unattributed_pi(&session.totals);
                }
            }
        }
        let (claude_sessions, claude_projects) = breakdowns.into_rows();
        summary.claude_sessions = claude_sessions;
        summary.claude_projects = claude_projects;

        // Claude has no persisted provider cost-report cache in the Windows
        // port. The in-memory transcript cache keeps unpriced rows, so every
        // scan reprices older rows with the current pricing semantics. A malformed
        // line or preliminary proxy estimate keeps coverage unknown rather
        // than turning a partial zero into a known zero.
        finalize_claude_summary(
            &mut summary,
            walk.roots_present,
            walk.scan,
            is_cancelled(cancel),
        );
        summary
    }
}

pub(super) fn finalize_claude_summary(
    summary: &mut CostSummary,
    projects_dir_exists: bool,
    scan_result: ClaudeFileScanResult,
    cancelled: bool,
) {
    let complete = projects_dir_exists && !cancelled && scan_result.is_complete();
    summary.history_coverage_established = complete;
    summary.known_zero = complete
        && summary.sessions_count == 0
        && summary.input_tokens == 0
        && summary.output_tokens == 0
        && summary.cached_tokens == 0
        && summary.total_cost_usd == 0.0;
}

pub(super) fn add_claude_record_to_summary(
    summary: &mut CostSummary,
    record: &ClaudeUsageRecord,
) -> bool {
    let model = record.model.as_str();
    if !record.pricing_known && !summary.unknown_models.contains(model) {
        summary.unknown_models.insert(record.model.clone());
    }

    let mut complete = checked_add_assign(&mut summary.input_tokens, record.input);
    complete &= checked_add_assign(&mut summary.output_tokens, record.output);
    let cached = record.cache_create.checked_add(record.cache_read);
    complete &= cached.is_some_and(|value| checked_add_assign(&mut summary.cached_tokens, value));

    if let Some(cost) = record.cost {
        complete &= checked_add_finite(&mut summary.total_cost_usd, cost);
        let model_cost = if let Some(total) = summary.by_model.get_mut(model) {
            total
        } else {
            summary.by_model.entry(record.model.clone()).or_insert(0.0)
        };
        complete &= checked_add_finite(model_cost, cost);
    } else {
        complete = false;
    }

    let model_tokens = if let Some(tokens) = summary.by_model_tokens.get_mut(model) {
        tokens
    } else {
        summary
            .by_model_tokens
            .entry(record.model.clone())
            .or_default()
    };
    complete &= checked_add_assign(&mut model_tokens.input_tokens, record.input);
    complete &= checked_add_assign(&mut model_tokens.output_tokens, record.output);
    complete &=
        cached.is_some_and(|value| checked_add_assign(&mut model_tokens.cached_tokens, value));
    complete &= checked_add_assign(&mut model_tokens.cache_read_tokens, record.cache_read);
    complete &= checked_add_assign(&mut model_tokens.cache_creation_tokens, record.cache_create);
    complete
}

pub(super) fn checked_add_assign(total: &mut u64, value: u64) -> bool {
    let Some(sum) = total.checked_add(value) else {
        return false;
    };
    *total = sum;
    true
}

pub(super) fn checked_add_finite(total: &mut f64, value: f64) -> bool {
    let sum = *total + value;
    if !value.is_finite() || !sum.is_finite() {
        return false;
    }
    *total = sum;
    true
}

pub(super) fn quota_history_record_from_usage(
    record: &ClaudeUsageRecord,
) -> Option<ClaudeQuotaHistoryRecord> {
    let timestamp = record.timestamp?;
    let tokens = record
        .input
        .checked_add(record.output)
        .and_then(|value| value.checked_add(record.cache_create))
        .and_then(|value| value.checked_add(record.cache_read));
    let dedup_key = record.dedup_key.as_ref().map(|key| match key {
        ClaudeUsageDedupKey::Request {
            message_id,
            request_id,
        } => ClaudeQuotaDedupKey::Request {
            message_id: message_id.clone(),
            request_id: request_id.clone(),
        },
        ClaudeUsageDedupKey::Session {
            session_id,
            message_id,
        } => ClaudeQuotaDedupKey::Session {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
        },
    });
    Some(ClaudeQuotaHistoryRecord {
        timestamp,
        tokens,
        cost_usd: record.cost,
        tokens_are_complete: tokens.is_some(),
        cost_is_complete: record.pricing_known && record.cost.is_some_and(|cost| cost >= 0.0),
        dedup_key,
        attribution: ClaudeHistoryAttribution::Unavailable,
    })
}

/// Add one usage record to the per-day cost buckets, keyed by the record's
/// own timestamp in the pinned bucket zone. Records outside the initialized
/// date range (or without a timestamp) are ignored.
pub(super) fn add_claude_record_to_daily_costs(
    daily_costs: &mut HashMap<String, Option<f64>>,
    unknown_cost_dates: &mut HashSet<String>,
    record: &ClaudeUsageRecord,
) -> bool {
    let Some(timestamp) = record.timestamp else {
        return true;
    };
    let date = cost_bucket_zone().date(timestamp);
    with_day_key(date, |day| {
        add_claude_cost_to_day(daily_costs, unknown_cost_dates, day, record)
    })
}

/// Longest `YYYY-MM-DD` text that fits the stack buffer used by `with_day_key`.
const DAY_KEY_BUF_LEN: usize = 16;

/// A fixed stack buffer that `write!` can fill, so a day key needs no heap
/// allocation on the per-row path.
struct StackDayKey {
    buf: [u8; DAY_KEY_BUF_LEN],
    len: usize,
}

impl std::fmt::Write for StackDayKey {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let end = self.len + text.len();
        if end > self.buf.len() {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Calls `with` with the same text as `today::day_key(date)`, without a heap
/// allocation for a normal year. Falls back to the allocating form otherwise.
fn with_day_key<R>(date: NaiveDate, with: impl FnOnce(&str) -> R) -> R {
    let mut key = StackDayKey {
        buf: [0; DAY_KEY_BUF_LEN],
        len: 0,
    };
    let written = super::today::write_day_key(&mut key, date).is_ok();
    let fallback;
    let text: &str = match (written, std::str::from_utf8(&key.buf[..key.len])) {
        (true, Ok(text)) => text,
        _ => {
            fallback = today::day_key(date);
            &fallback
        }
    };
    with(text)
}

/// Add the cost of a record that falls on `day`.
pub(super) fn add_claude_cost_to_day(
    daily_costs: &mut HashMap<String, Option<f64>>,
    unknown_cost_dates: &mut HashSet<String>,
    day: &str,
    record: &ClaudeUsageRecord,
) -> bool {
    if let Some(cost) = daily_costs.get_mut(day) {
        if unknown_cost_dates.contains(day) {
            return false;
        }
        let Some(record_cost) = record.cost else {
            *cost = None;
            unknown_cost_dates.insert(day.to_string());
            return false;
        };
        let sum = cost.unwrap_or(0.0) + record_cost;
        if !sum.is_finite() {
            *cost = None;
            unknown_cost_dates.insert(day.to_string());
            return false;
        }
        *cost = Some(sum);
    }
    true
}

pub(super) fn zero_fill_uninitialized_claude_daily_costs(
    daily_costs: &mut HashMap<String, Option<f64>>,
    unknown_cost_dates: &HashSet<String>,
) {
    for (day, cost) in daily_costs {
        if cost.is_none() && !unknown_cost_dates.contains(day) {
            *cost = Some(0.0);
        }
    }
}
