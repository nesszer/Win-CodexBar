use super::*;

mod codex_zst;
mod helpers;
pub(crate) mod home_scope;
mod parser;
pub(crate) mod priority;
mod request_ledger;
pub(crate) mod source_rows;

pub(crate) use self::codex_zst::{
    CODEX_ZST_MAX_DECOMPRESSED_BYTES, CodexZstLength, codex_listing_rollout_path,
    codex_rollout_source, codex_zst_decompressed_len, open_codex_rollout,
};
use self::codex_zst::{CodexZstReader, codex_zst_twin_path};
use helpers::{
    BoundedJsonlLine, CODEX_JSONL_MAX_LINE_BYTES, nonempty_json_string, parse_rfc3339_timestamp,
    read_bounded_jsonl_line, read_bounded_jsonl_line_until, session_meta_field,
};
pub(crate) use parser::CodexParseMode;
use parser::CodexParserState;
pub use request_ledger::CodexRequestLedgerState;
use std::io::BufRead;

/// Saved cursor and parser state of an unfinished parent-baseline fork parse.
/// Restoring all of it accounts the remaining bytes exactly as one
/// uninterrupted parse would.
#[derive(Debug, Clone)]
pub(crate) struct CodexForkParseResume {
    pub start_offset: i64,
    pub paginated_continuation: bool,
    /// Effective inherited baseline, after any paginated-continuation raise.
    pub inherited_totals: CodexTotals,
    pub remaining_inherited_totals: Option<CodexTotals>,
    pub fork_timestamp: Option<String>,
    pub last_model: Option<String>,
    pub last_totals: CodexTotals,
    pub last_token_timestamp: Option<String>,
    pub first_token_timestamp: Option<String>,
    pub token_timestamps_monotonic: Option<bool>,
    pub state: CodexForkResumeState,
}

use crate::cost_reporting_period::cost_bucket_zone;
use std::ops::ControlFlow;

/// Persisted Codex cache schema version. Version 0 predates 64-bit totals;
/// version 1 can retain a terminal pause after treating a paginated v2
/// subagent's independent counters as an inherited fork. Version 3 adds
/// persisted paginated-fork accounting state. Version 4 reparses copied-prefix
/// subagents with locally inferred component baselines. Version 5 records a
/// fork's first token timestamp so direct-fork chains resolve through parents
/// with no token snapshot at the descendant's fork time. Version 6 records the
/// Codex turn id on source rows so Priority trace evidence can be matched.
/// Version 7 keys ChatGPT-plan Auto-review requests apart (upstream #4452) so
/// cached day aggregates from older parsers, which priced them as unpriced,
/// are rebuilt. Version 8 rebuilds model pricing corrupted by source-row recovery across
/// different reporting partitions. Version 9 counts owned typed request records
/// after a resumed session's counter reset (upstream #4195), so day totals that
/// older parsers left at zero are rebuilt. Version 10 keeps native Ultrafast
/// trace requests (`service_tier == "ultrafast"`) apart from Standard and
/// Priority turns, so version 9 caches rescan the trace database. Version 11
/// rebuilds paginated segment identities and guardian opening balances.
pub(crate) const CODEX_CACHE_SCHEMA_VERSION: u32 = 11;

/// Whether a persisted Codex cache artifact matches the current schema.
/// A mismatched artifact (e.g. a pre-64-bit cache from an older release) is
/// invalid and must be rebuilt rather than deserialized into wider fields.
pub(crate) fn codex_cache_schema_is_current(schema_version: u32) -> bool {
    schema_version == CODEX_CACHE_SCHEMA_VERSION
}

/// Whether a persisted Codex cache bucketed its days in the zone now in
/// effect. Artifacts written before the zone was stamped are kept.
pub(crate) fn codex_cache_zone_is_current(bucket_time_zone: Option<&str>) -> bool {
    bucket_time_zone.is_none_or(|zone| zone == cost_bucket_zone().identifier())
}

/// Apply the Codex cache schema version and bucket zone policy to a freshly
/// decoded artifact.
///
/// A mismatched artifact is rebuilt. A fresh, current-version cache is
/// returned with the decoded baseline stamp retained so the caller stays
/// authoritative over the artifact it just read. A matching artifact keeps its
/// contents and receives the same stamp.
pub(crate) fn codex_cache_apply_load_policy(
    mut cache: CostUsageCache,
    stamp: CacheStamp,
) -> CostUsageCache {
    if !codex_cache_schema_is_current(cache.codex_cache_schema_version)
        || !codex_cache_zone_is_current(cache.bucket_time_zone.as_deref())
    {
        let mut rebuilt = CostUsageCache {
            codex_cache_schema_version: CODEX_CACHE_SCHEMA_VERSION,
            loaded_stamp: Some(Some(stamp)),
            ..CostUsageCache::default()
        };
        // An archived child can outlive its parent. The archive fast path
        // reuses the child's days without decoding the file, so its baseline
        // alone is insufficient. Retain only settled forks in the same zone.
        if cache.codex_cache_schema_version == 10
            && codex_cache_zone_is_current(cache.bucket_time_zone.as_deref())
        {
            cache.files.retain(|path, entry| {
                !entry.codex_unresolved_fork_parent
                    && entry
                        .codex_fork_accounting_state
                        .as_ref()
                        .is_some_and(|state| {
                            state.inherited_totals.is_some() && state.resume.is_none()
                        })
                    && !codex_rollout_owns_its_counters(Path::new(path))
            });
            if !cache.files.is_empty() {
                cache
                    .codex_fork_rows
                    .retain(|path, _| cache.files.contains_key(path));
                rebuilt.files = cache.files;
                rebuilt.codex_fork_rows = cache.codex_fork_rows;
                rebuilt.scan_since_key = cache.scan_since_key;
                rebuilt.scan_until_key = cache.scan_until_key;
                rebuilt.codex_scan_incomplete = true;
            }
        }
        return rebuilt;
    }
    cache.loaded_stamp = Some(Some(stamp));
    if !codex_pricing_fingerprint_is_current(cache.codex_pricing_fingerprint.as_deref()) {
        codex_drop_stale_pricing_report(&mut cache);
    }
    cache
}

/// A rollout that now reads as not using a parent baseline must be re-read.
/// Unreadable rollouts keep their cached days.
fn codex_rollout_owns_its_counters(path: &Path) -> bool {
    JsonlScanner::read_codex_session_metadata(path).is_ok_and(|metadata| {
        metadata.session_id.is_some() && !metadata.lineage.uses_parent_baseline()
    })
}

/// Stamp the current schema version, bucket zone and pricing fingerprint before
/// a Codex cache is persisted.
pub(crate) fn codex_cache_stamp_schema_version(cache: &mut CostUsageCache) {
    cache.codex_cache_schema_version = CODEX_CACHE_SCHEMA_VERSION;
    cache.bucket_time_zone = Some(cost_bucket_zone().identifier());
    cache.codex_pricing_fingerprint = Some(codex_pricing_fingerprint().to_string());
}

/// Fingerprint of the built-in Codex price data, computed once per process.
static CODEX_PRICING_FINGERPRINT: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(crate::core::CostUsagePricing::codex_builtin_pricing_fingerprint);

/// The current built-in Codex pricing fingerprint.
pub(crate) fn codex_pricing_fingerprint() -> &'static str {
    CODEX_PRICING_FINGERPRINT.as_str()
}

/// Whether a retained dollar report was priced under the current built-in Codex
/// rates. A missing fingerprint (a cache written before the field existed) is stale.
pub(crate) fn codex_pricing_fingerprint_is_current(stored: Option<&str>) -> bool {
    stored == Some(codex_pricing_fingerprint())
}

/// The retained dollar report, or `None` when it was priced under other built-in
/// Codex rates (the status projection's form of the load policy).
pub(crate) fn codex_report_if_priced_currently(
    report: Option<CachedCostReport>,
    stored_fingerprint: Option<&str>,
) -> Option<CachedCostReport> {
    report.filter(|_| codex_pricing_fingerprint_is_current(stored_fingerprint))
}

/// Drop the retained dollar report after a built-in pricing change. Token days
/// are kept and re-priced at read time. A dropped report marks the window
/// incomplete, so the next pass re-establishes coverage instead of presenting
/// the rebuilt totals as a complete validated history.
pub(crate) fn codex_drop_stale_pricing_report(cache: &mut CostUsageCache) {
    if cache.previous_report.take().is_some() {
        cache.codex_scan_incomplete = true;
    }
}

#[cfg(test)]
use helpers::{
    CodexFastPayload, CodexFastTotals, bare_usage_totals, codex_totals_from_fast,
    fast_totals_from_payload, is_candidate_codex_line, parse_codex_timestamp, read_token_totals,
};

// Guardian reviews carry the conversation parent even when their usage
// counter starts locally. Do not reinterpret arbitrary parent_thread_id rows.
fn paginated_guardian(payload: &Value) -> bool {
    payload["history_mode"] == "paginated"
        && payload["thread_source"] == "guardian_review"
        && payload["multi_agent_version"] == "disabled"
        && matches!(
            payload["source"]["subagent"]["other"].as_str(),
            Some("guardian" | "guardian_review")
        )
        && payload["parent_thread_id"].is_string()
        && payload["session_id"] == payload["parent_thread_id"]
        && payload["id"].is_string()
        && payload["id"] != payload["session_id"]
        && payload.get("forked_from_id").is_none()
}

// A paginated thread can span several physical logs. Only the unsuffixed
// rollout owns the thread ID for parent lookup. Keep the original metadata
// intact for the request ledger, which matches typed records by thread ID.
fn paginated_segment<'a>(path: &'a Path, payload: &Value) -> Option<&'a str> {
    if payload["history_mode"] != "paginated" || payload["thread_source"] != "user" {
        return None;
    }
    let thread = payload["id"].as_str()?;
    let name = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
    let (prefix, segment) = name.strip_prefix("rollout-")?.rsplit_once('_')?;
    if !prefix.strip_suffix(thread)?.ends_with('-') || payload["session_id"] != thread {
        return None;
    }
    uuid::Uuid::parse_str(thread).ok()?;
    uuid::Uuid::parse_str(segment).ok()?;
    (segment != thread).then_some(segment)
}

impl JsonlScanner {
    /// Get default Codex sessions root directory
    pub fn default_codex_sessions_root() -> Option<PathBuf> {
        // Check CODEX_HOME environment variable
        if let Ok(home) = std::env::var("CODEX_HOME") {
            let home = home.trim();
            if !home.is_empty() {
                return Some(PathBuf::from(home).join("sessions"));
            }
        }

        // Default to ~/.codex/sessions
        dirs::home_dir().map(|h| h.join(".codex").join("sessions"))
    }

    /// Get default Claude projects roots
    pub fn default_claude_projects_roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();

        // Check CLAUDE_CONFIG_DIR
        if let Ok(config_dir) = std::env::var("CLAUDE_CONFIG_DIR") {
            let path = PathBuf::from(config_dir.trim()).join("projects");
            if path.exists() {
                roots.push(path);
            }
        }

        // Default locations
        if let Some(home) = dirs::home_dir() {
            let default_path = home.join(".claude").join("projects");
            if default_path.exists() && !roots.contains(&default_path) {
                roots.push(default_path);
            }
        }

        roots
    }

    /// List Codex session files in the given date range
    pub fn list_codex_session_files(
        root: &Path,
        scan_since_key: &str,
        scan_until_key: &str,
    ) -> Vec<PathBuf> {
        let mut files = Vec::new();

        let Some(mut date) = CostUsageDayRange::parse_day_key(scan_since_key) else {
            return files;
        };
        let Some(until_date) = CostUsageDayRange::parse_day_key(scan_until_key) else {
            return files;
        };

        while date <= until_date {
            let year = format!("{:04}", date.year());
            let month = format!("{:02}", date.month());
            let day = format!("{:02}", date.day());

            let day_dir = root.join(&year).join(&month).join(&day);

            if let Ok(entries) = fs::read_dir(&day_dir) {
                for entry in entries.flatten() {
                    if let Some(path) = codex_listing_rollout_path(&entry.path()) {
                        files.push(path);
                    }
                }
            }

            date += chrono::Duration::days(1);
        }

        files
    }

    /// Session files kept directly in `dir` rather than in a `YYYY/MM/DD`
    /// partition (upstream `listCodexSessionFilesFlat`): Codex's flat
    /// `archived_sessions` folder and legacy rollouts in a sessions root.
    /// A file whose name carries a date outside the scan keys is skipped; a
    /// name without a date is kept, so its events decide. Hidden files and
    /// directories are ignored.
    pub(crate) fn list_codex_flat_session_files(
        dir: &Path,
        scan_since_key: &str,
        scan_until_key: &str,
    ) -> std::io::Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(dir)?.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let path = entry.path();
            let Some(rollout) = codex_listing_rollout_path(&path) else {
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with('.')
                && Self::codex_flat_name_in_range(&name, scan_since_key, scan_until_key)
            {
                files.push(rollout);
            }
        }
        Ok(files)
    }

    /// Rollouts nested below `root` in legacy folders (upstream
    /// `listCodexLegacySessionFilesRecursive`). Files directly in `root` are
    /// left to the flat listing, so each is listed once. A direct child named
    /// as a year is a date partition and is left to the dated walk. Hidden names and
    /// directory links are not traversed; a link to a transcript file is read.
    /// A name dated outside the scan keys is skipped, as for flat files. An
    /// unreadable directory is skipped, so it contributes nothing.
    pub(crate) fn list_codex_legacy_session_files_recursive(
        root: &Path,
        scan_since_key: &str,
        scan_until_key: &str,
    ) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                let is_link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
                match fs::metadata(&path) {
                    Ok(metadata) if metadata.is_dir() => {
                        let year_partition = dir == root
                            && name.len() == 4
                            && name.bytes().all(|byte| byte.is_ascii_digit());
                        if !is_link && !year_partition {
                            pending.push(path);
                        }
                    }
                    Ok(metadata) if metadata.is_file() && dir != root => {
                        if let Some(rollout) = codex_listing_rollout_path(&path)
                            && Self::codex_flat_name_in_range(&name, scan_since_key, scan_until_key)
                        {
                            files.push(rollout);
                        }
                    }
                    _ => {}
                }
            }
        }
        files
    }

    /// Whether a flat session file name stays in the scan keys: true when the
    /// name carries no date.
    pub(crate) fn codex_flat_name_in_range(
        name: &str,
        scan_since_key: &str,
        scan_until_key: &str,
    ) -> bool {
        Self::codex_filename_day_key(name)
            .is_none_or(|day| CostUsageDayRange::is_in_range(day, scan_since_key, scan_until_key))
    }

    /// The first `YYYY-MM-DD` run in a session file name (upstream
    /// `dayKeyFromFilename`), e.g. `2025-10-03` in
    /// `rollout-2025-10-03T10-00-00-<uuid>.jsonl`.
    pub(crate) fn codex_filename_day_key(name: &str) -> Option<&str> {
        let bytes = name.as_bytes();
        (0..bytes.len().saturating_sub(9)).find_map(|start| {
            let shaped = bytes[start..start + 10]
                .iter()
                .enumerate()
                .all(|(offset, byte)| match offset {
                    4 | 7 => *byte == b'-',
                    _ => byte.is_ascii_digit(),
                });
            shaped.then(|| name.get(start..start + 10)).flatten()
        })
    }

    /// Read only a bounded prefix until the first authoritative `session_meta`
    /// row is found. Fork decisions must not require parsing the child usage
    /// stream before a safe parent baseline is selected. An archived rollout
    /// whose plain file is gone is read through its `.zst` twin.
    pub(crate) fn read_codex_session_metadata(
        file_path: &Path,
    ) -> std::io::Result<CodexSessionMetadata> {
        Self::read_codex_metadata(file_path, Some(file_path))
    }

    /// Typed records name the original thread, even in a suffixed segment.
    pub(crate) fn read_codex_request_thread_id(
        file_path: &Path,
    ) -> std::io::Result<Option<String>> {
        Ok(Self::read_codex_metadata(file_path, None)?.session_id)
    }

    fn read_codex_metadata(
        file_path: &Path,
        lineage_path: Option<&Path>,
    ) -> std::io::Result<CodexSessionMetadata> {
        match File::open(file_path) {
            Ok(file) => {
                Self::read_codex_session_metadata_prefix(&mut BufReader::new(file), lineage_path)
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && file_path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl")) =>
            {
                let mut reader =
                    CodexZstReader::open(&codex_zst_twin_path(file_path)).map_err(|_| error)?;
                Self::read_codex_session_metadata_prefix(&mut reader, lineage_path)
            }
            Err(error) => Err(error),
        }
    }

    fn read_codex_session_metadata_prefix<R: BufRead>(
        reader: &mut R,
        lineage_path: Option<&Path>,
    ) -> std::io::Result<CodexSessionMetadata> {
        let mut bytes_examined = 0_usize;

        while bytes_examined < CODEX_JSONL_MAX_LINE_BYTES {
            let Some(line) = read_bounded_jsonl_line(reader, CODEX_JSONL_MAX_LINE_BYTES)? else {
                break;
            };
            let (line_bytes, consumed) = match line {
                BoundedJsonlLine::Retained {
                    bytes, consumed, ..
                } => (bytes, consumed),
                BoundedJsonlLine::Discarded { consumed, .. } => {
                    bytes_examined = bytes_examined.saturating_add(consumed);
                    continue;
                }
            };
            bytes_examined = bytes_examined.saturating_add(consumed);
            if line_bytes.is_empty() {
                continue;
            }
            let Ok(line) = std::str::from_utf8(&line_bytes) else {
                continue;
            };
            let line = line.strip_suffix('\r').unwrap_or(line);
            let Ok(obj) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if obj.get("type").and_then(Value::as_str) != Some("session_meta") {
                continue;
            }

            let payload = obj.get("payload").filter(|value| value.is_object());
            // Desktop v2 subagents fetch inherited context through pagination,
            // but their token counters start at zero. `forked_from_id` describes
            // conversation ancestry, not an inherited billing baseline. Keep
            // legacy/unknown fork formats conservative by requiring all markers.
            let guardian = payload.is_some_and(paginated_guardian);
            let v2_subagent = payload.is_some_and(|value| {
                value.get("history_mode").and_then(Value::as_str) == Some("paginated")
                    && value.get("multi_agent_version").and_then(Value::as_str) == Some("v2")
                    && (value.get("thread_source").and_then(Value::as_str) == Some("subagent")
                        || value
                            .pointer("/source/subagent/thread_spawn")
                            .is_some_and(Value::is_object))
            });
            let is_subagent = payload.is_some_and(|value| {
                value.get("thread_source").and_then(Value::as_str) == Some("subagent")
                    || value
                        .pointer("/source/subagent/thread_spawn")
                        .is_some_and(Value::is_object)
            });
            let history_base_thread_id = payload
                .and_then(|value| value.get("history_base"))
                .filter(|value| value.is_object())
                .and_then(|value| session_meta_field(value, None, &["thread_id", "threadId"]));
            let independent_subagent = guardian || v2_subagent;
            let forked_from_id = (!independent_subagent)
                .then(|| {
                    session_meta_field(
                        &obj,
                        payload,
                        &[
                            "forked_from_id",
                            "forkedFromId",
                            "parent_session_id",
                            "parentSessionId",
                            "parent_thread_id",
                            "parentThreadId",
                        ],
                    )
                })
                .flatten();
            return Ok(CodexSessionMetadata {
                session_id: payload
                    .and_then(|value| paginated_segment(lineage_path?, value))
                    .map(str::to_owned)
                    .or_else(|| {
                        session_meta_field(&obj, payload, &["id", "session_id", "sessionId"])
                    }),
                lineage: if independent_subagent {
                    CodexSessionLineage::Independent
                } else if forked_from_id.is_some() {
                    CodexSessionLineage::Child
                } else {
                    CodexSessionLineage::Root
                },
                forked_from_id,
                fork_timestamp: nonempty_json_string(obj.get("timestamp")).or_else(|| {
                    payload.and_then(|value| nonempty_json_string(value.get("timestamp")))
                }),
                history_base_thread_id,
                is_subagent,
                subagent_history_start_ordinal: payload
                    .and_then(|value| value.get("subagent_history_start_ordinal"))
                    .and_then(Value::as_i64),
                has_creator_account: payload
                    .and_then(|value| value.get("creator_account_id"))
                    .and_then(Value::as_str)
                    .is_some_and(|creator| !creator.trim().is_empty()),
            });
        }

        Ok(CodexSessionMetadata::default())
    }

    /// Return the platform file identity used by the cost-cache freshness
    /// receipt. This is metadata-only; it never reads token history bytes.
    #[cfg(windows)]
    pub(crate) fn codex_file_identity(
        file_path: &Path,
        _metadata: &fs::Metadata,
    ) -> Option<String> {
        use std::os::windows::io::AsRawHandle;

        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };

        let file = File::open(file_path).ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `file` is an open file handle and `info` is valid for writes
        // for the duration of the call.
        let ok = unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) };
        if ok.is_err() {
            return None;
        }
        let file_index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
        Some(format!("{}:{file_index}", info.dwVolumeSerialNumber))
    }

    #[cfg(unix)]
    pub(crate) fn codex_file_identity(
        _file_path: &Path,
        metadata: &fs::Metadata,
    ) -> Option<String> {
        use std::os::unix::fs::MetadataExt;

        Some(format!("{}:{}", metadata.dev(), metadata.ino()))
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn codex_file_identity(
        _file_path: &Path,
        metadata: &fs::Metadata,
    ) -> Option<String> {
        Some(format!("{:?}:{}", metadata.modified().ok(), metadata.len()))
    }

    /// Order two RFC3339 timestamps by parsed instant. `None` when either is
    /// malformed, so fork-baseline reconciliation fails closed.
    pub(crate) fn codex_timestamp_cmp(earlier: &str, later: &str) -> Option<std::cmp::Ordering> {
        Some(parse_rfc3339_timestamp(earlier)?.cmp(&parse_rfc3339_timestamp(later)?))
    }

    /// Parse a Codex JSONL file
    pub fn parse_codex_file(
        file_path: &Path,
        range: &CostUsageDayRange,
        start_offset: i64,
        initial_model: Option<String>,
        initial_totals: Option<CodexTotals>,
    ) -> std::io::Result<CodexParseResult> {
        Self::parse_codex(
            file_path,
            range,
            CodexParseMode::Standard {
                start_offset,
                initial_model,
                initial_totals,
                previous_token_timestamp: None,
                token_timestamps_monotonic: None,
                request_ledger: Some(CodexRequestLedgerState::default()),
            },
            None,
            None,
            None,
        )
    }

    /// Parse a Codex file in `mode`. `scan_target_size` freezes the end of the
    /// pass below the physical EOF so an active rollout cannot make a bounded
    /// catch-up pass chase its own growth. `max_bytes_to_read` caps the bytes
    /// newly consumed; the reader may finish the current line before yielding.
    pub(crate) fn parse_codex(
        file_path: &Path,
        range: &CostUsageDayRange,
        mode: CodexParseMode,
        cancel: Option<&AtomicBool>,
        scan_target_size: Option<i64>,
        max_bytes_to_read: Option<i64>,
    ) -> std::io::Result<CodexParseResult> {
        Self::parse_codex_bounded(
            file_path,
            range,
            mode,
            cancel,
            scan_target_size,
            max_bytes_to_read,
            None,
        )
    }

    /// [`Self::parse_codex`] that also stops, incomplete, as soon as more than
    /// `max_records` records are held, so a caller that refuses oversized
    /// results never buffers the whole file first.
    pub(crate) fn parse_codex_bounded(
        file_path: &Path,
        range: &CostUsageDayRange,
        mode: CodexParseMode,
        cancel: Option<&AtomicBool>,
        scan_target_size: Option<i64>,
        max_bytes_to_read: Option<i64>,
        max_records: Option<usize>,
    ) -> std::io::Result<CodexParseResult> {
        let file = File::open(file_path)?;
        // Session JSONL files are bounded by the cache budget; sizes fit i64.
        #[allow(
            clippy::cast_possible_wrap,
            reason = "session JSONL file sizes fit i64"
        )]
        let file_size = file.metadata()?.len() as i64;

        let safe_start_offset = mode.start_offset().clamp(0, file_size);
        let requested_target_size = scan_target_size
            .unwrap_or(file_size)
            .max(safe_start_offset)
            .min(file_size);

        let mut reader = BufReader::new(file);
        if safe_start_offset > 0 {
            reader.seek(SeekFrom::Start(safe_start_offset as u64))?;
        }

        Self::parse_codex_reader(
            &mut reader,
            range,
            mode,
            cancel,
            safe_start_offset,
            Some(requested_target_size),
            max_bytes_to_read,
            max_records,
        )
    }

    /// Parse an archived `X.jsonl.zst` rollout through its `.zst` twin. The
    /// decoded stream has no seekable size, so the pass runs to EOF — or the
    /// decompressed-byte cap and `max_bytes_to_read` — with no resume cursor:
    /// callers only reach this when no usable cache entry exists. The caller
    /// keys the result by the plain rollout path. `decompressed_limit` is the
    /// cap in bytes; `None` uses the production limit.
    pub(crate) fn parse_codex_zst(
        zst_path: &Path,
        range: &CostUsageDayRange,
        mode: CodexParseMode,
        cancel: Option<&AtomicBool>,
        max_bytes_to_read: Option<i64>,
        max_records: Option<usize>,
        decompressed_limit: Option<u64>,
    ) -> std::io::Result<CodexParseResult> {
        let mut reader = CodexZstReader::open_with_limit(
            zst_path,
            decompressed_limit.unwrap_or(CODEX_ZST_MAX_DECOMPRESSED_BYTES),
        )?;
        let mut result = Self::parse_codex_reader(
            &mut reader,
            range,
            mode,
            cancel,
            0,
            None,
            max_bytes_to_read,
            max_records,
        )?;
        if reader.truncated() {
            let name = zst_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("rollout");
            tracing::warn!(
                "Codex rollout archive {name} exceeds the decompressed size limit; treating it as truncated"
            );
            result.is_complete = false;
        }
        Ok(result)
    }

    /// Parse Codex JSONL lines from `reader`, positioned at `start_offset` of
    /// the rollout's logical byte stream. `target_size` freezes the pass's
    /// end below the stream's real end; `None` reads to EOF and treats EOF as
    /// the complete pass — the shape an archived `.jsonl.zst` stream has,
    /// since its decompressed size is unknown until it is read.
    #[allow(
        clippy::too_many_arguments,
        reason = "the parse loop carries the same bounded-scan state as the file entry points"
    )]
    fn parse_codex_reader<R: BufRead>(
        reader: &mut R,
        range: &CostUsageDayRange,
        mode: CodexParseMode,
        cancel: Option<&AtomicBool>,
        start_offset: i64,
        target_size: Option<i64>,
        max_bytes_to_read: Option<i64>,
        max_records: Option<usize>,
    ) -> std::io::Result<CodexParseResult> {
        let mut parser = CodexParserState::from_mode(mode);
        let mut parsed_bytes = start_offset;
        let mut committed_bytes = start_offset;
        let mut cancelled = false;
        let mut budget_exhausted = false;
        let mut incomplete_tail = false;
        let mut reached_eof = false;

        loop {
            if max_bytes_to_read.is_some_and(|limit| {
                parsed_bytes.saturating_sub(start_offset) >= limit.max(0)
                    && target_size.is_none_or(|target| parsed_bytes < target)
            }) {
                budget_exhausted = true;
                break;
            }
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                cancelled = true;
                break;
            }
            let max_total_bytes = match target_size {
                Some(target) => {
                    let remaining_to_target = target.saturating_sub(parsed_bytes);
                    if remaining_to_target == 0 {
                        break;
                    }
                    usize::try_from(remaining_to_target).ok()
                }
                None => None,
            };
            let Some(line) =
                read_bounded_jsonl_line_until(reader, CODEX_JSONL_MAX_LINE_BYTES, max_total_bytes)?
            else {
                reached_eof = true;
                break;
            };
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                cancelled = true;
                break;
            }
            let (line_bytes, consumed, terminated_by_newline) = match line {
                BoundedJsonlLine::Retained {
                    bytes,
                    consumed,
                    terminated_by_newline,
                } => (Some(bytes), consumed, terminated_by_newline),
                BoundedJsonlLine::Discarded {
                    consumed,
                    terminated_by_newline,
                } => (None, consumed, terminated_by_newline),
            };
            let consumed_i64 = i64::try_from(consumed).unwrap_or(i64::MAX);
            parsed_bytes = parsed_bytes.saturating_add(consumed_i64);
            let Some(line_bytes) = line_bytes else {
                if terminated_by_newline {
                    committed_bytes = parsed_bytes;
                } else {
                    incomplete_tail = true;
                    parsed_bytes = committed_bytes;
                    break;
                }
                continue;
            };
            if line_bytes.is_empty() {
                committed_bytes = parsed_bytes;
                continue;
            }
            let Ok(line) = std::str::from_utf8(&line_bytes) else {
                if terminated_by_newline {
                    committed_bytes = parsed_bytes;
                    continue;
                }
                incomplete_tail = true;
                parsed_bytes = committed_bytes;
                break;
            };
            let line = line.strip_suffix('\r').unwrap_or(line);
            if !terminated_by_newline && serde_json::from_str::<Value>(line).is_err() {
                incomplete_tail = true;
                parsed_bytes = committed_bytes;
                break;
            }
            parser.process_line_with_source_offset(line, range, parsed_bytes);
            committed_bytes = parsed_bytes;
            if max_records.is_some_and(|limit| parser.records.len() > limit) {
                budget_exhausted = true;
                break;
            }
        }

        let effective_target_size = target_size.map(|target| {
            if incomplete_tail && !cancelled && !budget_exhausted {
                committed_bytes
            } else {
                target
            }
        });
        let is_complete = !cancelled
            && !budget_exhausted
            && match effective_target_size {
                Some(target) => parsed_bytes >= target,
                None => reached_eof,
            };
        let bytes_read = parsed_bytes.saturating_sub(start_offset).max(0);
        let fork_baseline_locally_resolved = parser.fork_baseline_locally_resolved();
        let fork_resume_state = if is_complete {
            None
        } else {
            parser.fork_resume_state()
        };
        let request_ledger = parser.finish_request_ledger();
        Ok(CodexParseResult {
            records: parser.records,
            full_request_inputs: parser.full_request_inputs,
            retracted_records: parser.retracted,
            parsed_bytes,
            scan_target_size: match target_size {
                Some(target) if !is_complete => target,
                Some(_) => effective_target_size.unwrap_or(parsed_bytes),
                None => parsed_bytes,
            },
            last_model: parser.current_model,
            last_totals: parser.previous_totals,
            token_timestamps_monotonic: parser.token_timestamps_monotonic,
            last_token_timestamp: parser.previous_token_timestamp,
            first_token_timestamp: parser.first_token_timestamp,
            token_timestamp_comparisons: parser.token_timestamp_comparisons,
            bytes_read,
            is_complete,
            fork_baseline_ambiguous: parser.fork_baseline_ambiguous,
            fork_baseline: parser.fork_baseline,
            remaining_inherited_totals: parser.remaining_inherited_totals,
            fork_baseline_locally_resolved,
            fork_resume_state,
            request_ledger,
        })
    }

    /// F2 (upstream 0.48.0 #2648): whether a cached resume offset sits on a real
    /// line boundary. A partial trailing-line write leaves the cached offset
    /// mid-line; resuming there re-parses from mid-line and corrupts the first
    /// resumed record. Returns  when the byte just before  is
    /// not a newline (or the probe fails), signalling the caller to fall back
    /// to a full re-parse from zero.
    pub fn is_line_boundary_offset(file_path: &Path, offset: i64) -> bool {
        use std::io::{Read, Seek};
        if offset <= 0 {
            return true;
        }
        // Session JSONL file sizes fit i64; metadata feeds only boundary probes.
        #[allow(
            clippy::cast_possible_wrap,
            reason = "session JSONL file sizes fit i64"
        )]
        let file_size_i64 = fs::metadata(file_path).map(|m| m.len() as i64);
        let Ok(file_size) = file_size_i64 else {
            return false;
        };
        if offset >= file_size {
            return true;
        }
        let Ok(mut probe) = File::open(file_path) else {
            return false;
        };
        if probe.seek(SeekFrom::Start((offset - 1) as u64)).is_err() {
            return false;
        }
        let mut prev_byte = [0u8; 1];
        probe.read_exact(&mut prev_byte).is_ok() && prev_byte[0] == b'\n'
    }
}

/// Live archive state of a cached Codex rollout path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexArchiveState {
    /// The plain `X.jsonl` is gone and its `X.jsonl.zst` twin is a regular file.
    Archived,
    /// Not an archived rollout: the plain file is present, the path is not a
    /// rollout, or both the plain file and a regular-file twin are confirmed
    /// absent.
    NotArchived,
    /// A metadata call failed with something other than `NotFound`, so the
    /// state cannot be told. Callers must not clear markers, invalidate days or
    /// allow a budget prune on it.
    Unknown,
}

/// One observation of a cached Codex rollout path: its plain file, then (only
/// when that is confirmed missing) its `.zst` twin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexRolloutPresence {
    /// The plain file is present.
    Plain,
    /// The plain `X.jsonl` is gone and its `X.jsonl.zst` twin is a regular file.
    Archived,
    /// The plain file and a regular-file twin are both confirmed absent.
    Absent,
    /// A metadata call failed with something other than `NotFound`.
    Unknown,
}

impl CodexRolloutPresence {
    pub(crate) fn archive_state(self) -> CodexArchiveState {
        match self {
            Self::Archived => CodexArchiveState::Archived,
            Self::Unknown => CodexArchiveState::Unknown,
            Self::Plain | Self::Absent => CodexArchiveState::NotArchived,
        }
    }
}

/// Presence of a cached Codex path from one look at the plain file. Only a
/// `*.jsonl` rollout has a `.zst` twin. Presence alone never decodes the
/// twin; the bytes are read only when no usable cache entry exists.
pub(crate) fn codex_rollout_presence(path: &Path) -> CodexRolloutPresence {
    let is_rollout = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"));
    classify_codex_rollout(fs::metadata(path).map(|_| ()), || {
        if !is_rollout {
            return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        }
        let mut twin = path.as_os_str().to_os_string();
        twin.push(".zst");
        fs::metadata(PathBuf::from(twin)).map(|metadata| metadata.is_file())
    })
}

/// Whether a Codex rollout was archived by compressing it to `X.jsonl.zst`.
pub(crate) fn codex_archive_state(path: &Path) -> CodexArchiveState {
    let is_rollout = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"));
    if !is_rollout {
        return CodexArchiveState::NotArchived;
    }
    codex_rollout_presence(path).archive_state()
}

/// Presence from the plain file's metadata and, once that file is confirmed
/// missing, its `.zst` twin's (`Ok(is_file)`). Only `NotFound` confirms that a
/// file is absent.
pub(crate) fn classify_codex_rollout(
    plain: std::io::Result<()>,
    twin_is_file: impl FnOnce() -> std::io::Result<bool>,
) -> CodexRolloutPresence {
    match plain {
        Ok(()) => return CodexRolloutPresence::Plain,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return CodexRolloutPresence::Unknown,
    }
    match twin_is_file() {
        Ok(true) => CodexRolloutPresence::Archived,
        Ok(false) => CodexRolloutPresence::Absent,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => CodexRolloutPresence::Absent,
        Err(_) => CodexRolloutPresence::Unknown,
    }
}

/// Read complete JSONL lines of `path`, at most `max_bytes`, and hand each
/// token-count row (the whole object and its payload) to `visit` until it
/// breaks with a result. The end of the file, a read error, a line cut short by
/// the allowance, or the allowance itself gives `None`. A final line without a
/// newline is handed over only when it is complete JSON, as the parser bills
/// it. Also returns the bytes read.
fn scan_codex_token_rows(
    path: &Path,
    max_bytes: Option<i64>,
    cancel: Option<&AtomicBool>,
    visit: impl FnMut(&Value, &Value) -> ControlFlow<Option<CodexTotals>>,
) -> (Option<CodexTotals>, i64) {
    match File::open(path) {
        Ok(file) => {
            scan_codex_token_rows_with(&mut BufReader::new(file), max_bytes, true, cancel, visit)
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl")) =>
        {
            match CodexZstReader::open(&codex_zst_twin_path(path)) {
                // A capped archive reports EOF at its cap, so its EOF is not final.
                Ok(mut reader) => {
                    scan_codex_token_rows_with(&mut reader, max_bytes, false, cancel, visit)
                }
                Err(_) => (None, 0),
            }
        }
        Err(_) => (None, 0),
    }
}

fn scan_codex_token_rows_with<R: BufRead>(
    reader: &mut R,
    max_bytes: Option<i64>,
    eof_is_final: bool,
    cancel: Option<&AtomicBool>,
    mut visit: impl FnMut(&Value, &Value) -> ControlFlow<Option<CodexTotals>>,
) -> (Option<CodexTotals>, i64) {
    let mut consumed_total = 0_i64;
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return (None, consumed_total);
        }
        let remaining = match max_bytes {
            Some(limit) if consumed_total >= limit => return (None, consumed_total),
            Some(limit) => usize::try_from(limit - consumed_total).ok(),
            None => None,
        };
        let line =
            match read_bounded_jsonl_line_until(reader, CODEX_JSONL_MAX_LINE_BYTES, remaining) {
                Ok(Some(line)) => line,
                Ok(None) | Err(_) => return (None, consumed_total),
            };
        let (bytes, consumed, terminated) = match line {
            BoundedJsonlLine::Retained {
                bytes,
                consumed,
                terminated_by_newline,
            } => (Some(bytes), consumed, terminated_by_newline),
            BoundedJsonlLine::Discarded {
                consumed,
                terminated_by_newline,
            } => (None, consumed, terminated_by_newline),
        };
        consumed_total = consumed_total.saturating_add(i64::try_from(consumed).unwrap_or(i64::MAX));
        if !terminated {
            // The file ends here unless the allowance cut the line. The line is
            // cut only when the allowance is spent and bytes are still unread.
            // A reader whose EOF may be its own cap (archives) keeps treating a
            // line at the allowance as cut.
            let cut_by_allowance = match max_bytes {
                Some(limit) if consumed_total >= limit => {
                    !eof_is_final
                        || match reader.fill_buf() {
                            Ok(rest) => !rest.is_empty(),
                            Err(_) => true,
                        }
                }
                _ => false,
            };
            let last = bytes
                .filter(|_| !cut_by_allowance)
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let result = last.and_then(|obj| {
                let payload = helpers::token_count_payload(&obj)?;
                match visit(&obj, payload) {
                    ControlFlow::Break(result) => result,
                    ControlFlow::Continue(()) => None,
                }
            });
            return (result, consumed_total);
        }
        let Some(Ok(obj)) = bytes.map(|bytes| serde_json::from_slice::<Value>(&bytes)) else {
            continue;
        };
        let Some(payload) = helpers::token_count_payload(&obj) else {
            continue;
        };
        if let ControlFlow::Break(result) = visit(&obj, payload) {
            return (result, consumed_total);
        }
    }
}

/// Cumulative counters of a fork's last counted token row at or before its fork
/// time: the counters it inherited from its parent. The counters are `None` when
/// no such row exists, a row in that prefix has no `total_token_usage` or no
/// comparable timestamp, or the prefix does not end within `max_bytes`. A row
/// cut short by that allowance is never evidence. Rows without counters (such as
/// rate-limit updates with `info: null`) are skipped, as the parser skips them. Reading stops at the first counted row after the
/// fork. Also returns the bytes read, which the caller charges to its budget.
pub(crate) fn codex_fork_inherited_totals(
    path: &Path,
    fork_timestamp: &str,
    max_bytes: Option<i64>,
    cancel: Option<&AtomicBool>,
) -> (Option<CodexTotals>, i64) {
    let mut inherited = None;
    scan_codex_token_rows(path, max_bytes, cancel, |obj, payload| {
        let info = payload.get("info");
        let total = info.and_then(|info| info.get("total_token_usage"));
        let direct = helpers::read_token_totals(payload);
        let counted = total.is_some()
            || info.and_then(|info| info.get("last_token_usage")).is_some()
            || direct.input != 0
            || direct.cached != 0
            || direct.output != 0;
        if !counted {
            return ControlFlow::Continue(());
        }
        let after_fork = obj
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|timestamp| JsonlScanner::codex_timestamp_cmp(timestamp, fork_timestamp))
            .map(std::cmp::Ordering::is_gt);
        match (after_fork, total) {
            (Some(true), _) => ControlFlow::Break(inherited.take()),
            (Some(false), Some(total)) => {
                inherited = Some(helpers::read_token_totals(total));
                ControlFlow::Continue(())
            }
            _ => ControlFlow::Break(None),
        }
    })
}

/// Whether a fork's copied history holds more than `baseline`, the counters its
/// recorded parent had at the fork. Such a history came from another session
/// (a guardian review forks an earlier review but names the reviewed thread), so
/// the baseline cannot be subtracted from it. Reading stops at the first row that
/// decides it. Also returns the bytes read.
pub(crate) fn codex_fork_copies_exceed_baseline(
    path: &Path,
    fork_timestamp: &str,
    baseline: &CodexTotals,
    max_bytes: Option<i64>,
    cancel: Option<&AtomicBool>,
) -> (bool, i64) {
    let mut exceeds = false;
    let (_, bytes) = scan_codex_token_rows(path, max_bytes, cancel, |obj, payload| {
        let Some(total) = payload
            .get("info")
            .and_then(|info| info.get("total_token_usage"))
        else {
            return ControlFlow::Continue(());
        };
        let copied = obj
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|timestamp| JsonlScanner::codex_timestamp_cmp(timestamp, fork_timestamp))
            .is_some_and(std::cmp::Ordering::is_le);
        if !copied {
            return ControlFlow::Break(None);
        }
        let total = helpers::read_token_totals(total);
        if total.input > baseline.input
            || total.cached > baseline.cached
            || total.output > baseline.output
        {
            exceeds = true;
            return ControlFlow::Break(None);
        }
        ControlFlow::Continue(())
    });
    (exceeds, bytes)
}

/// The inherited counters a paginated continuation's first row with both
/// `total_token_usage` and `last_token_usage` implies (total minus last usage).
/// That is the row the parser raises the continuation's baseline from. `None`
/// when the file has no such row, the row's last usage exceeds its total, or the
/// read does not reach it within `max_bytes`. Also returns the bytes read.
pub(crate) fn codex_paginated_implied_baseline(
    path: &Path,
    max_bytes: Option<i64>,
    cancel: Option<&AtomicBool>,
) -> (Option<CodexTotals>, i64) {
    scan_codex_token_rows(path, max_bytes, cancel, |_, payload| {
        let info = payload.get("info");
        let (Some(total), Some(last)) = (
            info.and_then(|info| info.get("total_token_usage")),
            info.and_then(|info| info.get("last_token_usage")),
        ) else {
            return ControlFlow::Continue(());
        };
        let (total, last) = (
            helpers::read_token_totals(total),
            helpers::read_token_totals(last),
        );
        if total.input < last.input || total.cached < last.cached || total.output < last.output {
            return ControlFlow::Break(None);
        }
        ControlFlow::Break(Some(CodexTotals {
            input: total.input - last.input,
            cached: total.cached - last.cached,
            output: total.output - last.output,
            reasoning: total
                .reasoning
                .zip(last.reasoning)
                .map(|(total, last)| total.saturating_sub(last)),
        }))
    })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    /// A retained report with randomized dollar and token values.
    fn report_values() -> impl Strategy<Value = CachedCostReport> {
        (
            0.0f64..10_000.0,
            0i64..1_000_000,
            0i64..1_000_000,
            0i64..1_000_000,
            prop_oneof![4 => Just(None), 1 => any::<i64>().prop_map(Some)],
            0i32..10_000,
            prop_oneof![4 => Just(None), 3 => any::<String>().prop_map(Some)],
            any::<bool>(),
        )
            .prop_map(
                |(
                    total_cost_usd,
                    input_tokens,
                    cached_tokens,
                    output_tokens,
                    reasoning_tokens,
                    sessions_count,
                    updated_at,
                    partial,
                )| CachedCostReport {
                    total_cost_usd,
                    input_tokens,
                    cached_tokens,
                    output_tokens,
                    reasoning_tokens,
                    sessions_count,
                    updated_at,
                    partial,
                },
            )
    }

    /// A stored pricing fingerprint: missing, the current built-in one, or a
    /// stale `fnv1a64:` value of the same shape an older cache would carry.
    fn stored_fingerprint() -> impl Strategy<Value = Option<String>> {
        prop_oneof![
            2 => Just(None),
            2 => Just(Some(codex_pricing_fingerprint().to_string())),
            6 => any::<u64>().prop_map(|n| Some(format!("fnv1a64:{n:016x}"))),
        ]
    }

    proptest! {
        /// B048 (0.85.0): a saved Codex cost report priced under a different
        /// built-in price set is dropped on cache load — it is never returned
        /// unchanged — while token days are kept for re-pricing.
        #[test]
        fn stale_pricing_fingerprint_never_returns_saved_report(
            (fingerprint, has_report, was_incomplete, report, day) in (
                stored_fingerprint(),
                any::<bool>(),
                any::<bool>(),
                report_values(),
                (0i64..1_000_000, 0i64..1_000_000, 0i64..1_000_000),
            ),
        ) {
            let cache = CostUsageCache {
                codex_cache_schema_version: CODEX_CACHE_SCHEMA_VERSION,
                bucket_time_zone: None,
                codex_pricing_fingerprint: fingerprint.clone(),
                previous_report: has_report.then_some(report),
                codex_scan_incomplete: was_incomplete,
                days: HashMap::from([(
                    "2026-09-09".to_string(),
                    HashMap::from([(
                        "gpt-5".to_string(),
                        vec![day.0, day.1, day.2],
                    )]),
                )]),
                ..CostUsageCache::default()
            };
            let loaded = codex_cache_apply_load_policy(cache, CacheStamp::from_bytes(b"properties"));
            let fingerprint_current = codex_pricing_fingerprint_is_current(fingerprint.as_deref());
            if fingerprint_current {
                prop_assert_eq!(loaded.previous_report.is_some(), has_report);
                prop_assert_eq!(loaded.codex_scan_incomplete, was_incomplete);
            } else {
                prop_assert!(
                    loaded.previous_report.is_none(),
                    "stale fingerprint {fingerprint:?} returned the saved report unchanged"
                );
                prop_assert_eq!(loaded.codex_scan_incomplete, was_incomplete || has_report);
            }
            prop_assert!(
                loaded.days["2026-09-09"]["gpt-5"] == vec![day.0, day.1, day.2],
                "token days were not preserved"
            );
            prop_assert!(loaded.loaded_stamp.is_some());
        }

        /// B048 (0.85.0): stamping a cache for persistence records the current
        /// built-in pricing fingerprint, so the next load can recognize a
        /// report priced under older rates.
        #[test]
        fn stamp_records_current_pricing_fingerprint(
            stale in prop_oneof![
                3 => Just(None),
                7 => any::<u64>().prop_map(|n| Some(format!("fnv1a64:{n:016x}"))),
            ],
        ) {
            let mut cache = CostUsageCache {
                codex_pricing_fingerprint: stale,
                ..CostUsageCache::default()
            };
            codex_cache_stamp_schema_version(&mut cache);
            prop_assert_eq!(cache.codex_cache_schema_version, CODEX_CACHE_SCHEMA_VERSION);
            prop_assert!(
                codex_pricing_fingerprint_is_current(cache.codex_pricing_fingerprint.as_deref()),
                "stamp left {:?} instead of the current fingerprint",
                cache.codex_pricing_fingerprint
            );
        }
    }
}
