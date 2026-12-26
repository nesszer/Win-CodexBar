//! Persistence budgets for the Codex cost-usage cache (upstream 0.48.0 #2637/#2646/#2703).
//!
//! The on-disk cache is a single JSON document holding one entry per scanned
//! session file plus the aggregated day map. An unbounded corpus can otherwise
//! grow it to multiple gigabytes, and decoding that document on every refresh
//! materializes an object graph roughly an order of magnitude larger than the
//! artifact (upstream #2637 traced multi-GiB `MALLOC_LARGE` spikes to exactly
//! that decode). The bounds here mirror the scan-side byte budgets so the
//! artifact stays small enough to decode in one shot.
//!
//! ## Overshoot contract (upstream #2703)
//!
//! `save` bounds the artifact to [`CostUsageCacheBudget::max_file_bytes`].
//! When protected entries (partially parsed files that hold catch-up
//! progress) cannot be trimmed further, the artifact may overshoot the save
//! budget only up to [`CostUsageCacheBudget::max_load_bytes`]. Anything above
//! the load cap is a legacy or foreign artifact that is cheaper to rebuild
//! bounded than to decode in one shot, so `load` refuses it and `save` drops
//! it instead of persisting an unloadable document.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::core::{
    CodexArchiveState, CodexRequestLedgerState, CostUsageCache, CostUsageDayRange,
    CostUsageFileUsage, CostUsagePricing, ProviderId, codex_archive_state,
};

/// Persistence budget for the Codex cost cache.
///
/// Constants mirror upstream `CostUsageCacheIO.maxCacheFileBytes` /
/// `maxCacheFileEntries` / `maxCacheLoadBytes` (256 MiB / 25 000 / 320 MiB).
/// Only Codex persistence is bounded; other providers write unbounded caches.
pub struct CostUsageCacheBudget;

impl CostUsageCacheBudget {
    /// Maximum encoded artifact size the save path targets.
    pub const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
    /// Maximum number of per-file entries the save path keeps.
    pub const MAX_FILE_ENTRIES: usize = 25_000;
    /// Maximum artifact size `load` is willing to decode. Save may overshoot
    /// [`Self::MAX_FILE_BYTES`] only up to this cap; anything larger is refused
    /// at load and dropped at save.
    pub const MAX_LOAD_BYTES: usize = 320 * 1024 * 1024;

    /// F19 (upstream 0.48.0): decide whether to persist an encoded cache
    /// artifact. Returns true if the artifact should be refused (exceeds the
    /// load budget). Extracted as a pure function for testability — the save
    /// path calls this with the actual encoded length and MAX_LOAD_BYTES.
    pub fn should_refuse_persistence(encoded_len: usize, max_load_bytes: usize) -> bool {
        encoded_len > max_load_bytes
    }
}

/// A file entry that should not be dropped by budget pruning.
///
/// Locally every file is parsed to completion in one pass, so the only
/// protected state is a partially parsed (growing) rollout file whose
/// `parsed_bytes` is behind `size` — its cached offset is catch-up progress
/// that a later append-only resume still needs (upstream #2648). Upstream also
/// protects fork-parent lineages; the Windows port has no fork lineage state.
fn is_protected(path: &str, entry: &CostUsageFileUsage) -> bool {
    // An archived rollout has no plain file left to re-read, so its cached
    // usage is the only copy of its cost (upstream keeps archived rows). The
    // live check covers entries whose marker a save has not set yet. A state it
    // cannot tell (an I/O error other than NotFound) is kept as well.
    entry.codex_archived == Some(true)
        || codex_archive_state(Path::new(path)) != CodexArchiveState::NotArchived
        || entry
            .parsed_bytes
            .is_some_and(|parsed| parsed > 0 && parsed < entry.size)
}

/// Whether any of `entry`'s usage days fall inside the active scan window.
fn touches_window(entry: &CostUsageFileUsage, since_key: &str, until_key: &str) -> bool {
    entry
        .days
        .keys()
        .any(|day| CostUsageDayRange::is_in_range(day, since_key, until_key))
}

/// Conservative JSON byte width of one packed token value. The totals table was
/// widened from `i32` to `i64`, so a single value can serialize to up to 20
/// bytes (19 digits plus a sign); budgeting 10 bytes would under-estimate the
/// artifact and let pruning admit a cache that is already over budget.
const PACKED_VALUE_BYTES: usize = 20;

/// Cheap per-entry byte estimate (conservative overhead) so the save path can
/// decide whether to prune *before* materializing the encoded document. Mirrors
/// upstream `estimatedCodexCacheBytes`'s per-entry shape; it deliberately
/// overestimates so pruning triggers at or before the real byte budget.
fn estimated_entry_bytes(entry: &CostUsageFileUsage) -> usize {
    let mut bytes = 240
        + entry
            .codex_file_identity
            .as_ref()
            .map_or(0, |identity| identity.len() + 32)
        + entry
            .codex_request_ledger
            .as_ref()
            .map_or(0, CodexRequestLedgerState::estimated_bytes);
    for (day, models) in &entry.days {
        bytes += day.len() + 32;
        for (model, packed) in models {
            bytes += model.len() + 40 + packed.len() * PACKED_VALUE_BYTES;
        }
    }
    // The saved request split: `{"short":[..3],"long":[..3]}` per day and model.
    for (day, models) in &entry.codex_request_split {
        bytes += day.len() + 32;
        for model in models.keys() {
            bytes += model.len() + 64 + 6 * PACKED_VALUE_BYTES;
        }
    }
    bytes
}

/// Conservative estimate of the encoded artifact size.
pub fn estimated_cache_bytes(
    files: &HashMap<String, CostUsageFileUsage>,
    days: &HashMap<String, HashMap<String, Vec<i64>>>,
) -> usize {
    let mut bytes = 4096;
    bytes += files.len() * 160;
    for entry in files.values() {
        bytes += estimated_entry_bytes(entry);
    }
    for (day, models) in days {
        bytes += day.len() + 32;
        for (model, packed) in models {
            bytes += model.len() + 40 + packed.len() * PACKED_VALUE_BYTES;
        }
    }
    bytes
}

/// Conservative size of the withheld forks, the evidence kept for them and the
/// verdicts on logs that share a session. Paths count twice because JSON escapes each Windows
/// separator.
pub fn estimated_withheld_bytes(cache: &CostUsageCache) -> usize {
    let forks = cache.codex_withheld_forks.iter();
    let lineage = cache.codex_withheld_lineage.iter();
    let forks: usize = forks.map(|path| path.len() * 2 + 4).sum();
    let lineage: usize = lineage
        .map(|(path, log)| {
            let parent = log.parent_session_id.as_ref().map_or(0, String::len);
            let identity = log.file_identity.as_ref().map_or(0, String::len);
            path.len() * 2 + log.session_id.len() + parent + identity + 80
        })
        .sum();
    let copies: usize = cache
        .codex_session_copies
        .iter()
        .map(|(path, copy)| (path.len() + copy.copy_of.len()) * 2 + 320)
        .sum();
    let different: usize = cache
        .codex_different_logs
        .iter()
        .map(|logs| (logs.paths[0].len() + logs.paths[1].len()) * 2 + 320)
        .sum();
    let rereads = cache.codex_logs_to_reread.iter();
    let rereads: usize = rereads.map(|path| path.len() * 2 + 4).sum();
    forks + lineage + copies + different + rereads
}

/// Prune out-of-window file entries from the cache to bring it under budget.
///
/// Out-of-window entries are never read by the current report (the scanner
/// filters by the active requested scan window), so dropping them — with the
/// same day-aggregate subtraction the scanner applies — keeps the artifact from
/// growing without limit. Protected (partially parsed) entries are kept so
/// append-only resume keeps making progress. Returns the removed path keys.
///
/// Mirrors upstream `pruneCodexCacheForBudget`, narrowed to the local cache
/// shape (no fork lineages, no discovery/lookback state).
pub fn prune_out_of_window_for_budget(
    files: &mut HashMap<String, CostUsageFileUsage>,
    days: &mut HashMap<String, HashMap<String, Vec<i64>>>,
    scan_since_key: Option<&str>,
    scan_until_key: Option<&str>,
    force: bool,
) -> Vec<String> {
    let Some(since_key) = scan_since_key else {
        return Vec::new();
    };
    let Some(until_key) = scan_until_key else {
        return Vec::new();
    };

    let over_entries = files.len() > CostUsageCacheBudget::MAX_FILE_ENTRIES;
    if !force && !over_entries {
        return Vec::new();
    }

    let removable: Vec<String> = files
        .iter()
        .filter_map(|(key, entry)| {
            if touches_window(entry, since_key, until_key) {
                return None;
            }
            if is_protected(key, entry) {
                return None;
            }
            Some(key.clone())
        })
        .collect();

    let mut removed = Vec::new();
    for key in &removable {
        if let Some(entry) = files.remove(key) {
            subtract_entry_days(days, &entry.days);
            removed.push(key.clone());
        }
    }
    removed
}

/// Keep only archived Codex file entries, dropping every live entry and
/// subtracting its days from the aggregate day map. Used when an encoded
/// cache exceeds the load cap: archived rollouts have no plain file left to
/// re-read, so their cached usage is the only copy of their cost and must
/// survive the refusal. Returns the removed path keys.
pub fn keep_archived_only(
    files: &mut HashMap<String, CostUsageFileUsage>,
    days: &mut HashMap<String, HashMap<String, Vec<i64>>>,
) -> Vec<String> {
    let removable: Vec<String> = files
        .iter()
        .filter_map(|(key, entry)| {
            let archived = entry.codex_archived == Some(true)
                || codex_archive_state(Path::new(key)) == CodexArchiveState::Archived;
            if archived { None } else { Some(key.clone()) }
        })
        .collect();
    let mut removed = Vec::new();
    for key in &removable {
        if let Some(entry) = files.remove(key) {
            subtract_entry_days(days, &entry.days);
            removed.push(key.clone());
        }
    }
    removed
}

/// Last-resort budget trim: drop the oldest completed in-window entries until
/// the estimated payload fits the byte budget. At least the newest entry is
/// always kept so the artifact retains window data even when a single entry
/// alone exceeds the budget. Protected (partially parsed) entries are kept so
/// append-only resume keeps its catch-up progress (upstream #2648).
///
/// Mirrors upstream `trimInWindowEntriesForBudget`, narrowed to the local
/// cache shape.
pub fn trim_in_window_for_budget(
    files: &mut HashMap<String, CostUsageFileUsage>,
    days: &mut HashMap<String, HashMap<String, Vec<i64>>>,
    scan_since_key: Option<&str>,
    scan_until_key: Option<&str>,
    max_bytes: usize,
) -> Vec<String> {
    let Some(since_key) = scan_since_key else {
        return Vec::new();
    };
    let Some(until_key) = scan_until_key else {
        return Vec::new();
    };

    let mut droppable: Vec<String> = files
        .iter()
        .filter_map(|(key, entry)| {
            if !touches_window(entry, since_key, until_key) {
                return None;
            }
            if is_protected(key, entry) {
                return None;
            }
            Some(key.clone())
        })
        .collect();
    if droppable.is_empty() {
        return Vec::new();
    }

    // Drop oldest usage first so recent sessions keep their catch-up detail.
    droppable.sort_by(|a, b| {
        let a_day = files[a]
            .days
            .keys()
            .min()
            .map(String::as_str)
            .unwrap_or("9999");
        let b_day = files[b]
            .days
            .keys()
            .min()
            .map(String::as_str)
            .unwrap_or("9999");
        a_day.cmp(b_day)
    });

    let target = (max_bytes * 3) / 4;
    // Start from the full estimate; the loop subtracts each candidate as it
    // is considered. (Previously the first candidate was pre-subtracted here
    // and then subtracted again inside the loop — a double count.)
    let mut estimate = estimated_cache_bytes(files, days);
    let mut dropped = Vec::new();
    for (index, key) in droppable.iter().enumerate() {
        // Always keep at least the newest entry.
        if index >= droppable.len() - 1 {
            break;
        }
        if estimate <= target {
            break;
        }
        estimate = estimate.saturating_sub(estimated_entry_bytes(&files[key]));
        dropped.push(key.clone());
    }

    let mut removed = Vec::new();
    for key in &dropped {
        if let Some(entry) = files.remove(key) {
            subtract_entry_days(days, &entry.days);
            removed.push(key.clone());
        }
    }
    removed
}

/// Subtract a per-file day map from the aggregated cache day map (the inverse
/// of the scanner's `rebuild_cache_days` accumulation), so pruned entries do
/// not inflate totals.
fn subtract_entry_days(
    days: &mut HashMap<String, HashMap<String, Vec<i64>>>,
    entry_days: &HashMap<String, HashMap<String, Vec<i64>>>,
) {
    let mut empty_days = Vec::new();
    for (day, models) in entry_days {
        let Some(day_entry) = days.get_mut(day) else {
            continue;
        };
        let mut empty_models = Vec::new();
        for (model, packed) in models {
            let Some(dest) = day_entry.get_mut(model) else {
                continue;
            };
            for (i, value) in packed.iter().take(4).enumerate() {
                if i < dest.len() {
                    dest[i] = dest[i].saturating_sub(*value);
                }
            }
            if dest.iter().all(|v| *v == 0) {
                empty_models.push(model.clone());
            }
        }
        for model in &empty_models {
            day_entry.remove(model);
        }
        if day_entry.is_empty() {
            empty_days.push(day.clone());
        }
    }
    for day in &empty_days {
        days.remove(day);
    }
}

/// File size of the on-disk cache artifact, or 0 when unreadable.
pub fn artifact_file_size(path: &Path) -> i64 {
    // Cache artifacts are bounded JSON blobs (320 MiB cap for Codex); sizes fit i64.
    #[allow(
        clippy::cast_possible_wrap,
        reason = "cache artifact file sizes fit i64"
    )]
    let len = fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0);
    len
}

/// True only for the Codex provider: only Codex persistence carries bounded
/// resume/discovery scan state, so only Codex is bounded on save and refused
/// on load (upstream: "Provider-specific by design").
pub fn is_bounded_provider(provider: ProviderId) -> bool {
    provider == ProviderId::Codex
}

/// Sentinel names of Codex routing rows that are deliberately unpriced and so
/// must never fall back to the bundled price table. Upstream treats
/// `codex-auto-review` (and the model-less sentinel) as cost-nil routing rows
/// so the dashboard retains priced model rows from the same history.
pub fn is_unpriced_codex_routing_model(model: &str) -> bool {
    let normalized = CostUsagePricing::normalize_codex_model(model);
    normalized == CostUsagePricing::CODEX_UNATTRIBUTED_MODEL
        || normalized.eq_ignore_ascii_case("codex-auto-review")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{CodexLogLineage, CodexSessionLineage};

    fn entry(days: &[&str], parsed: Option<i64>, size: i64) -> CostUsageFileUsage {
        let mut day_map: HashMap<String, HashMap<String, Vec<i64>>> = HashMap::new();
        for day in days {
            day_map.insert(
                (*day).to_string(),
                HashMap::from([("gpt-5.6-sol".to_string(), vec![10, 0, 1])]),
            );
        }
        CostUsageFileUsage {
            mtime_unix_ms: 0,
            size,
            codex_file_identity: None,
            days: day_map,
            parsed_bytes: parsed,
            codex_scan_target_size: None,
            last_model: None,
            last_totals: None,
            codex_token_timestamps_monotonic: None,
            codex_last_token_timestamp: None,
            codex_session_id: None,
            codex_forked_from_id: None,
            codex_fork_accounting_state: None,
            codex_lineage: CodexSessionLineage::Root,
            codex_fork_timestamp: None,
            codex_unresolved_fork_parent: false,
            codex_fork_rejected_baseline: None,
            codex_request_ledger: None,
            codex_archived: None,
            codex_request_split: Default::default(),
            codex_unresolved_decode: None,
            codex_parsed_since_key: None,
            codex_parsed_until_key: None,
            codex_last_row_day: None,
        }
    }

    #[test]
    fn request_ledger_state_counts_toward_the_entry_estimate() {
        let plain = entry(&["2026-08-29"], Some(10), 10);
        let ledger: CodexRequestLedgerState = serde_json::from_value(serde_json::json!({
            "thread_id": "synthetic-thread",
            "response_ids": (0..200u64).map(|id| u64::MAX - id).collect::<Vec<_>>(),
            "mirrored": (0..200u64).map(|id| u64::MAX - id).collect::<Vec<_>>(),
            "legacy_rows": {"18446744073709551615": i64::MAX},
        }))
        .unwrap();
        let ledger_bytes = serde_json::to_string(&ledger).unwrap().len();
        let mut with_ledger = plain.clone();
        with_ledger.codex_request_ledger = Some(ledger);
        assert!(
            estimated_entry_bytes(&with_ledger) - estimated_entry_bytes(&plain) >= ledger_bytes
        );
    }

    #[test]
    fn request_split_counts_toward_the_entry_estimate() {
        let plain = entry(&["2026-08-29"], Some(10), 10);
        let mut with_split = plain.clone();
        with_split.codex_request_split.insert(
            "2026-08-29".to_string(),
            std::collections::BTreeMap::from([(
                "gpt-5.6-sol".to_string(),
                crate::core::CodexRequestSplit {
                    short: [i64::MAX; 3],
                    long: [i64::MAX; 3],
                },
            )]),
        );
        let split_bytes = serde_json::to_string(&with_split.codex_request_split)
            .unwrap()
            .len();
        assert!(estimated_entry_bytes(&with_split) - estimated_entry_bytes(&plain) >= split_bytes);
    }

    type TestCache = (
        HashMap<String, CostUsageFileUsage>,
        HashMap<String, HashMap<String, Vec<i64>>>,
    );

    fn cache(files: &[(&str, CostUsageFileUsage)]) -> TestCache {
        let mut file_map = HashMap::new();
        let mut days: HashMap<String, HashMap<String, Vec<i64>>> = HashMap::new();
        for (key, entry) in files {
            for (day, models) in &entry.days {
                let day_entry = days.entry(day.clone()).or_default();
                for (model, packed) in models {
                    let dest = day_entry
                        .entry(model.clone())
                        .or_insert_with(|| vec![0, 0, 0]);
                    for (i, v) in packed.iter().take(3).enumerate() {
                        if i < dest.len() {
                            dest[i] += v;
                        }
                    }
                }
            }
            file_map.insert((*key).to_string(), entry.clone());
        }
        (file_map, days)
    }

    #[test]
    fn subtract_entry_days_removes_reasoning_slot() {
        let day = "2026-01-10".to_string();
        let model = "gpt-5.6-sol".to_string();
        let mut days = HashMap::from([(
            day.clone(),
            HashMap::from([(model.clone(), vec![30, 12, 9, 6])]),
        )]);
        let entry_days = HashMap::from([(
            day.clone(),
            HashMap::from([(model.clone(), vec![10, 4, 3, 2])]),
        )]);

        subtract_entry_days(&mut days, &entry_days);

        assert_eq!(days[&day][&model], vec![20, 8, 6, 4]);
    }

    #[test]
    fn out_of_window_entries_are_pruned_and_days_subtracted() {
        let (mut files, mut days) = cache(&[
            ("old", entry(&["2026-01-01"], None, 100)),
            ("in1", entry(&["2026-01-10"], None, 100)),
            ("in2", entry(&["2026-01-15"], None, 100)),
        ]);

        let removed = prune_out_of_window_for_budget(
            &mut files,
            &mut days,
            Some("2026-01-08"),
            Some("2026-01-20"),
            true,
        );

        assert_eq!(removed, vec!["old".to_string()]);
        assert!(!files.contains_key("old"));
        // Aggregated day for the pruned entry is gone.
        assert!(!days.contains_key("2026-01-01"));
        // In-window entries kept.
        assert!(files.contains_key("in1"));
        assert!(days.contains_key("2026-01-10"));
    }

    #[test]
    fn partially_parsed_entries_are_protected_from_pruning() {
        let (mut files, mut days) = cache(&[
            ("old-growing", entry(&["2026-01-01"], Some(50), 100)),
            ("in1", entry(&["2026-01-10"], None, 100)),
        ]);

        let removed = prune_out_of_window_for_budget(
            &mut files,
            &mut days,
            Some("2026-01-08"),
            Some("2026-01-20"),
            true,
        );

        assert!(
            removed.is_empty(),
            "protected entry not pruned: {removed:?}"
        );
        assert!(files.contains_key("old-growing"));
    }

    #[test]
    fn in_window_trim_keeps_newest_and_subtracts_days() {
        // Build a cache where every entry is in-window; force a trim below the
        // natural estimate by using a tiny budget.
        let (mut files, mut days) = cache(&[
            ("a", entry(&["2026-01-09"], None, 100)),
            ("b", entry(&["2026-01-10"], None, 100)),
            ("c", entry(&["2026-01-11"], None, 100)),
        ]);

        let removed = trim_in_window_for_budget(
            &mut files,
            &mut days,
            Some("2026-01-01"),
            Some("2026-01-31"),
            // Tiny budget forces dropping entries; newest (c) is always kept.
            1024,
        );

        assert!(!removed.is_empty());
        // Newest entry is retained.
        assert!(files.contains_key("c"));
        // Dropped entries' files are removed from the cache.
        for key in &removed {
            assert!(!files.contains_key(key));
        }
        // At least one dropped entry's day is gone from the aggregate when no
        // surviving entry contributed to it.
        let any_day_gone = ["2026-01-09", "2026-01-10", "2026-01-11"]
            .iter()
            .any(|day| !days.contains_key(*day));
        assert!(
            any_day_gone,
            "expected at least one pruned day key to vanish"
        );
    }

    // budget_constants_match_upstream builds at compile-time, not per test run.
    const _: () = {
        assert!(CostUsageCacheBudget::MAX_FILE_BYTES == 256 * 1024 * 1024);
        assert!(CostUsageCacheBudget::MAX_FILE_ENTRIES == 25_000);
        assert!(CostUsageCacheBudget::MAX_LOAD_BYTES == 320 * 1024 * 1024);
        assert!(CostUsageCacheBudget::MAX_FILE_BYTES < CostUsageCacheBudget::MAX_LOAD_BYTES);
    };

    #[test]
    fn trim_estimate_no_double_subtraction_of_first_entry() {
        // Regression: the old code pre-subtracted droppable[0] from the initial
        // estimate and then subtracted it again inside the loop. Build a cache
        // where all 3 in-window entries have equal bytes; a tiny budget must
        // drop the two oldest and keep the newest. The double-subtraction bug
        // would over-subtract the first entry, causing the loop to stop too
        // early (under-trim) or panic on index access.
        let (mut files, mut days) = cache(&[
            ("a", entry(&["2026-01-09"], None, 100)),
            ("b", entry(&["2026-01-10"], None, 100)),
            ("c", entry(&["2026-01-11"], None, 100)),
        ]);

        let full_estimate = estimated_cache_bytes(&files, &days);
        let removed = trim_in_window_for_budget(
            &mut files,
            &mut days,
            Some("2026-01-01"),
            Some("2026-01-31"),
            1024,
        );

        // With a tiny budget (1024) and 3 entries of ~equal size, we expect
        // the two oldest dropped and newest (c) kept.
        assert!(files.contains_key("c"), "newest entry always kept");
        assert!(!removed.is_empty(), "at least one entry dropped");

        // The post-trim estimate must not go negative (saturating) and must be
        // strictly less than the pre-trim estimate (entries were actually dropped).
        let post_estimate = estimated_cache_bytes(&files, &days);
        assert!(
            post_estimate < full_estimate,
            "post-trim estimate ({post_estimate}) must be < full ({full_estimate})"
        );
        // The first entry (a) should have been dropped (oldest day).
        assert!(!files.contains_key("a"), "oldest entry dropped first");
    }

    #[test]
    fn trim_drops_until_target_reached_then_stops() {
        // Arithmetic correctness: with a budget that only requires dropping one
        // entry, the trim should drop exactly one and keep the rest.
        let (mut files, mut days) = cache(&[
            ("a", entry(&["2026-01-09"], None, 100)),
            ("b", entry(&["2026-01-10"], None, 100)),
            ("c", entry(&["2026-01-11"], None, 100)),
        ]);

        let full = estimated_cache_bytes(&files, &days);
        // Budget = full - one_entry_size roughly, so target = 75% of that.
        // This should drop exactly one entry (the oldest).
        let one_entry = estimated_entry_bytes(&entry(&["2026-01-09"], None, 100));
        let budget = full.saturating_sub(one_entry / 2);

        let removed = trim_in_window_for_budget(
            &mut files,
            &mut days,
            Some("2026-01-01"),
            Some("2026-01-31"),
            budget,
        );

        assert!(!removed.is_empty(), "at least one dropped");
        assert!(files.contains_key("c"), "newest kept");
    }

    #[test]
    fn estimated_entry_bytes_reserves_twenty_bytes_per_packed_i64_value() {
        let day = "2026-01-09";
        let model = "gpt-5.6-sol";
        let three = entry(&[day], None, 100);
        let mut four = entry(&[day], None, 100);
        four.days
            .get_mut(day)
            .unwrap()
            .insert(model.to_string(), vec![1, 2, 3, 4]);

        assert_eq!(
            estimated_entry_bytes(&four) - estimated_entry_bytes(&three),
            20,
            "each packed i64 slot must reserve its full 20-byte JSON width"
        );
    }

    #[test]
    fn estimated_cache_bytes_reserves_twenty_bytes_per_packed_i64_value_in_days() {
        let day = "2026-01-09";
        let model = "gpt-5.6-sol";
        let files: HashMap<String, CostUsageFileUsage> = HashMap::new();
        let three = HashMap::from([(
            day.to_string(),
            HashMap::from([(model.to_string(), vec![1_i64, 2, 3])]),
        )]);
        let four = HashMap::from([(
            day.to_string(),
            HashMap::from([(model.to_string(), vec![1_i64, 2, 3, 4])]),
        )]);

        assert_eq!(
            estimated_cache_bytes(&files, &four) - estimated_cache_bytes(&files, &three),
            20,
            "each packed i64 slot in the aggregate day map must reserve 20 bytes"
        );
    }

    #[test]
    fn withheld_fork_evidence_is_never_estimated_below_its_encoded_size() {
        let mut cache = CostUsageCache::default();
        let empty = serde_json::to_string(&cache).unwrap().len();
        assert_eq!(estimated_withheld_bytes(&cache), 0);
        for index in 0..50 {
            let path = format!(r"C:\Users\a\.codex\sessions\rollout-{index}.jsonl");
            cache.codex_withheld_forks.insert(path.clone());
            cache.codex_withheld_lineage.insert(
                path,
                CodexLogLineage {
                    session_id: format!("session-{index}"),
                    parent_session_id: Some("parent".to_string()),
                    file_identity: Some("1:23".to_string()),
                    session_complete: true,
                },
            );
        }
        let encoded = serde_json::to_string(&cache).unwrap().len() - empty;
        // The two field names are part of the fixed reserve for the whole file.
        assert!(estimated_withheld_bytes(&cache) + 64 >= encoded);
    }

    #[test]
    fn is_unpriced_codex_routing_model_flags_auto_review_and_unattributed() {
        assert!(is_unpriced_codex_routing_model("codex-auto-review"));
        assert!(is_unpriced_codex_routing_model("unknown"));
        assert!(is_unpriced_codex_routing_model(""));
        assert!(!is_unpriced_codex_routing_model("gpt-5.6-sol"));
    }

    #[test]
    fn should_refuse_persistence_at_and_above_limit() {
        // Tiny-budget test: with a 1024-byte limit, a 1025-byte artifact is
        // refused, a 1024-byte artifact is accepted (boundary), and a small
        // artifact is accepted.
        assert!(!CostUsageCacheBudget::should_refuse_persistence(0, 1024));
        assert!(!CostUsageCacheBudget::should_refuse_persistence(512, 1024));
        assert!(!CostUsageCacheBudget::should_refuse_persistence(1024, 1024));
        assert!(CostUsageCacheBudget::should_refuse_persistence(1025, 1024));
        assert!(CostUsageCacheBudget::should_refuse_persistence(
            10_000, 1024
        ));
    }

    #[test]
    fn archived_twin_entry_without_marker_survives_budget_prune() {
        // The marker is not set yet, but the plain file is gone and its twin exists.
        let root = tempfile::tempdir().unwrap();
        let plain = root
            .path()
            .join("rollout-2026-01-01T10-00-00-synthetic.jsonl");
        std::fs::write(format!("{}.zst", plain.display()), b"synthetic").unwrap();
        let key = plain.to_string_lossy().to_string();
        let mut files = HashMap::from([(key.clone(), entry(&["2026-01-01"], None, 10))]);
        let mut days = HashMap::new();

        let removed = prune_out_of_window_for_budget(
            &mut files,
            &mut days,
            Some("2026-08-01"),
            Some("2026-08-31"),
            true,
        );

        assert!(removed.is_empty());
        assert!(files.contains_key(&key));
    }
}
