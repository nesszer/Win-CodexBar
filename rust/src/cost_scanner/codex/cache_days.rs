use super::*;
use crate::core::{
    CodexFileRequestSplits, CodexPriorityOverlay, CodexPriorityTurnsCursor, CodexRequestSplit,
    CodexRequestSplits, CodexSourceUsageRow, CodexUsageRecord, CostUsagePricing,
    pricing_mode_of_model, row_priced_model,
};
use std::collections::BTreeMap;

type DayModels = HashMap<String, HashMap<String, Vec<i64>>>;
type DayModelTargets<'a> = HashMap<&'a str, HashMap<String, HashSet<String>>>;

/// Priority/Ultrafast resolution for one cached file. Both [`derive_request_splits`]
/// and [`rebuild_cache_days`] consume this helper so split derivation and day
/// aggregation always address identical `(day, model)` buckets.
struct ResolvedFileOverlay {
    /// Overlaid day/model token map when trace evidence remapped at least one
    /// bucket; `None` means use `usage.days` directly.
    overlaid_days: Option<DayModels>,
    /// Verified per-bucket splits for `overlaid_days` on non-fork files.
    /// Carries either fresh row splits (when `codex_source_rows` agrees with
    /// `usage.codex_request_split`) or the remapped parse-time splits from
    /// `usage.codex_request_split` (when stale `codex_source_rows` matched
    /// token totals but had a stale request grouping).
    overlaid_splits: Option<CodexRequestSplits>,
}

fn persisted_day_splits(
    persisted: &CodexFileRequestSplits,
    day: &str,
) -> Option<HashMap<String, CodexRequestSplit>> {
    persisted.get(day).map(|models| {
        models
            .iter()
            .map(|(model, split)| (model.clone(), *split))
            .collect()
    })
}

fn row_overlay_model_maps<'a>(
    rows: &'a [CodexSourceUsageRow],
    overlay: &CodexPriorityOverlay<'_>,
) -> (DayModelTargets<'a>, DayModelTargets<'a>) {
    let mut plain_to_overlaid: DayModelTargets<'a> = HashMap::new();
    let mut overlaid_from_plain: DayModelTargets<'a> = HashMap::new();
    for row in rows {
        let plain_model = row_priced_model(row, None)
            .unwrap_or_else(|| CostUsagePricing::CODEX_UNATTRIBUTED_MODEL.to_string());
        let overlaid_model = row_priced_model(row, Some(overlay))
            .unwrap_or_else(|| CostUsagePricing::CODEX_UNATTRIBUTED_MODEL.to_string());
        plain_to_overlaid
            .entry(row.day_key.as_str())
            .or_default()
            .entry(plain_model.clone())
            .or_default()
            .insert(overlaid_model.clone());
        overlaid_from_plain
            .entry(row.day_key.as_str())
            .or_default()
            .entry(overlaid_model)
            .or_default()
            .insert(plain_model);
    }
    (plain_to_overlaid, overlaid_from_plain)
}

fn disagreeing_persisted_splits<'a>(
    day: &str,
    usage_models: &HashMap<String, Vec<i64>>,
    persisted: &'a CodexFileRequestSplits,
    plain_row_splits: &CodexRequestSplits,
) -> Vec<(&'a str, CodexRequestSplit)> {
    let Some(day_persisted) = persisted.get(day) else {
        return Vec::new();
    };
    let mut disagreeing = Vec::new();
    for (base_model, split) in day_persisted {
        let Some(packed) = usage_models.get(base_model) else {
            continue;
        };
        if !split.matches_packed(packed) {
            continue;
        }
        let row_split = plain_row_splits
            .get(day)
            .and_then(|models| models.get(base_model))
            .copied();
        if row_split != Some(*split) {
            disagreeing.push((base_model.as_str(), *split));
        }
    }
    disagreeing
}

fn target_model_accepts_split(target_model: &str, split: &CodexRequestSplit) -> bool {
    let has_long = split.long.iter().any(|&value| value > 0);
    if has_long && pricing_mode_of_model(target_model) == "priority" {
        return CostUsagePricing::codex_fast_lane_covers(target_model, u64::MAX);
    }
    true
}

fn remap_stale_day_splits<'a>(
    day: &str,
    disagreeing: &[(&'a str, CodexRequestSplit)],
    overlaid_day_models: &HashMap<String, Vec<i64>>,
    plain_to_overlaid: &DayModelTargets<'_>,
    overlaid_from_plain: &DayModelTargets<'_>,
) -> Option<Vec<(&'a str, String, CodexRequestSplit)>> {
    let day_plain_to_overlaid = plain_to_overlaid.get(day)?;
    let day_overlaid_from_plain = overlaid_from_plain.get(day)?;
    let mut remapped = Vec::with_capacity(disagreeing.len());
    for &(base_model, split) in disagreeing {
        let targets = day_plain_to_overlaid.get(base_model)?;
        if targets.len() != 1 {
            return None;
        }
        let target_model = targets.iter().next()?.clone();
        let sources = day_overlaid_from_plain.get(&target_model)?;
        if sources.len() != 1 || !sources.contains(base_model) {
            return None;
        }
        let overlaid_packed = overlaid_day_models.get(&target_model)?;
        if !split.matches_packed(overlaid_packed)
            || !target_model_accepts_split(&target_model, &split)
        {
            return None;
        }
        remapped.push((base_model, target_model, split));
    }
    Some(remapped)
}

/// Resolve a file's Priority/Ultrafast overlaid days and verified request splits
/// using the same row sources for both [`derive_request_splits`] and
/// [`rebuild_cache_days`].
fn resolve_file_overlay(
    cache: &CostUsageCache,
    path: &str,
    usage: &CostUsageFileUsage,
    cursor: Option<&CodexPriorityTurnsCursor>,
    forked: bool,
) -> ResolvedFileOverlay {
    let overlay_rows = if forked {
        cache
            .codex_source_rows
            .get(path)
            .map(|source| source.rows.as_slice())
            .or_else(|| cache.codex_fork_rows.get(path).map(Vec::as_slice))
    } else {
        cache
            .codex_source_rows
            .get(path)
            .map(|source| source.rows.as_slice())
    };
    let Some(overlay) = cursor.and_then(|cursor| cursor.overlay_for_file(Path::new(path))) else {
        return ResolvedFileOverlay {
            overlaid_days: None,
            overlaid_splits: None,
        };
    };
    let Some(rows) = overlay_rows else {
        return ResolvedFileOverlay {
            overlaid_days: None,
            overlaid_splits: None,
        };
    };
    let plain = days_from_codex_source_rows_with_priority(rows, None);
    if day_token_totals(&plain) != day_token_totals(&usage.days) {
        return ResolvedFileOverlay {
            overlaid_days: None,
            overlaid_splits: None,
        };
    }
    let overlaid_raw = days_from_codex_source_rows_with_priority(rows, Some(&overlay));
    if overlaid_raw == plain {
        return ResolvedFileOverlay {
            overlaid_days: None,
            overlaid_splits: None,
        };
    }
    if forked {
        return ResolvedFileOverlay {
            overlaid_days: Some(overlaid_raw),
            overlaid_splits: None,
        };
    }
    let overlaid_row_splits = request_splits_by_bucket(rows, Some(&overlay));
    if usage.codex_request_split.is_empty() {
        return ResolvedFileOverlay {
            overlaid_days: Some(overlaid_raw),
            overlaid_splits: Some(overlaid_row_splits),
        };
    }

    // Matching day token totals alone do not prove `codex_source_rows` has the
    // current request grouping (e.g. an active file rewritten from two 150K
    // requests to one 300K request while its tail stays unfinished). Validate
    // against `usage.codex_request_split` per day and remap the fresh split to
    // the overlaid model key when the rewrite maps cleanly 1-to-1.
    let plain_row_splits = request_splits_by_bucket(rows, None);
    let (plain_to_overlaid, overlaid_from_plain) = row_overlay_model_maps(rows, &overlay);
    let mut resolved_days: DayModels = HashMap::with_capacity(usage.days.len());
    let mut resolved_splits: CodexRequestSplits = HashMap::with_capacity(usage.days.len());
    let mut any_day_overlaid = false;

    for (day, usage_models) in &usage.days {
        let Some(overlaid_day_models) = overlaid_raw.get(day) else {
            resolved_days.insert(day.clone(), usage_models.clone());
            if let Some(day_persisted) = persisted_day_splits(&usage.codex_request_split, day) {
                resolved_splits.insert(day.clone(), day_persisted);
            }
            continue;
        };
        let disagreeing = disagreeing_persisted_splits(
            day,
            usage_models,
            &usage.codex_request_split,
            &plain_row_splits,
        );
        if disagreeing.is_empty() {
            if plain.get(day) != Some(overlaid_day_models) {
                any_day_overlaid = true;
            }
            resolved_days.insert(day.clone(), overlaid_day_models.clone());
            if let Some(day_splits) = overlaid_row_splits.get(day) {
                resolved_splits.insert(day.clone(), day_splits.clone());
            }
            continue;
        }

        if let Some(remapped) = remap_stale_day_splits(
            day,
            &disagreeing,
            overlaid_day_models,
            &plain_to_overlaid,
            &overlaid_from_plain,
        ) {
            let mut day_models = overlaid_day_models.clone();
            let mut day_splits = overlaid_row_splits.get(day).cloned().unwrap_or_default();
            for (base_model, target_model, split) in remapped {
                if let Some(fresh_packed) = usage_models.get(base_model) {
                    day_models.insert(target_model.clone(), fresh_packed.clone());
                }
                if CostUsagePricing::counts_toward_codex_subscription(&target_model)
                    && CostUsagePricing::codex_request_split_applies(&target_model)
                {
                    day_splits.insert(target_model, split);
                } else {
                    day_splits.remove(&target_model);
                }
            }
            if day_models != *usage_models {
                any_day_overlaid = true;
            }
            resolved_days.insert(day.clone(), day_models);
            if !day_splits.is_empty() {
                resolved_splits.insert(day.clone(), day_splits);
            }
        } else {
            resolved_days.insert(day.clone(), usage_models.clone());
            if let Some(day_persisted) = persisted_day_splits(&usage.codex_request_split, day) {
                resolved_splits.insert(day.clone(), day_persisted);
            }
        }
    }

    if !any_day_overlaid {
        return ResolvedFileOverlay {
            overlaid_days: None,
            overlaid_splits: None,
        };
    }
    ResolvedFileOverlay {
        overlaid_days: Some(resolved_days),
        overlaid_splits: Some(resolved_splits),
    }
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
        let resolved = resolve_file_overlay(cache, path, usage, cursor, forked);
        let file_days = resolved.overlaid_days.as_ref().unwrap_or(&usage.days);
        let source_rows = (!forked && resolved.overlaid_splits.is_none())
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
        let fallback_row_splits = source_rows.map(|rows| request_splits_by_bucket(rows, None));
        // When no Priority overlay remapped `usage.days`, prefer the file's
        // parse-time split over `codex_source_rows` (which can lag behind
        // `usage.days` on an active append or rewrite with an unfinished tail),
        // falling back to `codex_source_rows` for older caches without a saved
        // split. Forks never keep a persisted split.
        let persisted_splits =
            (!forked && resolved.overlaid_splits.is_none()).then_some(&usage.codex_request_split);
        for (day, models) in file_days {
            for (model, packed) in models {
                let verified = if forked {
                    None
                } else if let Some(overlaid_splits) = &resolved.overlaid_splits {
                    overlaid_splits
                        .get(day)
                        .and_then(|models| models.get(model))
                        .filter(|split| split.matches_packed(packed))
                } else {
                    persisted_splits
                        .and_then(|splits| splits.get(day))
                        .and_then(|models| models.get(model))
                        .filter(|split| split.matches_packed(packed))
                        .or_else(|| {
                            fallback_row_splits
                                .as_ref()
                                .and_then(|splits| splits.get(day))
                                .and_then(|models| models.get(model))
                                .filter(|split| split.matches_packed(packed))
                        })
                };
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
        let forked =
            usage.codex_forked_from_id.is_some() || usage.codex_lineage.uses_parent_baseline();
        let resolved = resolve_file_overlay(cache, path, usage, cursor, forked);
        let file_days = resolved.overlaid_days.as_ref().unwrap_or(&usage.days);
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
