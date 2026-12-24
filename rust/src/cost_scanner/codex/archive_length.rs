//! Measured lengths of archived rollouts, remembered so an unchanged archive is
//! decoded once to learn whether it grew.

use super::*;
use crate::core::{CodexArchiveLength, CodexMeasuredLength};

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
