use super::*;
use crate::core::{
    CodexPriorityOverlay, CodexRequestSplit, CodexRequestSplits, CodexSourceUsageRow,
    CodexUsageRecord, CostUsagePricing, row_priced_model,
};
use std::collections::BTreeMap;

type DayModels = HashMap<String, HashMap<String, Vec<i64>>>;

/// Derives the request-level long-context splits of every day/model bucket from
/// `files`, their source rows and the priority overlay. It reads neither
/// `days` nor writes it, so a cache loaded with days but without files keeps them.
pub(crate) fn derive_request_splits(cache: &CostUsageCache) -> CodexRequestSplits {
    let mut split_acc: HashMap<String, HashMap<String, Option<CodexRequestSplit>>> = HashMap::new();
    let cursor = cache.codex_priority_turns_cursor.as_ref();
    for (path, usage) in cache.counted_files() {
        let forked =
            usage.codex_forked_from_id.is_some() || usage.codex_lineage.uses_parent_baseline();
        // A fork's own rows are kept apart from the source-row cache because their
        // input is net of the inherited parent baseline; the parse-time split uses
        // the full request input before that subtraction to choose the tier.
        let rows = if forked {
            cache.codex_fork_rows.get(path).map(Vec::as_slice)
        } else {
            cache
                .codex_source_rows
                .get(path)
                .map(|source| source.rows.as_slice())
        };
        let overlay = cursor.and_then(|cursor| cursor.overlay_for_file(Path::new(path)));
        let overlaid = overlay
            .as_ref()
            .zip(rows)
            .and_then(|(overlay, rows)| priority_days(rows, &usage.days, overlay));
        let file_days = overlaid.as_ref().unwrap_or(&usage.days);
        // Only rows that reproduce a bucket exactly are trusted. A bucket this
        // file cannot verify poisons its day/model total, which then keeps the
        // whole-aggregate rule.
        let split_overlay = overlaid.as_ref().and(overlay.as_ref());
        let row_splits = match rows {
            // A fork's rows are net of the inherited input, so they can't tell the tier.
            Some(rows) if !forked => request_splits_by_bucket(rows, split_overlay),
            _ => CodexRequestSplits::new(),
        };
        // Stored rows lag behind a file that is still being written, so a bucket
        // they don't match uses the split saved at parse time. The priority overlay
        // changes the buckets that split was built for, so it can't be used then.
        let parsed_splits = overlaid.is_none().then_some(&usage.codex_request_split);
        for (day, models) in file_days {
            for (model, packed) in models {
                let verified = row_splits
                    .get(day)
                    .and_then(|models| models.get(model))
                    .filter(|split| split.matches_packed(packed))
                    .or_else(|| {
                        parsed_splits?
                            .get(day)?
                            .get(model)
                            .filter(|split| split.matches_packed(packed))
                    });
                let slot = split_acc
                    .entry(day.clone())
                    .or_default()
                    .entry(model.clone())
                    .or_insert_with(|| Some(CodexRequestSplit::default()));
                match (slot.is_some(), verified) {
                    (true, Some(split)) => {
                        if let Some(total) = slot.as_mut() {
                            total.add(split);
                        }
                    }
                    _ => *slot = None,
                }
            }
        }
    }
    split_acc
        .into_iter()
        .filter_map(|(day, models)| {
            let models: HashMap<String, CodexRequestSplit> = models
                .into_iter()
                .filter_map(|(model, split)| split.map(|split| (model, split)))
                .collect();
            (!models.is_empty()).then_some((day, models))
        })
        .collect()
}

/// Derives the splits of a cache loaded from disk. Only `codex_request_splits`
/// is written; `days` is left exactly as loaded.
pub fn hydrate_request_splits(cache: &mut CostUsageCache) {
    cache.codex_request_splits = derive_request_splits(cache);
}

/// The part of an oversized cache that must still be saved: archived rollouts
/// have no plain file left to read again, so dropping them would lose their cost
/// for good. `None` when nothing is archived. The result is marked incomplete,
/// so the next scan reads the live sessions again. It keeps the range the
/// archives were read for, so a wider window decodes them again.
pub(crate) fn archived_only_cache(cache: &CostUsageCache) -> Option<CostUsageCache> {
    let mut reduced = cache.clone();
    let _removed = crate::core::keep_archived_only(&mut reduced.files, &mut reduced.days);
    if reduced.files.is_empty() {
        return None;
    }
    let files = &reduced.files;
    reduced
        .codex_source_rows
        .retain(|key, _| files.contains_key(key));
    reduced
        .codex_fork_rows
        .retain(|key, _| files.contains_key(key));
    reduced
        .codex_withheld_forks
        .retain(|key| files.contains_key(key));
    if reduced.codex_withheld_forks.is_empty() {
        reduced.codex_withheld_lineage.clear();
    }
    // The next scan compares the logs again.
    reduced.codex_session_copies.clear();
    reduced.codex_different_logs.clear();
    reduced
        .codex_logs_to_reread
        .retain(|key| files.contains_key(key));
    // Subtracting plain file days cannot undo a Priority overlay, so the day
    // totals are added up again.
    rebuild_cache_days(&mut reduced);
    reduced.codex_scan_incomplete = true;
    let pending_range = (
        reduced.codex_pending_scan_since_key.take(),
        reduced.codex_pending_scan_until_key.take(),
    );
    if reduced.scan_since_key.is_none() || reduced.scan_until_key.is_none() {
        (reduced.scan_since_key, reduced.scan_until_key) = pending_range;
    }
    reduced.codex_pending_scan_root_paths.clear();
    reduced.codex_pending_scan_timezone = None;
    reduced.codex_pending_paths.clear();
    reduced.codex_scan_pause_reason = None;
    reduced.last_scan_unix_ms = 0;
    reduced.previous_report = None;
    Some(reduced)
}

pub(super) fn rebuild_cache_days(cache: &mut CostUsageCache) {
    let files = &cache.files;
    cache.codex_fork_rows.retain(|path, _| {
        files.get(path).is_some_and(|usage| {
            (usage.codex_forked_from_id.is_some() || usage.codex_lineage.uses_parent_baseline())
                && !usage.codex_unresolved_fork_parent
        })
    });
    cache.codex_request_splits = derive_request_splits(cache);
    let cursor = cache.codex_priority_turns_cursor.as_ref();
    let mut days = DayModels::new();
    for (path, usage) in cache.counted_files() {
        let rows = cache
            .codex_source_rows
            .get(path)
            .map(|source| source.rows.as_slice())
            .or_else(|| cache.codex_fork_rows.get(path).map(Vec::as_slice));
        let overlay = cursor.and_then(|cursor| cursor.overlay_for_file(Path::new(path)));
        let overlaid = overlay
            .as_ref()
            .zip(rows)
            .and_then(|(overlay, rows)| priority_days(rows, &usage.days, overlay));
        let file_days = overlaid.as_ref().unwrap_or(&usage.days);
        for (day, models) in file_days {
            let day_entry = days.entry(day.clone()).or_default();
            for (model, packed) in models {
                let dest = day_entry
                    .entry(model.clone())
                    .or_insert_with(|| vec![0, 0, 0]);
                if dest.len() < 3 {
                    dest.resize(3, 0);
                }

                let had_core_tokens = dest[0] != 0 || dest[1] != 0 || dest[2] != 0;
                let source_input = packed.first().copied().unwrap_or(0);
                let source_cached = packed.get(1).copied().unwrap_or(0);
                let source_output = packed.get(2).copied().unwrap_or(0);
                let source_has_tokens =
                    source_input != 0 || source_cached != 0 || source_output != 0;
                let source_reasoning = packed
                    .get(3)
                    .copied()
                    .map(|reasoning| reasoning.max(0).min(source_output.max(0)));

                dest[0] = dest[0].saturating_add(source_input);
                dest[1] = dest[1].saturating_add(source_cached);
                dest[2] = dest[2].saturating_add(source_output);

                if !source_has_tokens {
                    continue;
                }

                if !had_core_tokens {
                    match source_reasoning {
                        Some(reasoning) => {
                            if dest.len() >= 4 {
                                dest[3] = reasoning.min(dest[2].max(0));
                            } else {
                                dest.push(reasoning.min(dest[2].max(0)));
                            }
                        }
                        None => dest.truncate(3),
                    }
                    continue;
                }

                match (dest.get(3).copied(), source_reasoning) {
                    (Some(previous), Some(reasoning)) => {
                        let merged = previous.saturating_add(reasoning).min(dest[2].max(0));
                        dest[3] = merged;
                    }
                    _ => dest.truncate(3),
                }
            }
        }
    }
    cache.days = days;
}

/// Request-level long-context split of one file's rows, keyed day -> model with
/// the same priced-model keys that `days_from_codex_source_rows` uses.
fn request_splits_by_bucket(
    rows: &[CodexSourceUsageRow],
    overlay: Option<&CodexPriorityOverlay<'_>>,
) -> CodexRequestSplits {
    let mut splits: CodexRequestSplits = HashMap::new();
    for row in rows {
        let model = row_priced_model(row, overlay)
            .unwrap_or_else(|| CostUsagePricing::CODEX_UNATTRIBUTED_MODEL.to_string());
        if !CostUsagePricing::codex_request_split_applies(&model) {
            continue;
        }
        let input = row.input.max(0);
        let values = [input, row.cached.max(0), row.output.max(0)];
        let split = splits
            .entry(row.day_key.clone())
            .or_default()
            .entry(model)
            .or_default();
        let target = if CostUsagePricing::codex_request_is_long_context(input.unsigned_abs()) {
            &mut split.long
        } else {
            &mut split.short
        };
        for (slot, value) in target.iter_mut().zip(values) {
            *slot = slot.saturating_add(value);
        }
    }
    splits
}

/// Day totals for one file with Priority trace evidence applied, or `None`
/// when no row is affected or the retained source rows no longer match the
/// file's parsed day totals (a stale row cache must never replace newer data).
fn priority_days(
    rows: &[CodexSourceUsageRow],
    parsed_days: &DayModels,
    overlay: &CodexPriorityOverlay<'_>,
) -> Option<DayModels> {
    let plain = days_from_codex_source_rows_with_priority(rows, None);
    if day_token_totals(&plain) != day_token_totals(parsed_days) {
        return None;
    }
    let overlaid = days_from_codex_source_rows_with_priority(rows, Some(overlay));
    (overlaid != plain).then_some(overlaid)
}

fn day_token_totals(days: &DayModels) -> BTreeMap<&str, (i64, i64, i64)> {
    let mut totals = BTreeMap::new();
    for (day, models) in days {
        let entry: &mut (i64, i64, i64) = totals.entry(day.as_str()).or_default();
        for packed in models.values() {
            entry.0 = entry.0.saturating_add(packed.first().copied().unwrap_or(0));
            entry.1 = entry.1.saturating_add(packed.get(1).copied().unwrap_or(0));
            entry.2 = entry.2.saturating_add(packed.get(2).copied().unwrap_or(0));
        }
    }
    totals
}

pub(super) fn days_from_codex_source_rows(rows: &[CodexSourceUsageRow]) -> DayModels {
    days_from_codex_source_rows_with_priority(rows, None)
}

fn days_from_codex_source_rows_with_priority(
    rows: &[CodexSourceUsageRow],
    overlay: Option<&CodexPriorityOverlay<'_>>,
) -> DayModels {
    let mut days: DayModels = HashMap::new();
    for row in rows {
        let model = row_priced_model(row, overlay)
            .unwrap_or_else(|| CostUsagePricing::CODEX_UNATTRIBUTED_MODEL.to_string());
        let record = CodexUsageRecord {
            day_key: row.day_key.clone(),
            timestamp: row.timestamp,
            model,
            input: row.input,
            cached: row.cached,
            output: row.output,
            reasoning: row.reasoning,
            turn_id: row.turn_id.clone(),
        };
        let packed = days
            .entry(record.day_key.clone())
            .or_default()
            .entry(record.model.clone())
            .or_default();
        JsonlScanner::merge_codex_record_into_packed(packed, &record);
    }
    days
}
