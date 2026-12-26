//! Copies of one session log.
//!
//! Two files can hold the same log: one repeats the other byte for byte, or
//! stops earlier. The longest one says everything, so it alone is counted and
//! owns the session. Logs that claim one session but say different things all
//! stay: each is counted, and the lineage planner withholds the session's forks.

use std::io::{BufRead, Read, Seek, SeekFrom};

use super::*;
use crate::core::{
    CodexArchiveState, CodexDifferentLogs, CodexLogStamp, CodexRolloutReader, CodexSessionCopy,
    codex_archive_state, open_codex_rollout,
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
/// Codex only appends to a log, so the same file at a larger size is taken to
/// have kept its start. A replaced or shortened log is compared again.
fn continues(now: &CodexLogStamp, then: &CodexLogStamp) -> bool {
    now == then
        || (now.file_identity.is_some()
            && now.file_identity == then.file_identity
            && now.size > then.size)
}

/// What one scan looks at.
pub(super) struct CodexCopyScope<'a> {
    pub(super) planner: &'a CodexLineagePlanner,
    pub(super) window: &'a CodexScanWindow<'a>,
    pub(super) range: &'a CostUsageDayRange,
}

impl CodexCopyScope<'_> {
    fn contains(&self, path: &str) -> bool {
        self.window.contains(Path::new(path))
    }

    /// Whether this scan cannot bring a cached log up to date. Discovery only
    /// looks inside the window, so a log outside it that has changed or gone
    /// since it was read stays as it is until a wider scan.
    fn leaves_outdated(&self, cache: &CostUsageCache, path: &str) -> bool {
        !self.contains(path)
            && cache.files.contains_key(path)
            && (!codex_cache_path_present(path)
                || !cached_codex_file_is_complete_for_range(cache, self.planner, path, self.range))
    }
}

/// Take copies proven by an earlier scan out of `candidates` and `pending`
/// while the proof holds. Every other proof is forgotten.
pub(super) fn skip_known_codex_session_copies(
    cache: &mut CostUsageCache,
    candidates: &mut Vec<CodexScanCandidate>,
    pending: &mut Vec<String>,
    scope: &CodexCopyScope,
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
        // The copy is compared again, which leaves the outdated log out.
        if scope.contains(path) && scope.leaves_outdated(cache, keeper) {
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

/// What one pass learned about logs that share a session.
#[derive(Default)]
pub(super) struct CodexSessionCopyPass {
    /// The saved report counts usage that is left out from here on.
    pub(super) report_is_wrong: bool,
    /// A verdict was saved, so the next pass has less to compare.
    pub(super) made_progress: bool,
    /// Bytes read for saved verdicts. They count against the refresh budget.
    pub(super) settled_bytes: i64,
    /// Logs the byte budget left uncompared. They must stay pending.
    pub(super) uncompared: Vec<String>,
}

/// Find logs that only repeat another log of their session, and leave them out
/// of the queue and the cache. Nothing changes when the scan is cancelled.
///
/// Cached logs outside the window that this makes wrong are forgotten, as if
/// only this window had ever been scanned. A wider scan reads them again.
pub(super) fn drop_codex_session_copies(
    cache: &mut CostUsageCache,
    work_queue: &mut Vec<CodexPreparedCandidate>,
    pending: &mut Vec<String>,
    scope: &CodexCopyScope,
    mut byte_budget: i64,
    cancel: Option<&AtomicBool>,
    stats: &mut CostScanStats,
) -> CodexSessionCopyPass {
    let mut pass = CodexSessionCopyPass::default();
    let mut proven: Vec<(String, CodexSessionCopy)> = Vec::new();
    let mut different: Vec<CodexDifferentLogs> = Vec::new();
    // Sessions whose counted log was a shorter copy or is forgotten.
    let mut extended = HashSet::new();
    let mut outdated: Vec<String> = Vec::new();
    for (session_id, mut claims) in contested_sessions(cache, work_queue) {
        if claims.iter().any(|claim| scope.contains(&claim.path)) {
            claims.retain(|claim| {
                let keep = !scope.leaves_outdated(cache, &claim.path);
                if !keep {
                    outdated.push(claim.path.clone());
                    extended.insert(session_id.clone());
                }
                keep
            });
        }
        let mut distinct: Vec<Claim> = Vec::new();
        'claims: for current in claims {
            let mut index = 0;
            while index < distinct.len() {
                let other = &distinct[index];
                if let Some(known) = known_difference(cache, &current.path, &other.path) {
                    different.push(known);
                    index += 1;
                    continue;
                }
                if byte_budget <= 0 {
                    if current.cached && !scope.contains(&current.path) {
                        // No later scan of this window would compare it.
                        extended.insert(session_id.clone());
                        outdated.push(current.path);
                    } else {
                        pass.uncompared.push(current.path);
                    }
                    continue 'claims;
                }
                let comparison = compare_logs(&current.path, &other.path, cancel);
                stats.codex_bytes_read =
                    stats.codex_bytes_read.saturating_add(comparison.bytes_read);
                let Some((relation, current_stamp, other_stamp)) = comparison.verdict else {
                    index += 1;
                    continue;
                };
                // Only a saved verdict uses up the budget. A comparison that a
                // read error ended is repeated and must not starve the others.
                byte_budget = byte_budget.saturating_sub_unsigned(comparison.bytes_read);
                pass.settled_bytes = pass
                    .settled_bytes
                    .saturating_add_unsigned(comparison.bytes_read);
                let LogRelation::Copy(length) = relation else {
                    different.push(CodexDifferentLogs {
                        paths: [current.path.clone(), other.path.clone()],
                        stamps: [current_stamp, other_stamp],
                        damaged: matches!(relation, LogRelation::Damaged),
                    });
                    pass.made_progress = true;
                    index += 1;
                    continue;
                };
                // Of two equal logs the one still in its plain form stays, then
                // the cached one, then the first path.
                let current_is_copy = length
                    .then_with(|| is_plain(&current.path).cmp(&is_plain(&other.path)))
                    .then_with(|| current.cached.cmp(&other.cached))
                    .then_with(|| other.path.cmp(&current.path))
                    .is_lt();
                let shorter_was_counted = match length {
                    std::cmp::Ordering::Less => current.cached,
                    std::cmp::Ordering::Equal => false,
                    std::cmp::Ordering::Greater => other.cached,
                };
                if shorter_was_counted {
                    extended.insert(session_id.clone());
                }
                if current_is_copy {
                    let copy = CodexSessionCopy {
                        copy_of: other.path.clone(),
                        stamp: current_stamp,
                        copy_of_stamp: other_stamp,
                    };
                    proven.push((current.path, copy));
                    continue 'claims;
                }
                let displaced = distinct.remove(index).path;
                // Copies of the displaced log are copies of the longer one too.
                for (_, copy) in &mut proven {
                    if copy.copy_of == displaced {
                        copy.copy_of.clone_from(&current.path);
                        copy.copy_of_stamp = current_stamp.clone();
                    }
                }
                let copy = CodexSessionCopy {
                    copy_of: current.path.clone(),
                    stamp: other_stamp,
                    copy_of_stamp: current_stamp,
                };
                proven.push((displaced, copy));
            }
            distinct.push(current);
        }
    }
    if is_cancelled(cancel) {
        return CodexSessionCopyPass::default();
    }
    cache.codex_different_logs = different;
    pass.made_progress |= !proven.is_empty();
    pass.report_is_wrong = proven.iter().any(|(path, copy)| {
        cache.files.contains_key(path) && cache.files.contains_key(&copy.copy_of)
    });
    let left_out: HashSet<&str> = proven
        .iter()
        .map(|(path, _)| path.as_str())
        .chain(pass.uncompared.iter().map(String::as_str))
        .collect();
    work_queue.retain(|candidate| !left_out.contains(candidate.path.to_string_lossy().as_ref()));
    pass.report_is_wrong |= !outdated.is_empty();
    for path in outdated {
        forget_log(cache, pending, &path);
    }
    for (path, copy) in proven {
        forget_log(cache, pending, &path);
        cache.codex_session_copies.insert(path, copy);
    }
    reread_forks_of(cache, &extended, work_queue, pending, scope);
    pass
}

fn forget_log(cache: &mut CostUsageCache, pending: &mut Vec<String>, path: &str) {
    drop_codex_cache_path(cache, path);
    pending.retain(|pending| pending != path);
}

/// Read the cached forks of `sessions` again. Their baseline came from a log
/// that stopped early. A fork this scan cannot read, because it is outside the
/// window or its log is gone, is forgotten instead.
fn reread_forks_of(
    cache: &mut CostUsageCache,
    sessions: &HashSet<String>,
    work_queue: &mut Vec<CodexPreparedCandidate>,
    pending: &mut Vec<String>,
    scope: &CodexCopyScope,
) {
    if sessions.is_empty() {
        return;
    }
    let (readable, unreadable): (Vec<String>, Vec<String>) = cache
        .files
        .iter()
        .filter(|(_, usage)| {
            codex_parent_session(usage).is_some_and(|parent| sessions.contains(parent))
        })
        .map(|(path, _)| path.clone())
        .partition(|path| scope.contains(path) && codex_cache_path_present(path));
    for path in &unreadable {
        forget_log(cache, pending, path);
    }
    invalidate_codex_unsafe_lineage(cache, &readable);
    for path in &readable {
        queue_log(work_queue, path);
    }
}

fn queue_log(work_queue: &mut Vec<CodexPreparedCandidate>, path: &str) {
    let path = PathBuf::from(path);
    if work_queue.iter().any(|candidate| candidate.path == path) {
        return;
    }
    work_queue.push(CodexPreparedCandidate {
        session_metadata: JsonlScanner::read_codex_session_metadata(&path).unwrap_or_default(),
        path,
        lineage_gate: CodexLineageGate::Eligible,
        parent_owner_expected: false,
    });
}

/// The saved verdict that two logs differ, while it still holds. Appending to
/// either log cannot make them equal again, but it can complete a damaged one.
fn known_difference(cache: &CostUsageCache, lhs: &str, rhs: &str) -> Option<CodexDifferentLogs> {
    cache
        .codex_different_logs
        .iter()
        .find(|known| {
            let [first, second] = &known.paths;
            (first == lhs && second == rhs) || (first == rhs && second == lhs)
        })
        .filter(|known| {
            known.paths.iter().zip(&known.stamps).all(|(path, then)| {
                log_stamp(Path::new(path)).is_some_and(|now| {
                    if known.damaged {
                        now == *then
                    } else {
                        continues(&now, then)
                    }
                })
            })
        })
        .cloned()
}

/// The logs of every session that more than one cached or queued log claims.
fn contested_sessions(
    cache: &CostUsageCache,
    work_queue: &[CodexPreparedCandidate],
) -> Vec<(String, Vec<Claim>)> {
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
        .into_iter()
        .filter(|(_, claims)| claims.len() > 1)
        .map(|(session_id, mut claims)| {
            // Counted logs come first, so a log the budget leaves uncompared is
            // one that is not counted yet.
            claims.sort_by(|lhs, rhs| {
                rhs.cached
                    .cmp(&lhs.cached)
                    .then_with(|| lhs.path.cmp(&rhs.path))
            });
            (session_id.to_string(), claims)
        })
        .collect()
}

enum LogRelation {
    /// `Less` when the first log is a shorter copy of the second, `Greater` the
    /// other way round, `Equal` when both say the same.
    Copy(std::cmp::Ordering),
    /// The logs differ, or one is cut at the decoding limit before they do.
    Different,
    /// The logs agree until an archive that cannot be decoded further.
    Damaged,
}

#[derive(Default)]
struct LogComparison {
    /// `None` when a log could not be read, the scan was cancelled, or a cheap
    /// look at the ends already showed a difference.
    verdict: Option<(LogRelation, CodexLogStamp, CodexLogStamp)>,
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
    comparison.verdict = compare_content(lhs, rhs, cancel, &mut comparison.bytes_read)
        .or_else(|error| {
            if is_decoding_failure(&error) {
                Ok(Some(LogRelation::Damaged))
            } else {
                Err(error)
            }
        })
        .ok()
        .flatten()
        .map(|relation| (relation, lhs_stamp, rhs_stamp));
    comparison
}

/// Whether an archive's content is broken. A failed disk read may work next
/// time, so it does not count.
fn is_decoding_failure(error: &std::io::Error) -> bool {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = cause {
        let io_error = current.downcast_ref::<std::io::Error>();
        if io_error.is_some_and(|error| error.raw_os_error().is_some()) {
            return false;
        }
        cause = current.source();
    }
    true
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

/// Read the rest of an archive, so damage further on is found.
fn drain_archive(
    log: &mut CodexRolloutReader,
    cancel: Option<&AtomicBool>,
    bytes_read: &mut u64,
) -> std::io::Result<()> {
    if matches!(log, CodexRolloutReader::Plain(_)) {
        return Ok(());
    }
    while !is_cancelled(cancel) {
        let length = log.fill_buf()?.len();
        if length == 0 {
            break;
        }
        log.consume(length);
        *bytes_read = bytes_read.saturating_add(length as u64);
    }
    Ok(())
}

fn compare_content(
    lhs: &Path,
    rhs: &Path,
    cancel: Option<&AtomicBool>,
    bytes_read: &mut u64,
) -> std::io::Result<Option<LogRelation>> {
    let (mut lhs, mut rhs) = (open_codex_rollout(lhs)?, open_codex_rollout(rhs)?);
    loop {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        let (left, right) = (lhs.fill_buf()?, rhs.fill_buf()?);
        let shared = left.len().min(right.len());
        if shared == 0 {
            let relation = LogRelation::Copy(left.len().cmp(&right.len()));
            // A longer archive that breaks off later must not replace a log
            // that can be read.
            drain_archive(&mut lhs, cancel, bytes_read)?;
            drain_archive(&mut rhs, cancel, bytes_read)?;
            if is_cancelled(cancel) {
                return Ok(None);
            }
            // A log cut at the decoding limit did not really end there.
            let cut = lhs.truncated() || rhs.truncated();
            return Ok(Some(if cut {
                LogRelation::Different
            } else {
                relation
            }));
        }
        if left[..shared] != right[..shared] {
            return Ok(Some(LogRelation::Different));
        }
        lhs.consume(shared);
        rhs.consume(shared);
        *bytes_read = bytes_read.saturating_add(shared as u64 * 2);
    }
}
