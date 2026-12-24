//! One session kept twice: a plain flat rollout in one Codex home, and a
//! same-named dated rollout in another home that survives only as a
//! `.jsonl.zst` archive. The longer copy is counted.

use super::*;
use crate::core::{CodexArchiveLength, CodexMeasuredLength, CodexSourceRowCache};

type ArchiveLengths = HashMap<String, CodexArchiveLength>;

/// Length of the archive behind `path_key`, up to `limit` bytes, and the bytes
/// decoded to learn it. An unchanged archive answers from `lengths` for free.
pub(super) fn measure_codex_archive(
    lengths: &mut ArchiveLengths,
    path_key: &str,
    zst_path: &Path,
    limit: u64,
    cancel: Option<&AtomicBool>,
) -> (CodexZstLength, u64) {
    if let Some(known) = known_codex_archive_length(lengths, path_key, zst_path, limit) {
        return (known, 0);
    }
    let (length, bytes) = codex_zst_decompressed_len(zst_path, limit, cancel);
    let measured = match length {
        CodexZstLength::Bytes(len) => CodexMeasuredLength::Exact(len),
        CodexZstLength::OverLimit => CodexMeasuredLength::MoreThan(limit),
        // Failing before the first byte can be a file that is only busy.
        CodexZstLength::Unreadable if bytes > 0 => CodexMeasuredLength::Unreadable,
        CodexZstLength::Unreadable | CodexZstLength::Cancelled => return (length, bytes),
    };
    remember_codex_archive_length(lengths, path_key, zst_path, measured);
    (length, bytes)
}

/// The answer an earlier measurement of the same archive file already gives.
fn known_codex_archive_length(
    lengths: &ArchiveLengths,
    path_key: &str,
    zst_path: &Path,
    limit: u64,
) -> Option<CodexZstLength> {
    let known = lengths.get(path_key)?;
    let current = codex_archive_length(zst_path, known.measured)?;
    if *known != current {
        return None;
    }
    match known.measured {
        CodexMeasuredLength::Exact(len) if len <= limit => Some(CodexZstLength::Bytes(len)),
        CodexMeasuredLength::Exact(_) => Some(CodexZstLength::OverLimit),
        CodexMeasuredLength::MoreThan(len) if limit <= len => Some(CodexZstLength::OverLimit),
        CodexMeasuredLength::MoreThan(_) => None,
        CodexMeasuredLength::Unreadable => Some(CodexZstLength::Unreadable),
    }
}

fn codex_archive_length(
    zst_path: &Path,
    measured: CodexMeasuredLength,
) -> Option<CodexArchiveLength> {
    let metadata = fs::metadata(zst_path).ok()?;
    Some(CodexArchiveLength {
        file_identity: JsonlScanner::codex_file_identity(zst_path, &metadata),
        size: file_len_i64(&metadata),
        mtime_unix_ms: system_time_to_unix_ms(metadata.modified().ok()),
        measured,
    })
}

fn remember_codex_archive_length(
    lengths: &mut ArchiveLengths,
    path_key: &str,
    zst_path: &Path,
    measured: CodexMeasuredLength,
) {
    if let Some(length) = codex_archive_length(zst_path, measured) {
        lengths.insert(path_key.to_string(), length);
    }
}

/// Which copy of a twin pair to count.
pub(super) enum CodexTwinChoice {
    /// Count the plain flat rollout, not this dated path.
    KeepPlain(String),
    /// Count this dated archive, not the flat rollout.
    KeepArchived(String),
    /// Measuring this archive does not fit in what is left of the refresh.
    Undecided(String),
}

/// Twin pairs found while listing rollouts, and what measuring them cost.
pub(super) struct CodexTwins {
    /// Dated rollouts that survive only as an archive, by file name.
    zst_only_dated: HashMap<String, Vec<(usize, String)>>,
    pub(super) lengths: ArchiveLengths,
    refresh_byte_limit: i64,
    pub(super) bytes_read: i64,
    /// A length was learned that later refreshes can reuse.
    pub(super) made_progress: bool,
    /// (counted path, other path) of each decided pair.
    pub(super) decided: Vec<(String, String)>,
    /// Archives to measure in a later refresh.
    pub(super) undecided: Vec<String>,
}

impl CodexTwins {
    pub(super) fn new(lengths: ArchiveLengths, refresh_byte_limit: i64) -> Self {
        Self {
            zst_only_dated: HashMap::new(),
            lengths,
            refresh_byte_limit,
            bytes_read: 0,
            made_progress: false,
            decided: Vec::new(),
            undecided: Vec::new(),
        }
    }

    pub(super) fn add_archived(&mut self, file_name: &str, home: usize, path_key: &str) {
        self.zst_only_dated
            .entry(file_name.to_string())
            .or_default()
            .push((home, path_key.to_string()));
    }

    /// Choose between the plain flat rollout `path` and its archived twin in
    /// another home. `None` when it has no twin.
    pub(super) fn choose(
        &mut self,
        path: &Path,
        home: usize,
        physical_keys: &CodexPhysicalKeys,
        decompressed_limit: u64,
        cancel: Option<&AtomicBool>,
    ) -> Option<CodexTwinChoice> {
        let name = path.file_name()?.to_str()?;
        let twins = self.zst_only_dated.get(name)?.clone();
        let plain_len = fs::metadata(path).ok().filter(fs::Metadata::is_file)?.len();
        let flat_session_id = JsonlScanner::read_codex_session_metadata(path)
            .ok()?
            .session_id?;
        for (twin_home, dated_key) in twins {
            if twin_home == home {
                continue;
            }
            let dated_path = Path::new(&dated_key);
            if physical_keys.key(dated_path) == physical_keys.key(path) {
                continue;
            }
            let Some((zst_path, _)) = codex_rollout_source(dated_path) else {
                continue;
            };
            if zst_path == dated_path {
                continue;
            }
            let dated_session_id = JsonlScanner::read_codex_session_metadata(dated_path)
                .ok()
                .and_then(|metadata| metadata.session_id);
            if dated_session_id.as_deref() != Some(flat_session_id.as_str()) {
                continue;
            }
            return Some(self.longer_copy(
                dated_key,
                &zst_path,
                plain_len,
                decompressed_limit,
                cancel,
            ));
        }
        None
    }

    /// Only whether the archive goes past the plain copy matters, so it is
    /// decoded no further than that.
    fn longer_copy(
        &mut self,
        dated_key: String,
        zst_path: &Path,
        plain_len: u64,
        decompressed_limit: u64,
        cancel: Option<&AtomicBool>,
    ) -> CodexTwinChoice {
        let refresh_limit = u64::try_from(self.refresh_byte_limit).unwrap_or(0);
        // The archive would be cut before the plain copy ends, or no refresh is
        // large enough to compare them.
        if plain_len > decompressed_limit {
            return CodexTwinChoice::KeepPlain(dated_key);
        }
        let known = known_codex_archive_length(&self.lengths, &dated_key, zst_path, plain_len);
        let length = if let Some(known) = known {
            known
        } else if plain_len > refresh_limit {
            return CodexTwinChoice::KeepPlain(dated_key);
        } else if i64::try_from(plain_len).unwrap_or(i64::MAX)
            > self.refresh_byte_limit.saturating_sub(self.bytes_read)
        {
            return CodexTwinChoice::Undecided(dated_key);
        } else {
            let (length, bytes) =
                measure_codex_archive(&mut self.lengths, &dated_key, zst_path, plain_len, cancel);
            self.bytes_read = self
                .bytes_read
                .saturating_add(i64::try_from(bytes).unwrap_or(i64::MAX));
            self.made_progress |= bytes > 0 && length != CodexZstLength::Cancelled;
            length
        };
        match length {
            CodexZstLength::OverLimit => CodexTwinChoice::KeepArchived(dated_key),
            CodexZstLength::Bytes(_) | CodexZstLength::Unreadable => {
                CodexTwinChoice::KeepPlain(dated_key)
            }
            CodexZstLength::Cancelled => CodexTwinChoice::Undecided(dated_key),
        }
    }
}

/// The saved usage of the copy that is not counted, kept until the counted copy
/// has been read. Dropping it first would lose the session's usage whenever that
/// read fails, is cancelled or waits for a later refresh.
pub(super) struct CodexTwinFallback {
    counted: String,
    other: String,
    usage: Option<CostUsageFileUsage>,
    source_rows: Option<CodexSourceRowCache>,
    fork_rows: Option<Vec<crate::core::CodexSourceUsageRow>>,
}

impl CodexTwinFallback {
    pub(super) fn set_aside(cache: &mut CostUsageCache, counted: String, other: String) -> Self {
        let fallback = Self {
            usage: cache.files.remove(&other),
            source_rows: cache.codex_source_rows.remove(&other),
            fork_rows: cache.codex_fork_rows.remove(&other),
            counted,
            other,
        };
        drop_codex_cache_path(cache, &fallback.other);
        fallback
    }

    pub(super) fn counts(&self, path: &str) -> bool {
        self.counted == path
    }

    /// Put the saved usage back unless the counted copy now has usage of its
    /// own. Returns a path to scan in a later refresh when neither copy does.
    pub(super) fn settle(
        self,
        cache: &mut CostUsageCache,
        counted_was_tried: bool,
    ) -> Option<String> {
        let counted = cache.files.get(&self.counted);
        let counted_has_usage = counted.is_some_and(|usage| !usage.codex_unresolved_fork_parent);
        if counted_has_usage {
            return None;
        }
        let Some(usage) = self.usage else {
            if counted.is_some() || !counted_was_tried {
                return None;
            }
            // The archive opened but could not be decoded to its end, so the
            // next refresh counts the plain copy.
            if let Some((zst_path, _)) = codex_rollout_source(Path::new(&self.counted))
                .filter(|(source, _)| source != Path::new(&self.counted))
            {
                remember_codex_archive_length(
                    &mut cache.codex_archive_lengths,
                    &self.counted,
                    &zst_path,
                    CodexMeasuredLength::Unreadable,
                );
            }
            return Some(self.other);
        };
        cache.files.remove(&self.counted);
        cache.codex_source_rows.remove(&self.counted);
        cache.codex_fork_rows.remove(&self.counted);
        cache.files.insert(self.other.clone(), usage);
        if let Some(rows) = self.source_rows {
            cache.codex_source_rows.insert(self.other.clone(), rows);
        }
        if let Some(rows) = self.fork_rows {
            cache.codex_fork_rows.insert(self.other, rows);
        }
        None
    }
}
