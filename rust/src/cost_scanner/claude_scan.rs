//! Reading one Claude transcript file into usage records, and folding those
//! records into summaries, daily buckets and quota history.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use chrono::{DateTime, Utc};

use super::claude_incomplete::ClaudeIncompleteTracker;
use super::claude_pricing::ClaudeScanPricingResolver;
use super::claude_transcript_cache::{ClaudeTranscriptRow, cached_transcript};
use super::claude_usage::{ClaudeUsageDedupKey, session_key_from_path, should_count_claude_record};
use super::{ClaudeFileScanResult, ClaudeUsageRecord, CostSummary, is_cancelled, today};
use crate::claude_quota_history::{
    ClaudeHistoryAttribution, ClaudeQuotaDedupKey, ClaudeQuotaHistoryRecord,
};
use crate::cost_reporting_period::cost_bucket_zone;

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
    let mut result = ClaudeFileScanResult::default();
    let transcript = cached_transcript(path);
    let mut transcript = transcript.lock().unwrap_or_else(PoisonError::into_inner);
    if transcript.refresh(path, SystemTime::now(), cancel).is_err() {
        result.read_failures = 1;
    }
    result.malformed_lines = transcript.malformed_lines();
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
                result.incomplete_requests = result.incomplete_requests.saturating_add(1);
                incomplete.record(dedup_key.clone(), model, *timestamp, cutoff);
            }
            ClaudeTranscriptRow::Usage(row) => {
                let mut record = row.to_record(pricing);
                if should_count_claude_record(&record, cutoff, seen) {
                    record.session_id = row
                        .session_id
                        .as_deref()
                        .map(str::to_string)
                        .or_else(|| session_key_from_path(path));
                    record.cwd = row.cwd.as_deref().map(str::to_string);
                    result.counted += 1;
                    on_record(&record);
                }
            }
        }
    }
    result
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
    let date_str = today::day_key(cost_bucket_zone().date(timestamp));
    if let Some(cost) = daily_costs.get_mut(&date_str) {
        if unknown_cost_dates.contains(&date_str) {
            return false;
        }
        let Some(record_cost) = record.cost else {
            *cost = None;
            unknown_cost_dates.insert(date_str);
            return false;
        };
        let sum = cost.unwrap_or(0.0) + record_cost;
        if !sum.is_finite() {
            *cost = None;
            unknown_cost_dates.insert(date_str);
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
