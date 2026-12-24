use super::*;
use crate::core::{
    CodexFileRequestSplits, CodexPriorityOverlay, CodexPriorityTurnsCursor, CodexRequestSplit,
    CodexRequestSplits, CodexSourceUsageRow, CodexUsageRecord, CostUsagePricing, row_priced_model,
};
use std::collections::BTreeMap;

type DayModels = HashMap<String, HashMap<String, Vec<i64>>>;

/// Resolve a file's Priority/Ultrafast overlaid days using the same row sources
/// as [`rebuild_cache_days`], so split derivation and day aggregation always
/// address identical `(day, model)` buckets.
fn resolved_file_days<'a>(
    cache: &'a CostUsageCache,
    path: &str,
    usage: &'a CostUsageFileUsage,
    cursor: Option<&'a CodexPriorityTurnsCursor>,
) -> (Option<DayModels>, Option<CodexPriorityOverlay<'a>>) {
    let overlay_rows = cache
        .codex_source_rows
        .get(path)
        .map(|source| source.rows.as_slice())
        .or_else(|| cache.codex_fork_rows.get(path).map(Vec::as_slice));
    let overlay = cursor.and_then(|cursor| cursor.overlay_for_file(Path::new(path)));
    let overlaid = overlay
        .as_ref()
        .zip(overlay_rows)
        .and_then(|(overlay, rows)| priority_days(rows, &usage.days, overlay));
    (overlaid, overlay)
}

/// Derives the request-level long-context splits of every day/model bucket from
/// `files`, their source rows and the priority overlay. It reads neither
/// `days` nor writes it, so a cache loaded with days but without files keeps them.
pub(crate) fn derive_request_splits(cache: &CostUsageCache) -> CodexRequestSplits {
    let mut split_acc: HashMap<String, HashMap<String, Option<CodexRequestSplit>>> = HashMap::new();
    let cursor = cache.codex_priority_turns_cursor.as_ref();
    for (path, usage) in &cache.files {
        // Forks never split. A last-only row's input is net of the inherited parent
        // baseline, so its size is not the real context. Their buckets stay
        // unverified and keep the whole-aggregate rule, which is never below main.
        let forked =
            usage.codex_forked_from_id.is_some() || usage.codex_lineage.uses_parent_baseline();
        let (overlaid, overlay) = resolved_file_days(cache, path, usage, cursor);
        let file_days = overlaid.as_ref().unwrap_or(&usage.days);
        let source_rows = (!forked)
            .then(|| {
                cache
                    .codex_source_rows
                    .get(path)
                    .map(|source| source.rows.as_slice())
            })
            .flatten();
        // Only rows that reproduce a bucket exactly are trusted. A bucket this
        // file cannot verify poisons its day/model total, which then keeps the
        // whole-aggregate rule.
        let split_overlay = overlaid.as_ref().and(overlay.as_ref());
        let row_splits = source_rows.map(|rows| request_splits_by_bucket(rows, split_overlay));
        // When no Priority overlay remapped `usage.days`, prefer the file's
        // parse-time split over `codex_source_rows` (which can lag behind
        // `usage.days` on an active append or rewrite with an unfinished tail),
        // falling back to `codex_source_rows` for older caches without a saved
        // split. Forks never keep a persisted split.
        let persisted_splits =
            (!forked && overlaid.is_none()).then_some(&usage.codex_request_split);
        for (day, models) in file_days {
            for (model, packed) in models {
                let verified = persisted_splits
                    .and_then(|splits| splits.get(day))
                    .and_then(|models| models.get(model))
                    .filter(|split| split.matches_packed(packed))
                    .or_else(|| {
                        row_splits
                            .as_ref()
                            .and_then(|splits| splits.get(day))
                            .and_then(|models| models.get(model))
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

pub(super) fn rebuild_cache_days(cache: &mut CostUsageCache) {
    cache.days.clear();
    let files = &cache.files;
    cache.codex_fork_rows.retain(|path, _| {
        files.get(path).is_some_and(|usage| {
            (usage.codex_forked_from_id.is_some() || usage.codex_lineage.uses_parent_baseline())
                && !usage.codex_unresolved_fork_parent
        })
    });
    cache.codex_request_splits = derive_request_splits(cache);
    let cursor = cache.codex_priority_turns_cursor.as_ref();
    for (path, usage) in &cache.files {
        let (overlaid, _) = resolved_file_days(cache, path, usage, cursor);
        let file_days = overlaid.as_ref().unwrap_or(&usage.days);
        for (day, models) in file_days {
            let day_entry = cache.days.entry(day.clone()).or_default();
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
        if !CostUsagePricing::counts_toward_codex_subscription(&model)
            || !CostUsagePricing::codex_request_split_applies(&model)
        {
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

pub(super) fn file_request_splits_from_source_rows(
    rows: &[CodexSourceUsageRow],
) -> CodexFileRequestSplits {
    request_splits_by_bucket(rows, None)
        .into_iter()
        .map(|(day, models)| (day, models.into_iter().collect()))
        .collect()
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
