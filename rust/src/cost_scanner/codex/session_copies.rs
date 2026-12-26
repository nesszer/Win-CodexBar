//! Copies of one session log.
//!
//! Two files can hold the same log: one repeats the other byte for byte, or
//! stops earlier. The longest one says everything, so it alone is counted and
//! owns the session. Logs that claim one session but say different things are
//! left to the lineage planner, which fails closed on them.

use std::io::{BufRead, Read, Seek, SeekFrom};

use super::*;
use crate::core::{
    CodexArchiveState, CodexLogStamp, CodexSessionCopy, codex_archive_state, open_codex_rollout,
};

/// Bytes checked at the end of the shorter log before the full comparison, so
/// logs that part ways late are told apart without reading them whole.
const TAIL_PROBE_BYTES: u64 = 4096;

fn log_stamp(path: &Path) -> Option<CodexLogStamp> {
    let (source, metadata) = codex_rollout_source(path)?;
    Some(CodexLogStamp {
        size: file_len_i64(&metadata),
        mtime_unix_ms: system_time_to_unix_ms(metadata.modified().ok()),
        file_identity: JsonlScanner::codex_file_identity(&source, &metadata),
    })
}

fn is_plain(path: &str) -> bool {
    codex_archive_state(Path::new(path)) == CodexArchiveState::NotArchived
}

/// Whether a log measured as `now` still starts with what it said at `then`.
/// Codex only appends to a log.
fn continues(now: &CodexLogStamp, then: &CodexLogStamp) -> bool {
    now == then
        || (now.file_identity.is_some()
            && now.file_identity == then.file_identity
            && now.size > then.size)
}

/// Take copies proven by an earlier scan out of `candidates` and `pending`
/// while the proof holds. Every other proof is forgotten.
pub(super) fn skip_known_codex_session_copies(
    cache: &mut CostUsageCache,
    candidates: &mut Vec<CodexScanCandidate>,
    pending: &mut Vec<String>,
    can_drop_missing: bool,
) {
    if cache.codex_session_copies.is_empty() {
        return;
    }
    let known = std::mem::take(&mut cache.codex_session_copies);
    let queued: HashSet<String> = candidates
        .iter()
        .map(|candidate| candidate.path.to_string_lossy().to_string())
        .collect();
    let mut held = std::collections::BTreeMap::new();
    for (path, copy) in &known {
        let keeper = &copy.copy_of;
        let keeper_is_counted = !known.contains_key(keeper)
            && (cache.files.contains_key(keeper) || queued.contains(keeper));
        if !keeper_is_counted || log_stamp(Path::new(path)).as_ref() != Some(&copy.stamp) {
            continue;
        }
        let holds = match log_stamp(Path::new(keeper)) {
            Some(now) => continues(&now, &copy.copy_of_stamp),
            // The counted log is gone. A refresh that may drop missing logs
            // counts the copy in its place; any other scan keeps the cached
            // usage until then.
            None if can_drop_missing && !codex_cache_path_present(keeper) => {
                drop_codex_cache_path(cache, keeper);
                pending.retain(|pending| pending != keeper);
                false
            }
            None => cache.files.contains_key(keeper),
        };
        if holds {
            held.insert(path.clone(), copy.clone());
        }
    }
    candidates.retain(|candidate| !held.contains_key(candidate.path.to_string_lossy().as_ref()));
    pending.retain(|path| !held.contains_key(path));
    cache.codex_session_copies = held;
}

/// One log that claims a session.
struct Claim {
    path: String,
    cached: bool,
}

/// Find logs that only repeat another log of their session, and leave them out
/// of the queue and the cache. Returns whether the saved totals counted a
/// session twice. Nothing changes when the scan is cancelled.
pub(super) fn drop_codex_session_copies(
    cache: &mut CostUsageCache,
    work_queue: &mut Vec<CodexPreparedCandidate>,
    pending: &mut Vec<String>,
    mut byte_budget: i64,
    cancel: Option<&AtomicBool>,
    stats: &mut CostScanStats,
) -> bool {
    let mut proven: Vec<(String, CodexSessionCopy)> = Vec::new();
    for claims in contested_sessions(cache, work_queue) {
        let mut distinct: Vec<Claim> = Vec::new();
        'claims: for current in claims {
            let mut index = 0;
            while index < distinct.len() && byte_budget > 0 {
                let other = &distinct[index];
                let comparison = compare_logs(&current.path, &other.path, cancel);
                byte_budget = byte_budget.saturating_sub_unsigned(comparison.bytes_read);
                stats.codex_bytes_read =
                    stats.codex_bytes_read.saturating_add(comparison.bytes_read);
                let Some((relation, current_stamp, other_stamp)) = comparison.relation else {
                    index += 1;
                    continue;
                };
                // Of two equal logs the one still in its plain form stays, then
                // the cached one, then the first path.
                let current_is_copy = relation
                    .then_with(|| is_plain(&current.path).cmp(&is_plain(&other.path)))
                    .then_with(|| current.cached.cmp(&other.cached))
                    .then_with(|| other.path.cmp(&current.path))
                    .is_lt();
                if current_is_copy {
                    let copy = CodexSessionCopy {
                        copy_of: other.path.clone(),
                        stamp: current_stamp,
                        copy_of_stamp: other_stamp,
                    };
                    proven.push((current.path, copy));
                    continue 'claims;
                }
                let copy = CodexSessionCopy {
                    copy_of: current.path.clone(),
                    stamp: other_stamp,
                    copy_of_stamp: current_stamp,
                };
                proven.push((distinct.remove(index).path, copy));
            }
            distinct.push(current);
        }
    }
    if proven.is_empty() || is_cancelled(cancel) {
        return false;
    }
    let counted_twice = proven.iter().any(|(path, copy)| {
        cache.files.contains_key(path) && cache.files.contains_key(&copy.copy_of)
    });
    for (path, copy) in proven {
        drop_codex_cache_path(cache, &path);
        pending.retain(|pending| pending != &path);
        work_queue.retain(|candidate| candidate.path.to_string_lossy() != path.as_str());
        cache.codex_session_copies.insert(path, copy);
    }
    counted_twice
}

/// The logs of every session that more than one cached or queued log claims.
fn contested_sessions(
    cache: &CostUsageCache,
    work_queue: &[CodexPreparedCandidate],
) -> Vec<Vec<Claim>> {
    let queued: HashMap<String, Option<&str>> = work_queue
        .iter()
        .map(|candidate| {
            (
                candidate.path.to_string_lossy().to_string(),
                candidate.session_metadata.session_id.as_deref(),
            )
        })
        .collect();
    let mut sessions: std::collections::BTreeMap<&str, Vec<Claim>> =
        std::collections::BTreeMap::new();
    // What a queued log says now replaces what its cached entry says.
    let cached = cache
        .files
        .iter()
        .filter(|(path, _)| !queued.contains_key(*path))
        .map(|(path, usage)| (path, usage.codex_session_id.as_deref()));
    for (path, session_id) in cached.chain(queued.iter().map(|(path, id)| (path, *id))) {
        if let Some(session_id) = session_id {
            sessions.entry(session_id).or_default().push(Claim {
                path: path.clone(),
                cached: cache.files.contains_key(path),
            });
        }
    }
    sessions
        .into_values()
        .filter(|claims| claims.len() > 1)
        .map(|mut claims| {
            claims.sort_by(|lhs, rhs| lhs.path.cmp(&rhs.path));
            claims
        })
        .collect()
}

#[derive(Default)]
struct LogComparison {
    /// `Less` when the first log is a shorter copy of the second, `Greater` the
    /// other way round, `Equal` when both say the same. `None` when they differ
    /// or it cannot be told.
    relation: Option<(std::cmp::Ordering, CodexLogStamp, CodexLogStamp)>,
    bytes_read: u64,
}

fn compare_logs(lhs: &str, rhs: &str, cancel: Option<&AtomicBool>) -> LogComparison {
    let mut comparison = LogComparison::default();
    let (lhs, rhs) = (Path::new(lhs), Path::new(rhs));
    // Measured before reading, so a later change is noticed by the next scan.
    let (Some(lhs_stamp), Some(rhs_stamp)) = (log_stamp(lhs), log_stamp(rhs)) else {
        return comparison;
    };
    if plain_tails_differ(lhs, rhs) {
        return comparison;
    }
    comparison.relation = compare_content(lhs, rhs, cancel, &mut comparison.bytes_read)
        .ok()
        .flatten()
        .map(|relation| (relation, lhs_stamp, rhs_stamp));
    comparison
}

/// Whether two plain logs differ just before the shorter one ends.
fn plain_tails_differ(lhs: &Path, rhs: &Path) -> bool {
    let probe = || -> std::io::Result<bool> {
        let (mut lhs, mut rhs) = (fs::File::open(lhs)?, fs::File::open(rhs)?);
        let shorter = lhs.metadata()?.len().min(rhs.metadata()?.len());
        let start = shorter.saturating_sub(TAIL_PROBE_BYTES);
        let mut tails = [Vec::new(), Vec::new()];
        for (file, tail) in [&mut lhs, &mut rhs].into_iter().zip(&mut tails) {
            file.seek(SeekFrom::Start(start))?;
            file.take(shorter - start).read_to_end(tail)?;
        }
        Ok(tails[0] != tails[1])
    };
    probe().unwrap_or(false)
}

fn compare_content(
    lhs: &Path,
    rhs: &Path,
    cancel: Option<&AtomicBool>,
    bytes_read: &mut u64,
) -> std::io::Result<Option<std::cmp::Ordering>> {
    let (mut lhs, mut rhs) = (open_codex_rollout(lhs)?, open_codex_rollout(rhs)?);
    loop {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        let (left, right) = (lhs.fill_buf()?, rhs.fill_buf()?);
        let shared = left.len().min(right.len());
        if shared == 0 {
            let relation = left.len().cmp(&right.len());
            // A log cut at the decoding limit did not really end there.
            let cut = lhs.truncated() || rhs.truncated();
            return Ok((!cut).then_some(relation));
        }
        if left[..shared] != right[..shared] {
            return Ok(None);
        }
        lhs.consume(shared);
        rhs.consume(shared);
        *bytes_read = bytes_read.saturating_add(shared as u64 * 2);
    }
}
