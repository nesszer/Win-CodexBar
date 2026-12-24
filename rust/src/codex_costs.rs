//! Codex local-log cost aggregation helpers.
//!
//! The SSH wire contract lives in [`summary_contract`]; this module owns the
//! local-scan aggregation and pricing logic.

mod cost_cli;
mod host_costs;
pub(crate) mod identified_requests;
mod quota_windows;
mod summary_contract;

pub use cost_cli::CODEX_COST_CLI;
#[cfg(any(test, feature = "test-support"))]
pub use cost_cli::CodexCostCli;
pub(crate) use host_costs::{CodexHostCostsArgs, HostOutputFormat, run_codex_host_costs};
pub(crate) use identified_requests::{
    IdentifiedUsageArgs, MAX_IDENTIFIED_OUTPUT_BYTES, run_codex_identified_usage,
};
pub use quota_windows::{CodexQuotaWindow, codex_quota_windows_from_cache};
pub(crate) use summary_contract::{
    CodexCostSummary, CodexHostCostReport, CodexHostOutcome, MAX_REMOTE_CODEX_COST_BYTES,
    REMOTE_CODEX_COST_INVALID, REMOTE_CODEX_COST_UNAVAILABLE, decode_remote_codex_summary,
};

use crate::core::{CodexRequestSplit, CodexRequestSplits};
use chrono::{Duration, NaiveDate, Utc};
use std::collections::{HashMap, HashSet};

use crate::core::{
    CodexUsageRecord, CostUsageCache, CostUsageDayRange, CostUsagePricing, JsonlScanner,
    is_unpriced_codex_routing_model,
};
use crate::cost_reporting_period::cost_bucket_zone;
use crate::cost_scanner::{CostSummary, ModelPricingCompleteness, ModelTokenCounts};
use crate::spend_contract::CostCoverageCounts;

/// Build the host summary from one native Codex scan. `today_cache` is the
/// decoded cache the scan itself used, so today's bucket folds without a
/// second filesystem walk or a second cache decode.
pub(crate) fn build_codex_cost_summary(
    history: CostSummary,
    today_cache: &CostUsageCache,
    history_days: u32,
) -> CodexCostSummary {
    let today = codex_today_summary(&history, today_cache);
    CodexCostSummary::from_summaries_at(
        &history,
        &today,
        history_days,
        Utc::now(),
        cost_bucket_zone().identifier(),
    )
}

fn codex_today_summary(history: &CostSummary, cache: &CostUsageCache) -> CostSummary {
    let today = cost_bucket_zone().date(Utc::now());
    let range = CostUsageDayRange::new(today, today);
    let mut summary = CostSummary {
        period_start: Some(today),
        period_end: Some(today),
        history_coverage_established: history.history_coverage_established,
        ..CostSummary::default()
    };
    let (cost, _) = add_codex_days_map_to_summary_split(
        &mut summary,
        &cache.days,
        &cache.codex_request_splits,
        &range,
    );
    summary.total_cost_usd = cost;
    summary.sessions_count = codex_cache_sessions_in_range(cache, &range)
        .try_into()
        .unwrap_or(u32::MAX);
    summary.known_zero = summary.history_coverage_established && summary.sessions_count == 0;
    summary
}

/// Cached Codex files with usage on at least one day of `range`.
pub(crate) fn codex_cache_sessions_in_range(
    cache: &CostUsageCache,
    range: &CostUsageDayRange,
) -> usize {
    cache
        .files
        .values()
        .filter(|usage| {
            usage
                .days
                .keys()
                .any(|day| CostUsageDayRange::is_in_range(day, &range.since_key, &range.until_key))
        })
        .count()
}

fn coverage_from_summary(summary: &CostSummary) -> CostCoverageCounts {
    let mut model_names = HashSet::new();
    model_names.extend(summary.by_model.keys().cloned());
    model_names.extend(summary.by_model_tokens.keys().cloned());
    model_names.extend(summary.unknown_models.iter().cloned());

    let mut unpriced_models = summary.unknown_models.clone();
    if let ModelPricingCompleteness::Partial {
        unpriced_models: partial_models,
    } = &summary.model_pricing_completeness
    {
        unpriced_models.extend(partial_models.iter().cloned());
    }
    let unpriced = model_names
        .iter()
        .filter(|model| unpriced_models.contains(*model))
        .count();
    let estimated = model_names.len().saturating_sub(unpriced);

    CostCoverageCounts {
        priced: 0,
        unpriced: unpriced.try_into().unwrap_or(u32::MAX),
        unmetered: 0,
        estimated: estimated.try_into().unwrap_or(u32::MAX),
    }
}

pub(crate) fn codex_period_start(today: NaiveDate, days: u32) -> NaiveDate {
    today - Duration::days(days.saturating_sub(1) as i64)
}

pub(crate) fn codex_scan_dates(range: &CostUsageDayRange) -> Vec<NaiveDate> {
    let Some(mut date) = CostUsageDayRange::parse_day_key(&range.scan_since_key) else {
        return Vec::new();
    };
    let Some(until) = CostUsageDayRange::parse_day_key(&range.scan_until_key) else {
        return Vec::new();
    };
    let mut dates = Vec::new();
    while date <= until {
        dates.push(date);
        date += Duration::days(1);
    }
    dates
}

pub(crate) fn add_codex_records_to_summary(
    summary: &mut CostSummary,
    records: &[(CodexUsageRecord, i64)],
    range: &CostUsageDayRange,
) -> (f64, bool) {
    let mut total_cost = 0.0;
    let mut has_tokens = false;

    for (record, _) in records.iter().filter(|(record, _)| {
        CostUsageDayRange::is_in_range(&record.day_key, &range.since_key, &range.until_key)
    }) {
        let tokens = CodexTokenCounts::from_values(record.input, record.cached, record.output)
            .with_reasoning(
                record
                    .reasoning
                    .map(|reasoning| u64::try_from(reasoning.max(0)).unwrap_or(0)),
            );
        let pricing_day = CostUsageDayRange::parse_day_key(&record.day_key);
        if let Some(cost) =
            add_codex_tokens_to_summary(summary, &record.model, tokens, pricing_day, None)
        {
            total_cost += cost;
            has_tokens = true;
        }
    }

    (total_cost, has_tokens)
}

/// Merge billable records into a day→model→`[input,cached,output]` map.
pub(crate) fn merge_codex_records_into_days(
    days: &mut std::collections::HashMap<String, std::collections::HashMap<String, Vec<i64>>>,
    records: &[(CodexUsageRecord, i64)],
) {
    for (record, _) in records {
        if !CostUsagePricing::counts_toward_codex_subscription(&record.model) {
            continue;
        }
        let models = days.entry(record.day_key.clone()).or_default();
        let packed = models.entry(record.model.clone()).or_default();
        JsonlScanner::merge_codex_record_into_packed(packed, record);
    }
}

/// Add (or, with `retract`, take back) records in one file's request-level
/// long-context split, keyed like [`merge_codex_records_into_days`]. Models
/// that are not priced per request are left out, so their buckets keep the
/// aggregate rule.
pub(crate) fn merge_codex_records_into_request_split(
    split: &mut crate::core::CodexFileRequestSplits,
    records: &[(CodexUsageRecord, i64)],
    retract: bool,
) {
    merge_records_into_request_split(split, records, retract, None);
}

/// Add fork records to a file's request-level split. A fork record's input is
/// net of the inherited baseline, so the long-context decision uses the larger
/// of the record's net input and the full request input recorded by the parse.
/// Records without a recorded full input are skipped, leaving their bucket
/// unverified so it keeps the aggregate rule.
pub(crate) fn merge_codex_fork_records_into_request_split(
    split: &mut crate::core::CodexFileRequestSplits,
    records: &[(CodexUsageRecord, i64)],
    full_request_inputs: &HashMap<i64, i64>,
) {
    merge_records_into_request_split(split, records, false, Some(full_request_inputs));
}

fn merge_records_into_request_split(
    split: &mut crate::core::CodexFileRequestSplits,
    records: &[(CodexUsageRecord, i64)],
    retract: bool,
    full_request_inputs: Option<&HashMap<i64, i64>>,
) {
    for (record, source_end_offset) in records {
        if !CostUsagePricing::counts_toward_codex_subscription(&record.model)
            || !CostUsagePricing::codex_request_split_applies(&record.model)
        {
            continue;
        }
        let input = record.input.max(0);
        let context_input = match full_request_inputs {
            Some(inputs) => {
                let Some(full_input) = inputs.get(source_end_offset).copied() else {
                    continue;
                };
                input.max(full_input.max(0))
            }
            None => input,
        };
        let values = [input, record.cached.max(0), record.output.max(0)];
        let bucket = split
            .entry(record.day_key.clone())
            .or_default()
            .entry(record.model.clone())
            .or_default();
        let target =
            if CostUsagePricing::codex_request_is_long_context(context_input.unsigned_abs()) {
                &mut bucket.long
            } else {
                &mut bucket.short
            };
        for (slot, value) in target.iter_mut().zip(values) {
            *slot = if retract {
                slot.saturating_sub(value)
            } else {
                slot.saturating_add(value)
            };
        }
    }
}

/// Take records an earlier pass merged back out of a day→model map: the
/// inverse of [`merge_codex_records_into_days`]. A bucket left empty is
/// dropped.
pub(crate) fn unmerge_codex_records_from_days(
    days: &mut std::collections::HashMap<String, std::collections::HashMap<String, Vec<i64>>>,
    records: &[(CodexUsageRecord, i64)],
) {
    for (record, _) in records {
        let Some(models) = days.get_mut(&record.day_key) else {
            continue;
        };
        let Some(packed) = models.get_mut(&record.model) else {
            continue;
        };
        let output = record.output.max(0);
        let reasoning = record.reasoning.unwrap_or(0).max(0).min(output);
        let merged = [record.input.max(0), record.cached.max(0), output, reasoning];
        for (slot, value) in packed.iter_mut().zip(merged) {
            *slot = slot.saturating_sub(value).max(0);
        }
        if packed.iter().take(3).all(|value| *value == 0) {
            models.remove(&record.model);
        }
        if models.is_empty() {
            days.remove(&record.day_key);
        }
    }
}

/// Apply one packed `[input, cached, output]` triple with an optional request-level split.
/// A split that does not reproduce `packed` exactly is ignored.
pub(crate) fn add_codex_packed_tokens_split(
    summary: &mut CostSummary,
    model: &str,
    packed: &[i64],
    pricing_day: Option<NaiveDate>,
    split: Option<&CodexRequestSplit>,
) -> Option<f64> {
    let input = packed.first().copied().unwrap_or(0);
    let cached = packed.get(1).copied().unwrap_or(0);
    let output = packed.get(2).copied().unwrap_or(0);
    let reasoning = packed
        .get(3)
        .copied()
        .map(|reasoning| u64::try_from(reasoning.max(0)).unwrap_or(0));
    let split = split.filter(|split| split.matches_packed(packed));
    add_codex_tokens_to_summary(
        summary,
        model,
        CodexTokenCounts::from_values(input, cached, output).with_reasoning(reasoning),
        pricing_day,
        split,
    )
}

/// Fold day→model→packed token maps into a cost summary (range-filtered).
/// Returns `(session_cost, has_tokens)` — caller adds cost to `total_cost_usd`.
pub(crate) fn add_codex_days_map_to_summary(
    summary: &mut CostSummary,
    days: &std::collections::HashMap<String, std::collections::HashMap<String, Vec<i64>>>,
    range: &CostUsageDayRange,
) -> (f64, bool) {
    add_codex_days_map_to_summary_split(summary, days, &CodexRequestSplits::new(), range)
}

/// [`add_codex_days_map_to_summary`] with the request-level splits that
/// `rebuild_cache_days` derives. A bucket with a verified split is priced per
/// request; any other bucket keeps the whole-aggregate rule.
pub(crate) fn add_codex_days_map_to_summary_split(
    summary: &mut CostSummary,
    days: &std::collections::HashMap<String, std::collections::HashMap<String, Vec<i64>>>,
    splits: &CodexRequestSplits,
    range: &CostUsageDayRange,
) -> (f64, bool) {
    let mut total_cost = 0.0;
    let mut has_tokens = false;
    for (day_key, models) in days {
        if !CostUsageDayRange::is_in_range(day_key, &range.since_key, &range.until_key) {
            continue;
        }
        let pricing_day = CostUsageDayRange::parse_day_key(day_key);
        for (model, packed) in models {
            let split = splits.get(day_key).and_then(|models| models.get(model));
            if let Some(cost) =
                add_codex_packed_tokens_split(summary, model, packed, pricing_day, split)
            {
                total_cost += cost;
                has_tokens = true;
            }
        }
    }
    (total_cost, has_tokens)
}

#[derive(Clone, Copy)]
pub(crate) struct CodexTokenCounts {
    input: u64,
    cached: u64,
    output: u64,
    reasoning: Option<u64>,
}

impl CodexTokenCounts {
    pub(crate) fn from_values(input: i64, cached: i64, output: i64) -> Self {
        let input = u64::try_from(input.max(0)).unwrap_or(0);
        Self {
            input,
            cached: u64::try_from(cached.max(0)).unwrap_or(0).min(input),
            output: u64::try_from(output.max(0)).unwrap_or(0),
            reasoning: None,
        }
    }

    fn with_reasoning(mut self, reasoning: Option<u64>) -> Self {
        self.reasoning = reasoning;
        self
    }

    fn is_empty(self) -> bool {
        self.input == 0 && self.cached == 0 && self.output == 0
    }
}

fn add_tokens(summary: &mut ModelTokenCounts, tokens: CodexTokenCounts) {
    let had_core_tokens = has_core_tokens(summary);
    merge_reasoning_tokens(
        &mut summary.reasoning_tokens,
        had_core_tokens,
        tokens.reasoning,
    );
    summary.input_tokens = summary.input_tokens.saturating_add(tokens.input);
    summary.output_tokens = summary.output_tokens.saturating_add(tokens.output);
    summary.cached_tokens = summary.cached_tokens.saturating_add(tokens.cached);
}

fn add_summary_tokens(summary: &mut CostSummary, tokens: CodexTokenCounts) {
    let had_core_tokens =
        summary.input_tokens != 0 || summary.output_tokens != 0 || summary.cached_tokens != 0;
    merge_reasoning_tokens(
        &mut summary.reasoning_tokens,
        had_core_tokens,
        tokens.reasoning,
    );
    summary.input_tokens = summary.input_tokens.saturating_add(tokens.input);
    summary.cached_tokens = summary.cached_tokens.saturating_add(tokens.cached);
    summary.output_tokens = summary.output_tokens.saturating_add(tokens.output);
}

fn has_core_tokens(counts: &ModelTokenCounts) -> bool {
    counts.input_tokens != 0 || counts.output_tokens != 0 || counts.cached_tokens != 0
}

fn merge_reasoning_tokens(
    reasoning_tokens: &mut Option<u64>,
    had_core_tokens: bool,
    incoming: Option<u64>,
) {
    match (had_core_tokens, *reasoning_tokens, incoming) {
        (false, _, incoming) => *reasoning_tokens = incoming,
        (true, None, _) => {}
        (true, Some(_), None) => *reasoning_tokens = None,
        (true, Some(previous), Some(incoming)) => {
            *reasoning_tokens = Some(previous.saturating_add(incoming));
        }
    }
}

pub(crate) fn add_codex_tokens_to_summary(
    summary: &mut CostSummary,
    model: &str,
    tokens: CodexTokenCounts,
    pricing_day: Option<NaiveDate>,
    split: Option<&CodexRequestSplit>,
) -> Option<f64> {
    if tokens.is_empty() {
        return None;
    }
    if !CostUsagePricing::counts_toward_codex_subscription(model) {
        return None;
    }

    // Included Auto-review requests (upstream #4452): the tokens stay in the
    // totals, the cost is an exact $0, and the row is not marked unpriced.
    // Explicit custom rates still price the model in the spend contract.
    if crate::core::codex_included_pricing::is_included_model_key(model) {
        let model_key = crate::core::codex_included_pricing::AUTO_REVIEW_MODEL.to_string();
        add_summary_tokens(summary, tokens);
        summary.by_model.entry(model_key.clone()).or_insert(0.0);
        add_tokens(
            summary.by_model_tokens.entry(model_key).or_default(),
            tokens,
        );
        return Some(0.0);
    }

    let is_routing_unpriced = is_unpriced_codex_routing_model(model);
    // Routing models (e.g. "codex-auto-review") keep their own name, so the
    // breakdown shows a deliberately-unpriced row distinct from the model-less
    // "unknown" sentinel.
    let model_key = if CostUsagePricing::is_codex_unattributed_model(model) {
        CostUsagePricing::CODEX_UNATTRIBUTED_MODEL.to_string()
    } else {
        model.to_string()
    };

    // Unattributed and routing-unpriced usage is visible but never priced and
    // must not trigger a models.dev catalog refresh (it is deliberately unpriced,
    // not "unknown yet"). Upstream 0.48.0 F18: codex-auto-review rows are retained
    // with cost-nil so priced rows in the same history stay ranked.
    if CostUsagePricing::is_codex_unattributed_model(&model_key) || is_routing_unpriced {
        add_summary_tokens(summary, tokens);
        summary.by_model.entry(model_key.clone()).or_insert(0.0);
        add_tokens(
            summary
                .by_model_tokens
                .entry(model_key.clone())
                .or_default(),
            tokens,
        );
        // Mark the breakdown as partial so the dashboard labels it (F18).
        summary.model_pricing_completeness.mark_unpriced(&model_key);
        return Some(0.0);
    }

    let priced = match split {
        Some(split) => CostUsagePricing::codex_split_cost_usd(
            &model_key,
            split.short_unsigned(),
            split.long_unsigned(),
            pricing_day,
        ),
        None => CostUsagePricing::codex_day_aggregate_cost_usd(
            &model_key,
            tokens.input,
            tokens.cached,
            tokens.output,
            pricing_day,
        ),
    };
    let uses_fallback_pricing = priced.is_none();
    let cost = priced.unwrap_or_else(|| {
        codex_cost_usd_fallback(&model_key, tokens.input, tokens.cached, tokens.output)
    });
    if uses_fallback_pricing {
        summary.unknown_models.insert(model_key.clone());
        summary.model_pricing_completeness.mark_unpriced(&model_key);
    }

    add_summary_tokens(summary, tokens);
    *summary.by_model.entry(model_key.clone()).or_insert(0.0) += cost;

    let speed_bucket = codex_speed_bucket(&model_key);
    *summary
        .by_speed
        .entry(speed_bucket.to_string())
        .or_insert(0.0) += cost;
    add_tokens(
        summary.by_model_tokens.entry(model_key).or_default(),
        tokens,
    );
    add_tokens(
        summary
            .by_speed_tokens
            .entry(speed_bucket.to_string())
            .or_default(),
        tokens,
    );
    Some(cost)
}

fn codex_speed_bucket(model: &str) -> &'static str {
    let normalized = model.to_ascii_lowercase();
    if normalized.contains("fast")
        || normalized.contains("priority")
        || normalized.contains("spark")
        || normalized.contains("smoke")
    {
        "fast"
    } else {
        "standard"
    }
}

fn codex_cost_usd_fallback(model: &str, input: u64, cached: u64, output: u64) -> f64 {
    let (input_price, cached_price, output_price) = match model.to_lowercase().as_str() {
        m if m.contains("gpt-4o-mini") => (0.15, 0.075, 0.60),
        m if m.contains("gpt-4o") => (2.50, 1.25, 10.00),
        m if m.contains("gpt-4-turbo") => (10.00, 5.00, 30.00),
        m if m.contains("gpt-4") => (30.00, 15.00, 60.00),
        m if m.contains("o1-mini") => (3.00, 1.50, 12.00),
        m if m.contains("o1") => (15.00, 7.50, 60.00),
        _ => (2.50, 1.25, 10.00),
    };

    let cached = cached.min(input);
    let non_cached = input.saturating_sub(cached);
    let input_cost = (non_cached as f64 / 1_000_000.0) * input_price;
    let cached_cost = (cached as f64 / 1_000_000.0) * cached_price;
    let output_cost = (output as f64 / 1_000_000.0) * output_price;

    input_cost + cached_cost + output_cost
}

#[cfg(test)]
pub(crate) mod tests;
