//! Codex source-row evidence: request-row retention, prefix validation, and
//! cached-pricing recovery for complete JSONL files.

use super::*;
use std::io::Read;

/// Build source-row evidence from the aggregate records produced by the
/// native Windows parser.  Rows start with the source model as their
/// pricing evidence; recovery may later replace that evidence with a
/// retained cached value or clear it when the match is ambiguous.
pub(crate) fn rows_from_records(records: &[(CodexUsageRecord, i64)]) -> Vec<CodexSourceUsageRow> {
    records
        .iter()
        .map(|(record, offset)| CodexSourceUsageRow {
            day_key: record.day_key.clone(),
            timestamp: record.timestamp,
            model: record.model.clone(),
            input: record.input.max(0),
            cached: record.cached.max(0).min(record.input.max(0)),
            output: record.output.max(0),
            reasoning: record.reasoning.map(|value| value.max(0)),
            source_end_offset: *offset,
            pricing: pricing_evidence(&record.model),
            turn_id: record.turn_id.clone(),
        })
        .collect()
}

/// Pricing evidence implied by a parsed model attribution.
pub(crate) fn pricing_evidence(model: &str) -> CodexSourcePricingEvidence {
    CodexSourcePricingEvidence {
        pricing_model: Some(model.to_string()),
        pricing_mode: Some(pricing_mode_of_model(model).to_string()),
    }
}

/// The pricing mode encoded by a model-name suffix (`-priority` or standard).
pub(crate) fn pricing_mode_of_model(model: &str) -> &'static str {
    if model.ends_with("-priority") {
        "priority"
    } else if CostUsagePricing::codex_ultrafast_base_model(model).is_some() {
        "ultrafast"
    } else {
        "standard"
    }
}

/// The model name that a pricing mode implies for a base model.
pub(crate) fn model_of_pricing_mode(model: &str) -> String {
    match pricing_mode_of_model(model) {
        "priority" => model.strip_suffix("-priority").unwrap_or(model).to_string(),
        _ => model.to_string(),
    }
}

/// Apply the row's stored pricing mode and optional trace evidence.
pub(crate) fn priced_model(
    pricing: &CodexSourcePricingEvidence,
    turn_id: Option<&str>,
    overlay: Option<&CodexPriorityOverlay<'_>>,
) -> Option<String> {
    let model = pricing
        .pricing_model
        .as_deref()
        .filter(|model| !model.is_empty())?;
    let model =
        if pricing.pricing_mode.as_deref() == Some("priority") && !model.ends_with("-priority") {
            format!("{model}-priority")
        } else {
            model.to_string()
        };
    Some(
        overlay
            .and_then(|overlay| overlay.priority_model(turn_id, &model))
            .unwrap_or(model),
    )
}

/// The model one source row prices under: [`priced_model`], except that a
/// Priority row the Fast lane cannot serve (too long for its model, or a
/// model without a Fast lane) prices at its Standard base model. Upstream
/// charges such a row the base cost because no Priority rate applies.
pub(crate) fn row_priced_model(
    row: &CodexSourceUsageRow,
    overlay: Option<&CodexPriorityOverlay<'_>>,
) -> Option<String> {
    let model = priced_model(&row.pricing, row.turn_id.as_deref(), overlay)?;
    if let Some(base) = CostUsagePricing::codex_ultrafast_base_model(&model) {
        return CostUsagePricing::codex_ultrafast_row_model(&base, row.timestamp);
    }
    let input = u64::try_from(row.input.max(0)).unwrap_or(0);
    if pricing_mode_of_model(&model) == "priority"
        && !CostUsagePricing::codex_fast_lane_covers(&model, input)
    {
        return Some(model_of_pricing_mode(&model));
    }
    Some(model)
}

/// Re-read the bounded reporting partition to obtain request-row order.
/// The normal scanner still owns aggregate parsing and its byte budget;
/// this path is used only after a complete file pass has established that
/// source evidence is safe to retain. A cancelled pass yields no rows: its
/// partial parse must not be persisted as evidence.
pub(crate) fn read_source_rows(
    file_path: &Path,
    range: &CostUsageDayRange,
    cancel: Option<&AtomicBool>,
) -> std::io::Result<Vec<CodexSourceUsageRow>> {
    let source_range = CostUsageDayRange {
        since_key: range.scan_since_key.clone(),
        until_key: range.scan_until_key.clone(),
        scan_since_key: range.scan_since_key.clone(),
        scan_until_key: range.scan_until_key.clone(),
    };
    // An archived rollout's readable source is its `.zst` twin; the rows are
    // still evidence for the plain path the caller keys them under.
    let mut parsed = match codex_rollout_source(file_path) {
        Some((source, _))
            if source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zst")) =>
        {
            JsonlScanner::parse_codex_zst(
                &source,
                &source_range,
                CodexParseMode::Standard {
                    start_offset: 0,
                    initial_model: None,
                    initial_totals: None,
                    previous_token_timestamp: None,
                    token_timestamps_monotonic: None,
                    request_ledger: Some(CodexRequestLedgerState::default()),
                },
                cancel,
                None,
                None,
                None,
            )?
        }
        _ => JsonlScanner::parse_codex(
            file_path,
            &source_range,
            CodexParseMode::Standard {
                start_offset: 0,
                initial_model: None,
                initial_totals: None,
                previous_token_timestamp: None,
                token_timestamps_monotonic: None,
                request_ledger: Some(CodexRequestLedgerState::default()),
            },
            cancel,
            None,
            None,
        )?,
    };
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "codex source-row decode cancelled",
        ));
    }
    let metadata = JsonlScanner::read_codex_session_metadata(file_path).unwrap_or_default();
    crate::core::codex_included_pricing::mark_included_records(
        &mut parsed.records,
        metadata.has_creator_account,
    );
    Ok(rows_from_records(&parsed.records))
}

/// Recover cached per-request pricing only when the source row match is
/// unique or every matching cached row carries the same evidence.  Native
/// JSONL proves the request sequence, but it cannot choose between
/// conflicting prices for repeated identical requests.
pub(crate) fn recover_rows(
    cached: &[CodexSourceUsageRow],
    source: &[CodexSourceUsageRow],
    cached_size: i64,
) -> Vec<CodexSourceUsageRow> {
    // Valid cached rows keyed by source offset, plus the pricing consensus
    // for each request shape (`None` once two cached rows disagree).
    let mut candidates: HashMap<i64, &CodexSourceUsageRow> = HashMap::new();
    let mut consensus: HashMap<CodexSourceRowKey, Option<CodexSourcePricingEvidence>> =
        HashMap::new();
    for row in cached {
        if !offset_is_within_cached_prefix(row.source_end_offset, cached_size) {
            continue;
        }
        candidates.insert(row.source_end_offset, row);
        let key = CodexSourceRowKey::from(row);
        match consensus.get_mut(&key) {
            Some(slot @ Some(_)) if slot.as_ref() != Some(&row.pricing) => {
                *slot = None;
            }
            Some(_) => {}
            None => {
                consensus.insert(key, Some(row.pricing.clone()));
            }
        }
    }

    source
        .iter()
        .map(|row| {
            let mut recovered = row.clone();
            recovered.pricing = match candidates.get(&row.source_end_offset) {
                Some(candidate)
                    if offset_is_within_cached_prefix(row.source_end_offset, cached_size)
                        && CodexSourceRowKey::from(*candidate) == CodexSourceRowKey::from(row) =>
                {
                    consensus
                        .get(&CodexSourceRowKey::from(row))
                        .cloned()
                        .flatten()
                        .unwrap_or_default()
                }
                _ => CodexSourcePricingEvidence::default(),
            };
            recovered
        })
        .collect()
}

/// Construct a cache entry for source rows after a complete read. The cache
/// exists only when file identity and the prefix hash can both be computed,
/// so every retained cache carries a usable freshness receipt.
pub(crate) fn row_cache(
    file_path: &Path,
    metadata: &fs::Metadata,
    rows: Vec<CodexSourceUsageRow>,
) -> Option<CodexSourceRowCache> {
    let file_identity = JsonlScanner::codex_file_identity(file_path, metadata)?;
    Some(CodexSourceRowCache {
        file_identity,
        size: i64::try_from(metadata.len()).ok()?,
        mtime_unix_ms: source_mtime_unix_ms(metadata.modified().ok()),
        prefix_hash: source_prefix_hash(file_path, metadata.len())?,
        rows,
        scan_since_key: None,
        scan_until_key: None,
    })
}

impl CodexSourceRowCache {
    pub(crate) fn record_scan_range(&mut self, range: &CostUsageDayRange) {
        self.scan_since_key = Some(range.scan_since_key.clone());
        self.scan_until_key = Some(range.scan_until_key.clone());
    }

    /// Whether these rows were read for exactly `range`. Entries without a
    /// recorded range predate per-entry ranges and never match.
    pub(crate) fn was_read_for(&self, range: &CostUsageDayRange) -> bool {
        self.scan_since_key.as_deref() == Some(range.scan_since_key.as_str())
            && self.scan_until_key.as_deref() == Some(range.scan_until_key.as_str())
    }
}

/// Verify the retained source prefix before using cached request pricing.
/// A same-size rewrite is rejected when its modification time changes;
/// append-only growth is accepted only when the indexed prefix is intact.
pub(crate) fn row_cache_matches(
    file_path: &Path,
    metadata: &fs::Metadata,
    cached: &CodexSourceRowCache,
) -> bool {
    let Ok(size) = i64::try_from(metadata.len()) else {
        return false;
    };
    if size < cached.size
        || cached.size < 0
        || Some(&cached.file_identity)
            != JsonlScanner::codex_file_identity(file_path, metadata).as_ref()
    {
        return false;
    }
    if cached
        .rows
        .iter()
        .any(|row| !offset_is_within_cached_prefix(row.source_end_offset, cached.size))
    {
        return false;
    }
    if cached.prefix_hash
        != source_prefix_hash(file_path, u64::try_from(cached.size.max(0)).unwrap_or(0))
            .unwrap_or(0)
    {
        return false;
    }
    size > cached.size || cached.mtime_unix_ms == source_mtime_unix_ms(metadata.modified().ok())
}

/// Whether the cached prefix needs source-row pricing recovery.
///
/// A normal append keeps the native parser's model attribution. Recovery
/// is reserved for a cached prefix whose pricing evidence no longer agrees
/// with the current source; only that path leaves appended rows
/// intentionally unattributed until their pricing is validated. The caller
/// has verified the prefix bytes, so a cached row the source no longer
/// produces was replaced by a later twin row (upstream #4195) and needs no
/// recovery.
pub(crate) fn row_cache_needs_recovery(
    cached: &CodexSourceRowCache,
    source: &[CodexSourceUsageRow],
) -> bool {
    let cached_rows: HashMap<i64, &CodexSourceUsageRow> = cached
        .rows
        .iter()
        .map(|row| (row.source_end_offset, row))
        .collect();
    source
        .iter()
        .filter(|row| offset_is_within_cached_prefix(row.source_end_offset, cached.size))
        .any(|source_row| {
            cached_rows
                .get(&source_row.source_end_offset)
                .is_none_or(|cached_row| {
                    CodexSourceRowKey::from(*cached_row) != CodexSourceRowKey::from(source_row)
                        || cached_row.pricing != source_row.pricing
                })
        })
}

fn offset_is_within_cached_prefix(offset: i64, cached_size: i64) -> bool {
    offset > 0 && offset <= cached_size
}

fn source_mtime_unix_ms(time: Option<std::time::SystemTime>) -> i64 {
    time.and_then(|value| value.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|value| i64::try_from(value.as_millis()).ok())
        .unwrap_or(0)
}

/// Content hash of a byte prefix. `DefaultHasher` is not guaranteed stable
/// across Rust releases, but the hash is only ever compared against a cache
/// written by the same binary, so an upgrade invalidates the retained rows
/// once and the cache self-heals on the next pass.
fn source_prefix_hash(file_path: &Path, size: u64) -> Option<u64> {
    let file = File::open(file_path).ok()?;
    let mut reader = file.take(size);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut remaining = size;
    while remaining > 0 {
        let read = reader.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        hasher.write(&buffer[..read]);
        remaining = remaining.saturating_sub(read as u64);
    }
    Some(hasher.finish())
}

/// Request-shape key used to detect identical rows and pricing conflicts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CodexSourceRowKey {
    day_key: String,
    timestamp: Option<chrono::DateTime<chrono::Utc>>,
    model: String,
    input: i64,
    cached: i64,
    output: i64,
    reasoning: Option<i64>,
}

impl From<&CodexSourceUsageRow> for CodexSourceRowKey {
    fn from(row: &CodexSourceUsageRow) -> Self {
        Self {
            day_key: row.day_key.clone(),
            timestamp: row.timestamp,
            model: row.model.clone(),
            input: row.input,
            cached: row.cached,
            output: row.output,
            reasoning: row.reasoning,
        }
    }
}

#[cfg(test)]
#[path = "source_rows_tests.rs"]
mod tests;
