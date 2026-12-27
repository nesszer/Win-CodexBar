//! Reading one Claude transcript file into usage records, and folding those
//! records into summaries, daily buckets and quota history.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use chrono::{DateTime, Utc};

use super::claude_breakdowns::ClaudeBreakdowns;
use super::claude_incomplete::ClaudeIncompleteTracker;
use super::claude_pricing::ClaudeScanPricingResolver;
use super::claude_transcript_cache::{ClaudeTranscriptRow, cached_transcript};
use super::claude_usage::{ClaudeUsageDedupKey, session_key_from_path, should_count_claude_record};
use super::window::ScanWindow;
use super::{
    ClaudeFileScanResult, ClaudeRecordWalk, ClaudeUsageRecord, CostSummary, is_cancelled, today,
};
use crate::claude_quota_history::{
    ClaudeHistoryAttribution, ClaudeQuotaDedupKey, ClaudeQuotaHistoryRecord,
};
use crate::cost_reporting_period::cost_bucket_zone;

/// One reporting window while one transcript is read. Every window has its own
/// `seen` set: a row outside a shorter window must not hide its copy inside it.
pub(super) struct ClaudeFileWindow<'a> {
    /// Handed to `on_record`, so the caller knows which window counted the row.
    pub(super) index: usize,
    pub(super) cutoff: &'a DateTime<Utc>,
    pub(super) seen: &'a mut HashSet<ClaudeUsageDedupKey>,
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
    let mut windows = [ClaudeFileWindow {
        index: 0,
        cutoff,
        seen,
        incomplete,
        result: ClaudeFileScanResult::default(),
    }];
    scan_claude_file_windows(path, &mut windows, cancel, pricing, |_, record| {
        on_record(record);
        true
    });
    windows[0].result
}

/// Read one transcript once and hand each usage row to every window that counts
/// it. A row `on_record` cannot aggregate (it returns `false`) leaves that
/// window incomplete.
pub(super) fn scan_claude_file_windows(
    path: &Path,
    windows: &mut [ClaudeFileWindow<'_>],
    cancel: Option<&AtomicBool>,
    pricing: &mut ClaudeScanPricingResolver,
    mut on_record: impl FnMut(usize, &ClaudeUsageRecord) -> bool,
) {
    let transcript = cached_transcript(path);
    let mut transcript = transcript.lock().unwrap_or_else(PoisonError::into_inner);
    let read_failures = u32::from(transcript.refresh(path, SystemTime::now(), cancel).is_err());
    for window in windows.iter_mut() {
        window.result.read_failures = read_failures;
        window.result.malformed_lines = transcript.malformed_lines();
    }
    // Neighbouring rows mostly share their session and folder, so the owned
    // strings move from one record to the next.
    let mut origin = None;
    let (mut session_id, mut cwd) = (None, None);
    for row in transcript.rows() {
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
                let mut record = row.to_record(pricing);
                let mut attributed = false;
                let same_origin = origin == Some((&row.session_id, &row.cwd));
                for window in windows.iter_mut() {
                    if !should_count_claude_record(&record, window.cutoff, window.seen) {
                        continue;
                    }
                    if !attributed {
                        if !same_origin {
                            session_id = row
                                .session_id
                                .as_deref()
                                .map(str::to_string)
                                .or_else(|| session_key_from_path(path));
                            cwd = row.cwd.as_deref().map(str::to_string);
                            origin = Some((&row.session_id, &row.cwd));
                        }
                        record.session_id = session_id.take();
                        record.cwd = cwd.take();
                        attributed = true;
                    }
                    window.result.counted += 1;
                    if !on_record(window.index, &record) {
                        window.result.aggregation_failures =
                            window.result.aggregation_failures.saturating_add(1);
                    }
                }
                if attributed {
                    session_id = record.session_id;
                    cwd = record.cwd;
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
        walk.incomplete
            .resolve(&walk.completed_keys)
            .apply_to(&mut summary);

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
    if !record.pricing_known {
        summary.unknown_models.insert(record.model.clone());
    }

    let mut complete = checked_add_assign(&mut summary.input_tokens, record.input);
    complete &= checked_add_assign(&mut summary.output_tokens, record.output);
    let cached = record.cache_create.checked_add(record.cache_read);
    complete &= cached.is_some_and(|value| checked_add_assign(&mut summary.cached_tokens, value));

    if let Some(cost) = record.cost {
        complete &= checked_add_finite(&mut summary.total_cost_usd, cost);
        complete &= checked_add_finite(
            summary.by_model.entry(record.model.clone()).or_insert(0.0),
            cost,
        );
    } else {
        complete = false;
    }

    let model_tokens = summary
        .by_model_tokens
        .entry(record.model.clone())
        .or_default();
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
    let day = today::day_key(cost_bucket_zone().date(timestamp));
    add_claude_cost_to_day(daily_costs, unknown_cost_dates, &day, record)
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
