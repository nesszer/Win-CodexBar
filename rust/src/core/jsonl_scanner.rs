//! JSONL Scanner with Caching
//!
//! Incremental log file parsing for Codex and Claude session logs.
//! Supports file-level caching to avoid re-parsing unchanged files.

use crate::core::{CostUsagePricing, ProviderId};
use chrono::{DateTime, NaiveDate, Utc};

#[cfg(test)]
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Default)]
pub struct CachedCostReadStatus {
    pub has_days: bool,
    pub previous_report: Option<CachedCostReport>,
    pub codex_scan_pause_reason: Option<CodexScanPauseReason>,
}

/// Default scanner-side refresh debounce (upstream CostUsageScanner).
pub const DEFAULT_COST_SCAN_REFRESH_MIN_INTERVAL_SECS: u64 = 60;
/// Default number of dirty Codex rollouts inspected in one refresh.
pub const DEFAULT_CODEX_CANDIDATE_LIMIT: usize = 512;
/// Default maximum newly-read bytes from one Codex rollout in one refresh.
pub const DEFAULT_CODEX_MAX_SESSION_FILE_BYTES: i64 = 256 * 1024 * 1024;
/// Default maximum newly-read Codex bytes across one refresh.
pub const DEFAULT_CODEX_MAX_SCAN_BYTES_PER_REFRESH: i64 = 512 * 1024 * 1024;

/// Options for a cost scan pass (disk-cache-backed full inspections).
///
/// Default debounce is 60s between full disk inspections when a
/// [`CostUsageCache`] is present. Pass [`CostScanOptions::app_driven`] (interval 0)
/// for explicit/CLI refreshes. Production [`crate::cost_scanner::CostScanner`]
/// honors these options and persists cache under `{cache}/CodexBar/cost-usage/`.
#[derive(Debug, Clone, Copy)]
pub struct CostScanOptions {
    /// Minimum seconds between disk-cache-backed full inspections.
    /// Set to 0 to force a fresh scan (app-driven / forceRefresh).
    pub refresh_min_interval_secs: u64,
    /// A16 (upstream 0.48.0 --provider-native-only): when false, exclude
    /// pi/OMP-compatible agent session mirrors from Codex/Claude cost history.
    /// Defaults to true (include mirrors) for backward compatibility.
    pub include_pi_sessions: bool,
    /// Add this device's OpenAI-backed OpenCode history to the ambient Codex
    /// summary (upstream #4786). Off by default so Usage & Spend, the CLI and
    /// the dashboard never include it; only the opted-in Codex history view
    /// sets it.
    pub include_opencode_history: bool,
    /// Maximum bytes newly read from one Codex rollout during a refresh.
    pub codex_max_session_file_bytes: i64,
    /// Maximum Codex JSONL bytes newly read across one refresh.
    pub codex_max_scan_bytes_per_refresh: i64,
    /// Maximum dirty/new Codex rollout candidates processed per refresh.
    pub codex_candidate_limit: usize,
    /// Prefer recent Codex rollouts while historical catch-up is pending.
    pub prefer_newest_codex_sessions_first: bool,
    /// Decompressed-byte cap for one archived `.jsonl.zst` decode. `None`
    /// uses the production limit; tests set a small value to reach the
    /// truncated-archive path without a 256 MiB fixture.
    pub codex_zst_max_decompressed_bytes: Option<u64>,
}

impl Default for CostScanOptions {
    fn default() -> Self {
        Self {
            refresh_min_interval_secs: DEFAULT_COST_SCAN_REFRESH_MIN_INTERVAL_SECS,
            include_pi_sessions: true,
            include_opencode_history: false,
            codex_max_session_file_bytes: DEFAULT_CODEX_MAX_SESSION_FILE_BYTES,
            codex_max_scan_bytes_per_refresh: DEFAULT_CODEX_MAX_SCAN_BYTES_PER_REFRESH,
            codex_candidate_limit: DEFAULT_CODEX_CANDIDATE_LIMIT,
            prefer_newest_codex_sessions_first: true,
            codex_zst_max_decompressed_bytes: None,
        }
    }
}

impl CostScanOptions {
    /// App-driven or forced refresh: skip the scanner debounce entirely.
    pub fn app_driven() -> Self {
        Self {
            refresh_min_interval_secs: 0,
            ..Self::default()
        }
    }

    /// Whether this pass was requested by an explicit/app-driven refresh.
    /// The zero debounce used by app-driven scans is the existing refresh
    /// state, so no second force/resume flag is needed.
    pub fn is_app_driven(&self) -> bool {
        self.refresh_min_interval_secs == 0
    }

    /// Whether a prior scan at `last_scan_unix_ms` is still within the debounce window.
    pub fn should_skip_scan(&self, last_scan_unix_ms: i64, now_unix_ms: i64) -> bool {
        // Debounce intervals are seconds-scale config values, far below i64::MAX.
        #[allow(
            clippy::cast_possible_wrap,
            reason = "debounce interval in seconds is a small config value that cannot exceed i64::MAX"
        )]
        let refresh_ms = (self.refresh_min_interval_secs as i64).saturating_mul(1000);
        refresh_ms > 0
            && last_scan_unix_ms > 0
            && now_unix_ms.saturating_sub(last_scan_unix_ms) <= refresh_ms
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CacheStamp {
    byte_len: usize,
    content_hash: u64,
}

impl CacheStamp {
    fn from_bytes(bytes: &[u8]) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Self {
            byte_len: bytes.len(),
            content_hash: hasher.finish(),
        }
    }

    /// Stamp the serialized cache while ignoring its scan timestamp. This
    /// avoids allocating a second full-size JSON buffer just to normalize one
    /// scalar before comparing cache payloads.
    fn from_cache_payload(bytes: &[u8]) -> Option<Self> {
        const FIELD: &[u8] = b"\"last_scan_unix_ms\":";
        let value_start = bytes
            .windows(FIELD.len())
            .position(|window| window == FIELD)?
            + FIELD.len();
        let mut value_end = value_start;
        if bytes.get(value_end) == Some(&b'-') {
            value_end += 1;
        }
        let digits_start = value_end;
        while bytes.get(value_end).is_some_and(u8::is_ascii_digit) {
            value_end += 1;
        }
        if value_end == digits_start {
            return None;
        }

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        hasher.write(&bytes[..value_start]);
        hasher.write(&bytes[value_end..]);
        Some(Self {
            byte_len: bytes.len() - (value_end - value_start),
            content_hash: hasher.finish(),
        })
    }
}

/// Terminal reason for a bounded Codex catch-up pause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexScanPauseReason {
    /// A bounded pass left work queued without consuming any new source data.
    NoProgress,
    /// The source could not be inspected reliably; keep the validated report until retry.
    Error(String),
}

/// Request-level long-context split of one day/model bucket. The cache-wide
/// map is derived on load and never persisted; a file without stored request
/// rows keeps its own parse-time copy in `CostUsageFileUsage`. `short` holds the requests whose
/// own input is at most the Codex long-context threshold, `long` the rest. Each
/// is `[input, cached, output]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexRequestSplit {
    pub short: [i64; 3],
    pub long: [i64; 3],
}

impl CodexRequestSplit {
    /// Whether the split accounts for exactly the bucket's `[input, cached, output]`.
    pub fn matches_packed(&self, packed: &[i64]) -> bool {
        (0..3).all(|slot| {
            self.short[slot].saturating_add(self.long[slot])
                == packed.get(slot).copied().unwrap_or(0)
        })
    }

    pub(crate) fn add(&mut self, other: &Self) {
        for slot in 0..3 {
            self.short[slot] = self.short[slot].saturating_add(other.short[slot]);
            self.long[slot] = self.long[slot].saturating_add(other.long[slot]);
        }
    }

    pub fn short_unsigned(&self) -> [u64; 3] {
        self.short
            .map(|value| u64::try_from(value.max(0)).unwrap_or(0))
    }

    pub fn long_unsigned(&self) -> [u64; 3] {
        self.long
            .map(|value| u64::try_from(value.max(0)).unwrap_or(0))
    }
}

/// Derived request splits keyed day -> model (see [`CodexRequestSplit`]).
pub type CodexRequestSplits = HashMap<String, HashMap<String, CodexRequestSplit>>;

/// One file's parse-time request splits keyed day -> model, sorted so the saved
/// cache stays byte-stable.
pub type CodexFileRequestSplits =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, CodexRequestSplit>>;

/// Cache for scanned file data
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CostUsageCache {
    /// Codex cache schema. Version 0 is any pre-64-bit cache and must be rebuilt.
    #[serde(default)]
    pub codex_cache_schema_version: u32,
    /// Last scan timestamp in milliseconds
    pub last_scan_unix_ms: i64,
    /// Per-file usage data
    #[serde(serialize_with = "save_skip::sorted_map")]
    pub files: HashMap<String, CostUsageFileUsage>,
    /// Aggregated daily data: day_key -> model -> [input, cached, output, reasoning?]
    #[serde(serialize_with = "save_skip::sorted_days")]
    pub days: HashMap<String, HashMap<String, Vec<i64>>>,
    /// Inclusive range covered by the last successful full inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_since_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_until_key: Option<String>,
    /// Last validated cost report retained when the persisted cache needs future
    /// catch-up after trimming or expiry. A completed in-memory scan may still
    /// leave this populated when persistence-budget pruning follows; current
    /// publication completeness is carried separately on `CostSummary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_report: Option<CachedCostReport>,
    /// Window length (end day minus start day) that `previous_report` was built for; None when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_previous_report_window_days: Option<i64>,
    /// First day that `previous_report` covers; None when unknown, as in older caches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_previous_report_since_key: Option<String>,
    /// Built-in Codex pricing fingerprint that `previous_report` was priced under.
    /// Missing or different on load drops the stored report; days are re-priced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_pricing_fingerprint: Option<String>,
    /// Dirty/incomplete Codex rollouts deferred by the foreground work budget.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codex_pending_paths: Vec<String>,
    /// True while bounded Codex catch-up has not completed for this window.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub codex_scan_incomplete: bool,
    /// Earliest scan start retained for the active Codex catch-up cycle.
    ///
    /// This is deliberately separate from `scan_since_key`: that field is the
    /// last successfully completed scan and must not change merely because a
    /// narrower report was requested while catch-up is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_pending_scan_since_key: Option<String>,
    /// Scan end and source identity for the active Codex catch-up cycle.
    /// Requests may retain the pending start only when all of these remain
    /// compatible with the persisted work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_pending_scan_until_key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codex_pending_scan_root_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_pending_scan_timezone: Option<String>,
    /// Terminal catch-up pause attached to the existing incomplete state. A
    /// background scan must not clear or retry this state; an app-driven
    /// refresh clears it before starting the next pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_scan_pause_reason: Option<CodexScanPauseReason>,
    /// Cached request rows retained as source evidence for Codex recovery.
    ///
    /// This is separate from `files` because the Windows cache currently
    /// persists aggregate day/model totals rather than the native request-row
    /// representation used by upstream.  The map is optional on disk so old
    /// caches remain valid and can be upgraded lazily.
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        serialize_with = "save_skip::sorted_map"
    )]
    pub codex_source_rows: HashMap<String, CodexSourceRowCache>,
    /// Request rows of fork-shaped Codex files (a `forked_from_id` or a
    /// parent-baseline lineage), built from the same parsed records as the
    /// file's day totals. Source-row evidence skips these files, so this map
    /// is what lets Priority trace evidence reach forked sessions.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub codex_fork_rows: HashMap<String, Vec<CodexSourceUsageRow>>,
    /// Archived forks kept in `files` but left out of `days` and every count,
    /// because two logs claim a session their baseline comes from.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub codex_withheld_forks: BTreeSet<String>,
    /// What the logs above the withheld forks said when they were last read, by
    /// path. A scan that has not read those logs again can still tell whether
    /// two of them claim one session. A cached log's own entry comes first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub codex_withheld_lineage: BTreeMap<String, CodexLogLineage>,
    /// Logs that only repeat another log of the same session, by path. They
    /// have no entry in `files`, so the session is counted once.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub codex_session_copies: BTreeMap<String, CodexSessionCopy>,
    /// Pairs of logs that claim one session but were read and found to differ,
    /// so an unchanged pair is not read again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codex_different_logs: Vec<CodexDifferentLogs>,
    /// Logs that must be read again although their folder may lie outside the
    /// scan window. Discovery only looks inside the window, so an unfinished
    /// one is remembered here until it has been read.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub codex_logs_to_reread: BTreeSet<String>,
    /// Priority (Fast) turn evidence read from the Codex trace database.
    /// Applied as a pricing overlay whenever day totals are rebuilt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_priority_turns_cursor: Option<CodexPriorityTurnsCursor>,
    /// Trace-database path and presence seen by the last full scan
    /// (`sqlite:<path>` or `missing:<path>`, upstream
    /// `codexPriorityMetadataKey`). A database that appears later bypasses
    /// the scan debounce once so its evidence is applied promptly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_priority_metadata_key: Option<String>,
    /// Zone the day keys were bucketed in (upstream `timeZoneIdentifier`).
    /// A cache from another zone is rebuilt; caches written before the stamp
    /// existed are kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket_time_zone: Option<String>,
    /// Content stamp of the decoded on-disk baseline. This is process-local
    /// and omitted from JSON so a stale reader cannot replace a newer cache.
    #[serde(skip)]
    pub(crate) loaded_stamp: Option<Option<CacheStamp>>,
    /// Stamp of the loaded cache payload with `last_scan_unix_ms` omitted.
    /// This is separate from `loaded_stamp`, which still protects stale writes.
    #[serde(skip)]
    pub(crate) loaded_payload_stamp: Option<CacheStamp>,
    /// Derived request-level long-context splits, rebuilt from the stored source
    /// rows on load and in `rebuild_cache_days`. Never persisted.
    #[serde(skip)]
    pub codex_request_splits: CodexRequestSplits,
}

impl CostUsageCache {
    /// The files whose usage is part of the totals.
    pub(crate) fn counted_files(&self) -> impl Iterator<Item = (&String, &CostUsageFileUsage)> {
        self.files
            .iter()
            .filter(|(path, _)| !self.codex_withheld_forks.contains(*path))
    }
}

/// The session one Codex log claims and the session its baseline comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexLogLineage {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// Physical identity of the log, so a move can be followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_identity: Option<String>,
    /// Every log in range had been read when a log of this session was saved, so
    /// no other claim on the session is still unread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_complete: bool,
}

/// Proof that one log repeats another log of its session from the start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexSessionCopy {
    /// Path of the log that is counted.
    pub copy_of: String,
    pub stamp: CodexLogStamp,
    pub copy_of_stamp: CodexLogStamp,
}

/// Two logs of one session that are not copies as far as they can be read, and
/// what their files looked like then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexDifferentLogs {
    pub paths: [String; 2],
    pub stamps: [CodexLogStamp; 2],
    /// One archive is damaged, so the verdict ends when either file changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub damaged: bool,
}

/// What a log's file looked like when it was compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexLogStamp {
    pub size: i64,
    pub mtime_unix_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_identity: Option<String>,
}

/// Pricing evidence attached to one cached Codex request row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexSourcePricingEvidence {
    pub pricing_model: Option<String>,
    pub pricing_mode: Option<String>,
}

/// A request row recovered from a complete Codex JSONL source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexSourceUsageRow {
    pub day_key: String,
    /// Exact event time when the source exposed one. Legacy rows omit it and
    /// remain valid for daily history but cannot be split at a quota reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<DateTime<Utc>>,
    pub model: String,
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<i64>,
    /// End offset of the source JSONL line that produced this row.
    /// Zero means the row came from a legacy cache and cannot be replayed
    /// safely across an append boundary.
    #[serde(default)]
    pub source_end_offset: i64,
    #[serde(default)]
    pub pricing: CodexSourcePricingEvidence,
    /// Codex turn (`task_started`) the request belongs to; matches Priority
    /// trace evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
}

/// Source identity and rows retained for a cached Codex file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexSourceRowCache {
    /// Platform file identity of the source at cache time. A cache entry is
    /// only built when identity succeeds, so the field is always usable.
    pub file_identity: String,
    pub size: i64,
    pub mtime_unix_ms: i64,
    pub prefix_hash: u64,
    pub rows: Vec<CodexSourceUsageRow>,
    /// Reporting partition the rows were read for. Rows are filtered to that
    /// partition, so they are recovery evidence only for the same range. Kept
    /// per entry because a partial pass can replace some entries while the
    /// cache-wide range keys still describe an earlier completed scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_since_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_until_key: Option<String>,
}

/// Per-file usage tracking
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostUsageFileUsage {
    /// File modification time in milliseconds
    pub mtime_unix_ms: i64,
    /// File size in bytes
    pub size: i64,
    /// Stable source identity used to detect same-path replacement without
    /// opening the raw token history. Legacy entries may omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_file_identity: Option<String>,
    /// Daily usage data extracted from this file
    #[serde(serialize_with = "save_skip::sorted_days")]
    pub days: HashMap<String, HashMap<String, Vec<i64>>>,
    /// Bytes parsed so far (for incremental parsing)
    pub parsed_bytes: Option<i64>,
    /// Frozen logical end of the scan target. A growing rollout may have a
    /// physical tail beyond this boundary; that tail remains queued until a
    /// later pass can consume complete records from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_scan_target_size: Option<i64>,
    /// Last model seen (for delta calculations)
    pub last_model: Option<String>,
    /// Last token totals (for delta calculations)
    pub last_totals: Option<CodexTotals>,
    /// Whether the parsed Codex token timestamps were non-decreasing.
    ///
    /// `None` is an old cache entry that has never had its timestamp order
    /// validated.  Such an entry must not use the append-only fast path until
    /// a full parse establishes this state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_token_timestamps_monotonic: Option<bool>,
    /// The last parsed Codex token timestamp, used to validate an appended
    /// suffix without replaying the cached prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_last_token_timestamp: Option<String>,
    /// Native Codex session identity from the first authoritative session_meta row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_session_id: Option<String>,
    /// Native Codex parent session identity for forked rollouts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_forked_from_id: Option<String>,
    /// Native Codex fork accounting state. This preserves the normalized
    /// inherited baseline across bounded scans and process restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_fork_accounting_state: Option<CodexForkAccountingState>,
    /// Native Codex session lineage. This distinguishes a root session from a
    /// paginated subagent whose ancestry is independent for billing purposes.
    #[serde(default, skip_serializing_if = "CodexSessionLineage::is_root")]
    pub codex_lineage: CodexSessionLineage,
    /// Native Codex fork timestamp used for safe parent-baseline validation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_fork_timestamp: Option<String>,
    /// True when a fork cannot be billed safely until its parent is available.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub codex_unresolved_fork_parent: bool,
    /// Set on an unresolved fork to the live parent's baseline its own rows were
    /// read against and still could not be billed. Reading it again cannot help
    /// until that baseline or the fork's file changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_fork_rejected_baseline: Option<CodexTotals>,
    /// Typed-request state that lets an append pass reconcile request twins
    /// across the cached boundary (upstream #4195).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_request_ledger: Option<CodexRequestLedgerState>,
    /// Set while the plain rollout is gone and its `.jsonl.zst` twin exists.
    /// The cached usage is kept as parsed, and a restored plain file clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_archived: Option<bool>,
    /// Request-level long-context split of `days`, built from the same parsed
    /// records. Pricing uses it where the stored source rows are missing or lag
    /// behind a file still being written, and only for buckets it matches exactly. Forks
    /// record only requests whose full input is known. Old caches load without it and keep the aggregate rule.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub codex_request_split: CodexFileRequestSplits,
    /// Set when an archived subagent's inferred baseline was rejected for this
    /// exact file and scan range, so an unchanged archive is not decoded again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_unresolved_decode: Option<CodexUnresolvedDecode>,
    /// First day key the parser kept rows for in this entry's last parse or
    /// resume. Coverage per file, so a shorter scan does not shrink it for the
    /// others. Old caches lack it and fall back to the cache-wide range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_parsed_since_key: Option<String>,
    /// Last day key the parser kept rows for in this entry (see
    /// `codex_parsed_since_key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_parsed_until_key: Option<String>,
    /// Latest day a token row of this file can carry: the latest day of every
    /// row read so far, in or out of the parsed range, or the mtime day when
    /// that is later. `None` when some read rows were never checked (an entry
    /// first cached before this field existed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_last_row_day: Option<String>,
}

/// The inputs and totals of a rejected archived-subagent decode.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodexUnresolvedDecode {
    pub start_ordinal: Option<i64>,
    pub scan_since_key: String,
    pub scan_until_key: String,
    pub bytes_read: i64,
    pub token_timestamp_comparisons: u64,
}

/// Billing-relevant Codex session lineage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexSessionLineage {
    #[default]
    Root,
    Independent,
    Child,
}

impl CodexSessionLineage {
    fn is_root(&self) -> bool {
        matches!(self, Self::Root)
    }

    pub(crate) fn uses_parent_baseline(self) -> bool {
        matches!(self, Self::Child)
    }
}

/// Lightweight identity metadata read from the first authoritative Codex
/// `session_meta` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CodexSessionMetadata {
    pub session_id: Option<String>,
    pub forked_from_id: Option<String>,
    pub lineage: CodexSessionLineage,
    pub fork_timestamp: Option<String>,
    pub history_base_thread_id: Option<String>,
    pub is_subagent: bool,
    pub subagent_history_start_ordinal: Option<i64>,
    /// Whether the rollout names a ChatGPT creator account
    /// (`payload.creator_account_id`, non-empty after trimming).
    pub has_creator_account: bool,
}

/// Running totals for Codex token counting
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexTotals {
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<i64>,
}

/// Persisted accounting state for a Codex fork whose cumulative counters may
/// include a paginated continuation of an earlier thread.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodexForkAccountingState {
    pub session_id: Option<String>,
    pub forked_from_id: Option<String>,
    pub history_base_thread_id: Option<String>,
    pub fork_timestamp: Option<String>,
    pub inherited_totals: Option<CodexTotals>,
    /// Timestamp of the first token event in this fork's log. A descendant
    /// forked before it uses this fork's inherited counter origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_inherited_totals: Option<CodexTotals>,
    /// True when the child log itself supplied enough copied-prefix history to
    /// establish the inherited baseline without consulting a parent cache row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locally_resolved: bool,
    /// Parser state of an unfinished bounded parse, so the next pass continues
    /// at `parsed_bytes` instead of rereading the fork from byte zero. Absent
    /// once the parse reaches its target, and in caches written before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<CodexForkResumeState>,
    /// True when the baseline was proven by this fork's own replay rather than by
    /// a live parent: against an archived parent's cached counters, or against
    /// the cached baseline itself when the file was replaced after its parent was
    /// archived. Every later parse of the fork must keep its token timestamps in
    /// order, or the baseline is dropped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived_replay: bool,
}

/// Fork parser state that the per-file cache fields do not already carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexForkResumeState {
    /// Parent baseline the interrupted parse started from. A validated parent
    /// that now supplies a different baseline restarts the parse.
    pub parse_baseline: CodexTotals,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totals_watermark: Option<CodexTotals>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub saw_interleaved_totals: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paginated_baseline_checked: bool,
    /// Always written. `None` is a state saved before these two were tracked;
    /// it cannot be continued, so the fork is parsed again from byte zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_skipped: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_above_baseline: Option<bool>,
}

/// Snapshot of the last validated cost report, persisted so spend surfaces keep
/// showing totals while a rescan catches up after the cache is trimmed or the
/// debounce window expires (upstream 0.48.0 #2628). See the cache-budget module
/// for the save/load overshoot contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedCostReport {
    /// Total cost in USD for the reported window.
    pub total_cost_usd: f64,
    /// Total input tokens.
    pub input_tokens: i64,
    /// Total cached tokens.
    pub cached_tokens: i64,
    /// Total output tokens.
    pub output_tokens: i64,
    /// Total reasoning output tokens when every contributing packed row knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<i64>,
    /// Number of sessions contributing.
    pub sessions_count: i32,
    /// ISO 8601 timestamp when this report was generated.
    pub updated_at: Option<String>,
    /// Whether the report was marked partial (unpriced routing rows retained).
    #[serde(default)]
    pub partial: bool,
}

/// Result of parsing a Codex file
#[derive(Debug)]
pub struct CodexParseResult {
    /// Individual token-count deltas used for per-request pricing, paired
    /// with the end offset of the source JSONL line that produced each.
    pub records: Vec<(CodexUsageRecord, i64)>,
    /// Full request input of each record whose row carried `last_token_usage`,
    /// keyed by the source end offset of its line.
    pub full_request_inputs: HashMap<i64, i64>,
    /// Records an earlier pass counted that this append pass replaced with a
    /// twin row; the caller takes them out of the cached day totals.
    pub retracted_records: Vec<(CodexUsageRecord, i64)>,
    /// Bytes parsed
    pub parsed_bytes: i64,
    /// Stable logical target reached by this parse. This may be behind the
    /// physical EOF when the tail ended inside an incomplete JSONL record.
    pub scan_target_size: i64,
    /// Last model seen
    pub last_model: Option<String>,
    /// Last totals seen
    pub last_totals: Option<CodexTotals>,
    /// Timestamp-order state for the parsed token history.
    pub token_timestamps_monotonic: Option<bool>,
    /// Last token timestamp observed by the parser.
    pub last_token_timestamp: Option<String>,
    /// First token timestamp of the parsed history. A resumed fork parse
    /// carries its saved value forward; resumed standard parses see only their
    /// suffix, so fork accounting never reads it from them.
    pub first_token_timestamp: Option<String>,
    /// Number of timestamp comparisons performed while validating this parse.
    pub token_timestamp_comparisons: u64,
    /// Newly consumed bytes in this parse pass.
    pub bytes_read: i64,
    /// Whether this pass reached the file's current EOF without cancellation/budget deferral.
    pub is_complete: bool,
    /// A fork-baseline parse observed a cumulative component below the inherited
    /// parent baseline. The child must be discarded rather than billed as fresh.
    pub fork_baseline_ambiguous: bool,
    /// Effective inherited baseline after normalizing a paginated continuation.
    pub fork_baseline: Option<CodexTotals>,
    /// Remaining inherited counters used when a fork emits last-only rows.
    pub remaining_inherited_totals: Option<CodexTotals>,
    pub fork_baseline_locally_resolved: bool,
    /// State to continue an unfinished parent-baseline fork parse. `None` once
    /// the parse is complete and for every other parse mode.
    pub fork_resume_state: Option<CodexForkResumeState>,
    /// Typed-request state after this parse; `None` when it was disabled.
    pub request_ledger: Option<CodexRequestLedgerState>,
    /// Lowest and highest scan-window day keys the narrow range filtered; `None` when none.
    pub scan_day_bounds: Option<(String, String)>,
    /// Latest day of any token row this parse read, whatever the range.
    pub last_row_day: Option<String>,
}

/// A billable Codex token-count delta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexUsageRecord {
    pub day_key: String,
    pub timestamp: Option<DateTime<Utc>>,
    pub model: String,
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    pub reasoning: Option<i64>,
    pub turn_id: Option<String>,
}

/// Day range for scanning
pub struct CostUsageDayRange {
    pub since_key: String,
    pub until_key: String,
    pub scan_since_key: String,
    pub scan_until_key: String,
}

impl CostUsageDayRange {
    pub fn new(since: NaiveDate, until: NaiveDate) -> Self {
        let since_minus_one = since - chrono::Duration::days(1);
        let until_plus_one = until + chrono::Duration::days(1);

        Self {
            since_key: Self::day_key(since),
            until_key: Self::day_key(until),
            scan_since_key: Self::day_key(since_minus_one),
            scan_until_key: Self::day_key(until_plus_one),
        }
    }

    /// The range whose padded scan keys are `scan_since` and `scan_until`.
    pub(crate) fn from_scan_keys(scan_since: &str, scan_until: &str) -> Option<Self> {
        let since = Self::parse_day_key(scan_since)?.succ_opt()?;
        let until = Self::parse_day_key(scan_until)?.pred_opt()?;
        Some(Self::new(since, until))
    }

    pub fn day_key(date: NaiveDate) -> String {
        date.format("%Y-%m-%d").to_string()
    }

    pub fn is_in_range(day_key: &str, since: &str, until: &str) -> bool {
        day_key >= since && day_key <= until
    }

    pub fn parse_day_key(key: &str) -> Option<NaiveDate> {
        NaiveDate::parse_from_str(key, "%Y-%m-%d").ok()
    }
}

/// JSONL Scanner for cost/usage logs
pub struct JsonlScanner;
pub(crate) mod codex;
pub use codex::CodexRequestLedgerState;
#[cfg(test)]
pub(crate) use codex::classify_codex_rollout;
pub use codex::home_scope::CodexHomeScope;
pub(crate) use codex::priority::CodexPriorityOverlay;
pub use codex::priority::{
    CODEX_PRIORITY_COMPLETED_MODEL_RETENTION_LIMIT, CodexPriorityCursorAnchor,
    CodexPriorityTurnMetadata, CodexPriorityTurnsCursor,
};
pub(crate) use codex::{
    CodexArchiveState, CodexRolloutPresence, CodexRolloutReader, codex_archive_state,
    codex_fork_inherited_totals, codex_listing_rollout_path, codex_paginated_implied_baseline,
    codex_rollout_presence, codex_rollout_source, open_codex_rollout,
};
pub(crate) use codex::{CodexForkParseResume, CodexParseMode};
mod persistence;
mod save_skip;
#[cfg(test)]
#[path = "jsonl_scanner/tests/fixtures.rs"]
pub(crate) mod test_fixtures;
pub(crate) use codex::source_rows::{
    read_source_rows, recover_rows, row_cache, row_cache_matches, row_cache_needs_recovery,
    row_priced_model, rows_from_records,
};

impl JsonlScanner {
    /// Whether a cached scan should be reused under `options` (issue #2089).
    pub fn should_skip_cached_scan(
        cache: &CostUsageCache,
        options: CostScanOptions,
        now_unix_ms: i64,
    ) -> bool {
        options.should_skip_scan(cache.last_scan_unix_ms, now_unix_ms)
    }

    #[cfg(test)]
    pub(crate) fn cached_cost_report_from_days(cache: &CostUsageCache) -> CachedCostReport {
        Self::cached_cost_report_from_days_filtered(cache, None)
    }

    /// Build a retained report for one requested reporting window.
    ///
    /// Codex catch-up can retain days outside the active dashboard window while
    /// it processes historical files. A retained report must therefore use the
    /// requested days rather than summing every day that happens to remain in
    /// the cache. The cache scan timestamp is the measurement time for the
    /// report; this keeps a stale report honest while a later bounded pass is
    /// still pending.
    pub(crate) fn cached_cost_report_for_range(
        cache: &CostUsageCache,
        range: &CostUsageDayRange,
    ) -> CachedCostReport {
        Self::cached_cost_report_from_days_filtered(
            cache,
            Some((&range.since_key, &range.until_key)),
        )
    }

    fn cached_cost_report_from_days_filtered(
        cache: &CostUsageCache,
        range: Option<(&str, &str)>,
    ) -> CachedCostReport {
        let mut total_cost_usd = 0.0;
        let mut input_tokens = 0_i64;
        let mut cached_tokens = 0_i64;
        let mut output_tokens = 0_i64;
        let mut reasoning_tokens = 0_i64;
        let mut reasoning_known = true;
        let mut partial = false;

        let day_is_included = |day_key: &str| {
            range.is_none_or(|(since, until)| CostUsageDayRange::is_in_range(day_key, since, until))
        };

        for (day_key, models) in &cache.days {
            if !day_is_included(day_key) {
                continue;
            }
            let pricing_day = NaiveDate::parse_from_str(day_key, "%Y-%m-%d").ok();
            for (model, values) in models {
                let input = values.first().copied().unwrap_or(0).max(0);
                let cached = values.get(1).copied().unwrap_or(0).max(0);
                let output = values.get(2).copied().unwrap_or(0).max(0);
                input_tokens = input_tokens.saturating_add(input);
                cached_tokens = cached_tokens.saturating_add(cached);
                output_tokens = output_tokens.saturating_add(output);
                if input > 0 || cached > 0 || output > 0 {
                    if let Some(reasoning) = values.get(3).copied() {
                        reasoning_tokens =
                            reasoning_tokens.saturating_add(reasoning.max(0).min(output));
                    } else {
                        reasoning_known = false;
                    }
                }

                if CostUsagePricing::is_codex_unattributed_model(model) {
                    partial = true;
                    continue;
                }
                if !CostUsagePricing::counts_toward_codex_subscription(model) {
                    continue;
                }
                let split = cache
                    .codex_request_splits
                    .get(day_key)
                    .and_then(|models| models.get(model))
                    .filter(|split| split.matches_packed(&[input, cached, output]));
                let priced = match split {
                    Some(split) => CostUsagePricing::codex_split_cost_usd(
                        model,
                        split.short_unsigned(),
                        split.long_unsigned(),
                        pricing_day,
                    ),
                    None => CostUsagePricing::codex_day_aggregate_cost_usd(
                        model,
                        u64::try_from(input).unwrap_or(0),
                        u64::try_from(cached).unwrap_or(0),
                        u64::try_from(output).unwrap_or(0),
                        pricing_day,
                    ),
                };
                if let Some(cost) = priced {
                    total_cost_usd += cost;
                } else {
                    partial = true;
                }
            }
        }

        let sessions_count = i32::try_from(
            cache
                .counted_files()
                .filter(|(_, usage)| usage.days.keys().any(|day| day_is_included(day)))
                .count(),
        )
        .unwrap_or(i32::MAX);
        let measured_at = if cache.last_scan_unix_ms > 0 {
            DateTime::<Utc>::from_timestamp_millis(cache.last_scan_unix_ms)
                .map(|timestamp| timestamp.to_rfc3339())
        } else {
            None
        };
        CachedCostReport {
            total_cost_usd,
            input_tokens,
            cached_tokens,
            output_tokens,
            reasoning_tokens: reasoning_known.then_some(reasoning_tokens),
            sessions_count,
            updated_at: Some(measured_at.unwrap_or_else(|| Utc::now().to_rfc3339())),
            partial,
        }
    }

    /// Merge one Codex record into a packed day/model row. A three-slot row is
    /// deliberately treated as reasoning-unknown, including when a known row
    /// is merged into an existing legacy row.
    pub(crate) fn merge_codex_record_into_packed(packed: &mut Vec<i64>, record: &CodexUsageRecord) {
        let was_empty = packed.is_empty();
        if packed.len() < 3 {
            packed.resize(3, 0);
        }
        packed[0] = packed[0].saturating_add(record.input.max(0));
        packed[1] = packed[1].saturating_add(record.cached.max(0));
        packed[2] = packed[2].saturating_add(record.output.max(0));

        match record.reasoning {
            Some(reasoning) if was_empty => packed.push(reasoning.max(0).min(record.output.max(0))),
            Some(reasoning) if packed.len() >= 4 => {
                packed[3] = packed[3].saturating_add(reasoning.max(0).min(record.output.max(0)));
            }
            Some(_) => {}
            None => packed.truncate(3),
        }
    }

    /// Whether `cache` covers the requested day window (for debounce short-circuit).
    pub fn cache_covers_range(cache: &CostUsageCache, range: &CostUsageDayRange) -> bool {
        match (&cache.scan_since_key, &cache.scan_until_key) {
            (Some(since), Some(until)) => {
                since.as_str() <= range.since_key.as_str()
                    && until.as_str() >= range.until_key.as_str()
            }
            _ => !cache.days.is_empty() || !cache.files.is_empty(),
        }
    }
}

use chrono::Datelike;
