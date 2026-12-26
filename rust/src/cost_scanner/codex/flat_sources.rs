//! Codex rollouts outside the `YYYY/MM/DD` partitions: the `archived_sessions`
//! sibling of each sessions root (its flat files and its dated partitions) and
//! legacy `*.jsonl` files kept in a root, directly or in nested folders.
//!
//! Codex archives a thread by moving `sessions/YYYY/MM/DD/<rollout>.jsonl`
//! to the flat `<CODEX_HOME>/archived_sessions/<rollout>.jsonl` or into the
//! archive's own `YYYY/MM/DD` partition, and unarchiving moves it back under
//! the partition its name dates. Both are flat or archive-partition sources.
//! Upstream
//! lists both flat directories next to the date partitions
//! (`codexSessionsRoots`, `listCodexSessionFilesFlat`); without them an
//! archived thread dropped out of cost history.
//!
//! A move keeps the file's identity, so the cached usage follows the file to
//! its new path. It is neither read again nor dropped as missing, which
//! would pause a background scan.

use std::cell::RefCell;

use super::*;
use crate::core::{CodexArchiveState, codex_archive_state, codex_rollout_source};

/// Upstream `codexArchivedSessionsRoot`: only a root named `sessions` has an
/// `archived_sessions` sibling.
pub(super) fn codex_archived_sessions_dir(sessions_dir: &Path) -> Option<PathBuf> {
    let named_sessions = sessions_dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("sessions"));
    named_sessions
        .then(|| sessions_dir.parent())
        .flatten()
        .map(|home| home.join("archived_sessions"))
}

/// Every root that holds dated `YYYY/MM/DD` partitions: each sessions root and
/// its archive sibling.
pub(super) fn codex_dated_roots(sessions_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for sessions_dir in sessions_dirs {
        let candidates =
            std::iter::once(sessions_dir.clone()).chain(codex_archived_sessions_dir(sessions_dir));
        for root in candidates {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    roots
}

fn physical_key_text(path: &Path) -> String {
    let key = path.to_string_lossy().to_string();
    if cfg!(windows) {
        key.to_ascii_lowercase()
    } else {
        key
    }
}

/// The identity of a physical file, so two configured paths that reach the
/// same file (through a junction or symlink) compare equal. Falls back to the
/// configured path when the file cannot be resolved.
fn codex_physical_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    physical_key_text(&resolved)
}

/// Physical identity of the rollouts in one scan pass. A file is keyed by the
/// resolved path of its parent directory plus its own name. Each parent is
/// resolved once per pass, so a dated partition that is a junction into another
/// root's partition gives its files the same key as the real partition. A file
/// that is itself a link is resolved in full, so file links still dedupe.
#[derive(Default)]
pub(super) struct CodexPhysicalKeys {
    /// The resolved form of each parent directory, filled on first use.
    parents: RefCell<HashMap<PathBuf, PathBuf>>,
}

impl CodexPhysicalKeys {
    pub(super) fn key(&self, path: &Path) -> String {
        let is_link = fs::symlink_metadata(path).is_ok_and(|kind| kind.file_type().is_symlink());
        if let (false, Some(parent), Some(name)) = (is_link, path.parent(), path.file_name()) {
            return physical_key_text(&self.resolved_parent(parent).join(name));
        }
        codex_physical_key(path)
    }

    fn resolved_parent(&self, parent: &Path) -> PathBuf {
        if let Some(resolved) = self.parents.borrow().get(parent) {
            return resolved.clone();
        }
        let resolved = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        self.parents
            .borrow_mut()
            .insert(parent.to_path_buf(), resolved.clone());
        resolved
    }
}

/// Whether `path` is a legacy nested rollout under a root (not directly in
/// it, and not in a `YYYY` partition) and its name keeps it in the scan window.
pub(super) fn is_nested_legacy_codex_path_in_scan_window(
    path: &Path,
    sessions_dirs: &[PathBuf],
    range: &CostUsageDayRange,
) -> bool {
    codex_dated_roots(sessions_dirs).iter().any(|root| {
        let Ok(relative) = path.strip_prefix(root) else {
            return false;
        };
        let mut parts = relative.components();
        let Some(first) = parts.next() else {
            return false;
        };
        let year_partition = is_date_part(first.as_os_str(), 4);
        parts.next().is_some()
            && !year_partition
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
            && flat_name_in_scan_window(path, range)
    })
}

fn is_flat_dir_of(dir: &Path, sessions_dir: &Path) -> bool {
    dir == sessions_dir
        || codex_archived_sessions_dir(sessions_dir).is_some_and(|archive| archive == dir)
}

/// Every flat directory to list, each with the index of the sessions root
/// (Codex home) it belongs to: the root itself, then its archive.
fn codex_flat_dirs(sessions_dirs: &[PathBuf]) -> Vec<(PathBuf, usize)> {
    let mut dirs: Vec<(PathBuf, usize)> = Vec::new();
    for (home, sessions_dir) in sessions_dirs.iter().enumerate() {
        let candidates =
            std::iter::once(sessions_dir.clone()).chain(codex_archived_sessions_dir(sessions_dir));
        for dir in candidates {
            if dirs.iter().all(|(listed, _)| listed != &dir) {
                dirs.push((dir, home));
            }
        }
    }
    dirs
}

/// The Codex home a cached rollout belongs to: anywhere under its sessions
/// root, or directly inside its archive.
fn codex_home_of(path: &Path, sessions_dirs: &[PathBuf]) -> Option<usize> {
    sessions_dirs.iter().position(|root| {
        path.starts_with(root)
            || codex_archived_sessions_dir(root)
                .is_some_and(|archive| path.parent() == Some(archive.as_path()))
    })
}

fn flat_name_in_scan_window(path: &Path, range: &CostUsageDayRange) -> bool {
    path.file_name().is_none_or(|name| {
        JsonlScanner::codex_flat_name_in_range(
            &name.to_string_lossy(),
            &range.scan_since_key,
            &range.scan_until_key,
        )
    })
}

/// Whether `path` sits directly in a flat directory of a scanned home and
/// its name keeps it in the scan window.
pub(super) fn is_flat_codex_path_in_scan_window(
    path: &Path,
    sessions_dirs: &[PathBuf],
    range: &CostUsageDayRange,
) -> bool {
    path.parent().is_some_and(|parent| {
        sessions_dirs
            .iter()
            .any(|sessions_dir| is_flat_dir_of(parent, sessions_dir))
    }) && flat_name_in_scan_window(path, range)
}

/// Whether `part` is exactly `len` ASCII digits: a `YYYY`, `MM` or `DD`
/// component of a dated path, checked the way the dated walk checks years.
fn is_date_part(part: &std::ffi::OsStr, len: usize) -> bool {
    part.to_str()
        .is_some_and(|text| text.len() == len && text.bytes().all(|byte| byte.is_ascii_digit()))
}

/// `archive/YYYY/MM/DD/<name>`: a dated file in an archive's partitions.
fn is_archive_partition_path(path: &Path, sessions_dirs: &[PathBuf]) -> bool {
    sessions_dirs.iter().any(|sessions_dir| {
        codex_archived_sessions_dir(sessions_dir).is_some_and(|archive| {
            path.strip_prefix(&archive).is_ok_and(|relative| {
                let parts: Vec<&std::ffi::OsStr> = relative.iter().collect();
                matches!(parts.as_slice(), [year, month, day, _name]
                    if is_date_part(year, 4) && is_date_part(month, 2) && is_date_part(day, 2))
            })
        })
    })
}

/// Whether `path` is a cached rollout an unarchive can move back: a flat file
/// of a scanned home, or a dated file in an archive's partitions, and its name
/// keeps it in the scan window.
fn is_move_source_in_scan_window(
    path: &Path,
    sessions_dirs: &[PathBuf],
    range: &CostUsageDayRange,
) -> bool {
    is_flat_codex_path_in_scan_window(path, sessions_dirs, range)
        || (flat_name_in_scan_window(path, range) && is_archive_partition_path(path, sessions_dirs))
}

/// `sessions/YYYY/MM/DD/<name>` for a name starting `rollout-YYYY-MM-DD`:
/// the partition Codex unarchives the file into.
fn codex_partition_path(sessions_dir: &Path, name: &str) -> Option<PathBuf> {
    let stamp = name.strip_prefix("rollout-")?.get(..10)?;
    let day = CostUsageDayRange::parse_day_key(JsonlScanner::codex_filename_day_key(stamp)?)?;
    Some(
        sessions_dir
            .join(day.format("%Y").to_string())
            .join(day.format("%m").to_string())
            .join(day.format("%d").to_string())
            .join(name),
    )
}

fn rollout_file_name(path: &Path) -> Option<&str> {
    path.file_name()?
        .to_str()
        .filter(|name| name.starts_with("rollout-"))
}

/// Whether `twin` is a regular file and the same physical file as `path`.
fn is_same_physical_file(keys: &CodexPhysicalKeys, twin: &Path, path: &Path) -> bool {
    twin.is_file() && keys.key(twin) == keys.key(path)
}

fn current_identity(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    JsonlScanner::codex_file_identity(path, &metadata)
}

/// The flat rollouts one scan pass found.
pub(super) struct CodexFlatListing {
    /// In-window flat rollouts with their modification times.
    pub(super) files: Vec<(PathBuf, i64)>,
    /// Flat copies of a rollout whose dated twin exists. Only the twin is
    /// scanned, so one session is never counted twice.
    copies: Vec<String>,
    /// False when a flat directory that fed the cache could not be listed.
    pub(super) complete: bool,
}

impl CodexFlatListing {
    pub(super) fn read(
        sessions_dirs: &[PathBuf],
        range: &CostUsageDayRange,
        cache: &CostUsageCache,
        cancel: Option<&AtomicBool>,
    ) -> Self {
        let mut listing = Self {
            files: Vec::new(),
            copies: Vec::new(),
            complete: true,
        };
        let mut listed_physical: HashSet<String> = HashSet::new();
        let physical = CodexPhysicalKeys::default();
        for (dir, home) in codex_flat_dirs(sessions_dirs) {
            if is_cancelled(cancel) {
                listing.complete = false;
                break;
            }
            let Ok(mut paths) = JsonlScanner::list_codex_flat_session_files(
                &dir,
                &range.scan_since_key,
                &range.scan_until_key,
            ) else {
                // A missing archive in a reachable home only means nothing
                // was archived, or the archive was removed. An unreachable
                // home (offline drive, stopped WSL distro) that fed the cache
                // is a source failure.
                // A link whose target is missing is an unreachable source, not an
                // absent archive, so its cached history is not pruned.
                let dangling_link = !dir.exists() && fs::symlink_metadata(&dir).is_ok();
                let absent =
                    !dangling_link && !dir.exists() && dir.parent().is_some_and(Path::is_dir);
                if !absent && cache_has_codex_path_under(cache, &dir) {
                    listing.complete = false;
                }
                continue;
            };
            let sessions_dir = sessions_dirs.get(home);
            let is_archive = sessions_dir.is_some_and(|sessions_dir| dir != *sessions_dir);
            paths.extend(JsonlScanner::list_codex_legacy_session_files_recursive(
                &dir,
                &range.scan_since_key,
                &range.scan_until_key,
            ));
            if is_archive {
                paths.extend(
                    JsonlScanner::list_codex_session_files(
                        &dir,
                        &range.scan_since_key,
                        &range.scan_until_key,
                    )
                    .into_iter()
                    // A `.jsonl.zst`-only rollout lists under its plain path,
                    // which has no file of its own; the twin supplies it.
                    .filter(|path| {
                        codex_rollout_source(path).is_some_and(|(_, metadata)| metadata.is_file())
                    }),
                );
            }
            for path in paths {
                // A `.jsonl.zst`-only rollout lists under its plain path; the
                // twin supplies the metadata.
                let Some((path_source, metadata)) = codex_rollout_source(&path) else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                // One physical file reached through two configured paths is
                // listed once; the other path is a copy and leaves the cache.
                if !listed_physical.insert(physical.key(&path)) {
                    listing.copies.push(path.to_string_lossy().to_string());
                    continue;
                }
                // A dated partition under the archive is a copy when the same physical
                // file sits at the same relative path under any sessions root, so an
                // alias into another home counts once. A flat rollout is a copy when
                // its name dates a partition, in its own home or as the same file in
                // another.
                let in_archive_partition = is_archive && path.parent() != Some(dir.as_path());
                let has_dated_twin = if in_archive_partition {
                    path.strip_prefix(&dir).ok().is_some_and(|relative| {
                        sessions_dirs.iter().any(|sessions_dir| {
                            is_same_physical_file(&physical, &sessions_dir.join(relative), &path)
                        })
                    })
                } else {
                    let name = path.file_name().and_then(|name| name.to_str());
                    // The dated twin may itself be archived, leaving only its
                    // `.zst`; resolve the readable source before testing it.
                    let dated_source = |sessions_dir: &Path| -> Option<PathBuf> {
                        let twin = codex_partition_path(sessions_dir, name?)?;
                        let (source, metadata) = codex_rollout_source(&twin)?;
                        metadata.is_file().then_some(source)
                    };
                    let own_home_twin = sessions_dir
                        .zip(name)
                        .is_some_and(|(sessions_dir, _)| dated_source(sessions_dir).is_some());
                    own_home_twin
                        || sessions_dirs
                            .iter()
                            .filter_map(|sessions_dir| dated_source(sessions_dir))
                            .any(|twin| is_same_physical_file(&physical, &twin, &path_source))
                };
                if has_dated_twin {
                    listing.copies.push(path.to_string_lossy().to_string());
                } else {
                    let mtime_unix_ms = system_time_to_unix_ms(metadata.modified().ok());
                    listing.files.push((path, mtime_unix_ms));
                }
            }
        }
        listing
    }
}

/// Follow archive moves in the cache before discovery reads it. A flat or
/// archive-partition copy of a dated rollout is dropped, an archived rollout
/// takes over the cached usage of the dated file it was moved from, and an
/// unarchived one moves back. A move is matched by name within one Codex home and confirmed by
/// file identity, so a look-alike file is scanned as new instead.
pub(super) fn relocate_moved_codex_rollouts(
    cache: &mut CostUsageCache,
    sessions_dirs: &[PathBuf],
    listing: &CodexFlatListing,
    range: &CostUsageDayRange,
) {
    for copy in &listing.copies {
        drop_codex_cache_path(cache, copy);
    }
    follow_archived_rollouts(cache, sessions_dirs, listing);
    follow_unarchived_rollouts(cache, sessions_dirs, listing, range);
}

/// The Codex home an archive move belongs to: `codex_home_of`, extended to
/// the archive's dated partitions, so a rollout archived out of its partition
/// is matched with the cached file it came from.
fn codex_move_home_of(path: &Path, sessions_dirs: &[PathBuf]) -> Option<usize> {
    codex_home_of(path, sessions_dirs).or_else(|| {
        sessions_dirs.iter().position(|root| {
            codex_archived_sessions_dir(root).is_some_and(|archive| path.starts_with(archive))
        })
    })
}

/// Archive: a newly listed flat rollout whose same-named cached file in the
/// same home is gone took that file's place.
fn follow_archived_rollouts(
    cache: &mut CostUsageCache,
    sessions_dirs: &[PathBuf],
    listing: &CodexFlatListing,
) {
    let arrivals: Vec<(&Path, &str, usize)> = listing
        .files
        .iter()
        .filter(|(path, _)| !cache.files.contains_key(path.to_string_lossy().as_ref()))
        .filter_map(|(path, _)| {
            let name = rollout_file_name(path)?;
            Some((
                path.as_path(),
                name,
                codex_move_home_of(path, sessions_dirs)?,
            ))
        })
        .collect();
    if arrivals.is_empty() {
        return;
    }
    let names: HashSet<&str> = arrivals.iter().map(|(_, name, _)| *name).collect();
    let mut departed: HashMap<(usize, String), Vec<String>> = HashMap::new();
    for key in followed_codex_paths(cache) {
        let path = Path::new(key);
        let Some(name) = rollout_file_name(path).filter(|name| names.contains(name)) else {
            continue;
        };
        let Some(home) = codex_move_home_of(path, sessions_dirs) else {
            continue;
        };
        if !path.exists() {
            departed
                .entry((home, name.to_string()))
                .or_default()
                .push(key.clone());
        }
    }
    for (arrival, name, home) in arrivals {
        let Some(sources) = departed.get(&(home, name.to_string())) else {
            continue;
        };
        if let Some(source) = moved_from(cache, sources, current_identity(arrival).as_deref()) {
            move_codex_cache_path(cache, &source, &arrival.to_string_lossy());
        }
    }
}

/// Paths a move is followed for: cached logs, and logs that only the evidence
/// for a withheld fork still names.
fn followed_codex_paths(cache: &CostUsageCache) -> impl Iterator<Item = &String> {
    let uncached = cache
        .codex_withheld_lineage
        .keys()
        .filter(|path| !cache.files.contains_key(*path));
    cache.files.keys().chain(uncached)
}

/// The recorded identity of a followed path; `None` when the path is unknown.
fn recorded_identity<'a>(cache: &'a CostUsageCache, path: &str) -> Option<Option<&'a str>> {
    match cache.files.get(path) {
        Some(usage) => Some(usage.codex_file_identity.as_deref()),
        None => cache
            .codex_withheld_lineage
            .get(path)
            .map(|saved| saved.file_identity.as_deref()),
    }
}

/// The departed cache key an arrival was moved from: the only one whose
/// recorded identity matches the arrival; else, when none matches, the only
/// one recorded before identities were kept.
fn moved_from(
    cache: &CostUsageCache,
    departed: &[String],
    arrival_identity: Option<&str>,
) -> Option<String> {
    let recorded: Vec<(&String, Option<&str>)> = departed
        .iter()
        .filter_map(|key| Some((key, recorded_identity(cache, key)?)))
        .collect();
    let matching: Vec<&String> = recorded
        .iter()
        .filter(|(_, identity)| identity.is_some() && *identity == arrival_identity)
        .map(|(key, _)| *key)
        .collect();
    let unrecorded: Vec<&String> = recorded
        .iter()
        .filter(|(_, identity)| identity.is_none())
        .map(|(key, _)| *key)
        .collect();
    match (matching.as_slice(), unrecorded.as_slice()) {
        ([only], _) | ([], [only]) => Some((*only).clone()),
        _ => None,
    }
}

/// Unarchive: a cached flat or archive-partition rollout that is gone while the
/// dated file its name points to exists was moved back into its partition.
fn follow_unarchived_rollouts(
    cache: &mut CostUsageCache,
    sessions_dirs: &[PathBuf],
    listing: &CodexFlatListing,
    range: &CostUsageDayRange,
) {
    let listed: HashSet<&Path> = listing
        .files
        .iter()
        .map(|(path, _)| path.as_path())
        .collect();
    let returned: Vec<(String, PathBuf)> = followed_codex_paths(cache)
        .filter_map(|key| {
            let path = Path::new(key);
            if listed.contains(path) || !is_move_source_in_scan_window(path, sessions_dirs, range) {
                return None;
            }
            let sessions_dir = sessions_dirs.get(codex_move_home_of(path, sessions_dirs)?)?;
            let target = codex_partition_path(sessions_dir, rollout_file_name(path)?)?;
            (!path.exists() && target.is_file()).then(|| (key.clone(), target))
        })
        .collect();
    for (from, target) in returned {
        let to = target.to_string_lossy().to_string();
        if cache.files.contains_key(&to) {
            // The dated file is already counted; the flat entry is stale.
            drop_codex_cache_path(cache, &from);
            continue;
        }
        let recorded = recorded_identity(cache, &from).flatten();
        if recorded.is_none() || recorded == current_identity(&target).as_deref() {
            move_codex_cache_path(cache, &from, &to);
        }
    }
}

fn move_codex_cache_path(cache: &mut CostUsageCache, from: &str, to: &str) {
    if let Some(usage) = cache.files.remove(from) {
        cache.files.insert(to.to_string(), usage);
    }
    if let Some(rows) = cache.codex_source_rows.remove(from) {
        cache.codex_source_rows.insert(to.to_string(), rows);
    }
    if let Some(rows) = cache.codex_fork_rows.remove(from) {
        cache.codex_fork_rows.insert(to.to_string(), rows);
    }
    if cache.codex_withheld_forks.remove(from) {
        cache.codex_withheld_forks.insert(to.to_string());
    }
    if cache.codex_logs_to_reread.remove(from) {
        cache.codex_logs_to_reread.insert(to.to_string());
    }
    if let Some(lineage) = cache.codex_withheld_lineage.remove(from) {
        cache.codex_withheld_lineage.insert(to.to_string(), lineage);
    }
    if cache.codex_pending_paths.iter().any(|path| path == to) {
        cache.codex_pending_paths.retain(|path| path != from);
    } else {
        for path in &mut cache.codex_pending_paths {
            if path == from {
                *path = to.to_string();
            }
        }
    }
}

pub(super) fn drop_codex_cache_path(cache: &mut CostUsageCache, path: &str) {
    cache.files.remove(path);
    cache.codex_source_rows.remove(path);
    cache.codex_fork_rows.remove(path);
    cache.codex_withheld_forks.remove(path);
    cache.codex_logs_to_reread.remove(path);
    cache.codex_withheld_lineage.remove(path);
    cache.codex_pending_paths.retain(|pending| pending != path);
}

/// Earliest day of a retained archived rollout: a cached entry whose marker is
/// set, or whose plain file is gone while its `.jsonl.zst` twin exists. The live
/// check covers the first refresh after an archive, whose window is chosen
/// before that refresh sets the marker. This only
/// widens the all-available window. Days before 1970 are stray names, not
/// sessions, as in `earliest_flat_codex_day`.
pub(super) fn earliest_archived_codex_day(cache: &CostUsageCache) -> Option<NaiveDate> {
    let floor = NaiveDate::from_ymd_opt(1970, 1, 1)?;
    cache
        .files
        .iter()
        .filter(|(path, usage)| {
            usage.codex_archived == Some(true)
                || codex_archive_state(Path::new(path)) == CodexArchiveState::Archived
        })
        .filter_map(|(path, _)| {
            let name = Path::new(path).file_name()?.to_string_lossy().into_owned();
            CostUsageDayRange::parse_day_key(JsonlScanner::codex_filename_day_key(&name)?)
        })
        .filter(|day| *day >= floor)
        .min()
}

/// The oldest day a flat rollout name carries, so an all-available window
/// also reaches archived history older than the first date partition. Days
/// before 1970 are stray names, not sessions.
pub(super) fn earliest_flat_codex_day(sessions_dirs: &[PathBuf]) -> Option<NaiveDate> {
    codex_flat_dirs(sessions_dirs)
        .iter()
        .filter_map(|(dir, _)| {
            JsonlScanner::list_codex_flat_session_files(dir, "1970-01-01", "9999-12-31").ok()
        })
        .flatten()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            CostUsageDayRange::parse_day_key(JsonlScanner::codex_filename_day_key(&name)?)
        })
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{CodexLogLineage, CodexSourceRowCache};

    fn usage(identity: Option<&str>) -> CostUsageFileUsage {
        CostUsageFileUsage {
            mtime_unix_ms: 0,
            size: 100,
            codex_file_identity: identity.map(str::to_string),
            days: HashMap::new(),
            parsed_bytes: Some(100),
            codex_scan_target_size: None,
            last_model: None,
            last_totals: None,
            codex_token_timestamps_monotonic: Some(true),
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

    fn cache_with(entries: &[(&str, Option<&str>)]) -> CostUsageCache {
        CostUsageCache {
            files: entries
                .iter()
                .map(|(key, identity)| ((*key).to_string(), usage(*identity)))
                .collect(),
            ..CostUsageCache::default()
        }
    }

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| (*key).to_string()).collect()
    }

    #[test]
    fn a_move_is_confirmed_by_file_identity() {
        let cache = cache_with(&[("a", Some("7:1")), ("b", Some("7:2")), ("c", None)]);
        let departed = keys(&["a", "b", "c"]);
        assert_eq!(
            moved_from(&cache, &departed, Some("7:2")),
            Some("b".to_string())
        );
        // With no identity match, only an entry cached before identities were
        // recorded can be the source.
        assert_eq!(
            moved_from(&cache, &departed, Some("7:9")),
            Some("c".to_string())
        );
        assert_eq!(moved_from(&cache, &keys(&["a", "b"]), Some("7:9")), None);

        let unrecorded = cache_with(&[("a", None), ("b", None)]);
        assert_eq!(
            moved_from(&unrecorded, &keys(&["a", "b"]), Some("7:1")),
            None,
            "two unrecorded sources are ambiguous"
        );
        assert_eq!(
            moved_from(&unrecorded, &keys(&["a", "gone"]), None),
            Some("a".to_string()),
            "keys no longer cached are ignored"
        );
    }

    #[test]
    fn moving_a_cache_path_carries_its_rows_and_pending_entry() {
        let mut cache = cache_with(&[("from", Some("1:1"))]);
        cache.codex_source_rows.insert(
            "from".to_string(),
            CodexSourceRowCache {
                file_identity: "1:1".to_string(),
                size: 100,
                mtime_unix_ms: 0,
                prefix_hash: 0,
                rows: Vec::new(),
                scan_since_key: None,
                scan_until_key: None,
            },
        );
        cache.codex_fork_rows.insert("from".to_string(), Vec::new());
        cache.codex_pending_paths = keys(&["from", "other"]);
        cache.codex_withheld_forks.insert("from".to_string());
        cache.codex_logs_to_reread.insert("from".to_string());
        cache
            .codex_withheld_lineage
            .insert("from".to_string(), CodexLogLineage::default());

        move_codex_cache_path(&mut cache, "from", "to");

        assert!(cache.files.contains_key("to") && !cache.files.contains_key("from"));
        assert!(cache.codex_source_rows.contains_key("to"));
        assert!(!cache.codex_source_rows.contains_key("from"));
        assert!(cache.codex_fork_rows.contains_key("to"));
        assert!(!cache.codex_fork_rows.contains_key("from"));
        assert_eq!(cache.codex_pending_paths, keys(&["to", "other"]));
        assert!(cache.codex_withheld_forks.iter().eq(["to"]));
        assert!(cache.codex_logs_to_reread.iter().eq(["to"]));
        assert!(cache.codex_withheld_lineage.keys().eq(["to"]));

        let mut queued = cache_with(&[("from", None)]);
        queued.codex_pending_paths = keys(&["from", "to"]);
        move_codex_cache_path(&mut queued, "from", "to");
        assert_eq!(queued.codex_pending_paths, keys(&["to"]));

        drop_codex_cache_path(&mut cache, "to");
        assert!(cache.files.is_empty() && cache.codex_source_rows.is_empty());
        assert!(cache.codex_fork_rows.is_empty());
        assert!(cache.codex_withheld_forks.is_empty());
        assert!(cache.codex_logs_to_reread.is_empty());
        assert!(cache.codex_withheld_lineage.is_empty());
        assert_eq!(cache.codex_pending_paths, keys(&["other"]));
    }

    #[test]
    fn rollout_names_map_to_their_partition_and_archive() {
        let home = PathBuf::from("codex-home");
        let sessions = home.join("sessions");
        let name = "rollout-2025-10-03T10-00-00-0199a213.jsonl";
        assert_eq!(
            codex_partition_path(&sessions, name),
            Some(sessions.join("2025").join("10").join("03").join(name))
        );
        assert_eq!(
            codex_partition_path(&sessions, "imported-session.jsonl"),
            None
        );
        assert_eq!(
            codex_partition_path(&sessions, "rollout-2025-13-03T10-00-00-x.jsonl"),
            None
        );

        assert_eq!(
            codex_archived_sessions_dir(&sessions),
            Some(home.join("archived_sessions"))
        );
        assert_eq!(
            codex_archived_sessions_dir(&home.join("Sessions")),
            Some(home.join("archived_sessions"))
        );
        assert_eq!(codex_archived_sessions_dir(&home.join("custom-root")), None);
    }

    #[test]
    fn a_cached_rollout_belongs_to_one_codex_home() {
        let home_a = PathBuf::from("home-a");
        let home_b = PathBuf::from("home-b");
        let dirs = vec![home_a.join("sessions"), home_b.join("sessions")];
        let dated = dirs[0].join("2025").join("10").join("03").join("x.jsonl");
        let archived = home_b.join("archived_sessions").join("x.jsonl");
        let nested = home_b
            .join("archived_sessions")
            .join("nested")
            .join("x.jsonl");

        assert_eq!(codex_home_of(&dated, &dirs), Some(0));
        assert_eq!(codex_home_of(&archived, &dirs), Some(1));
        assert_eq!(codex_home_of(&nested, &dirs), None);
        assert_eq!(
            codex_flat_dirs(&dirs),
            vec![
                (dirs[0].clone(), 0),
                (home_a.join("archived_sessions"), 0),
                (dirs[1].clone(), 1),
                (home_b.join("archived_sessions"), 1),
            ]
        );

        let range = CostUsageDayRange::new(
            NaiveDate::from_ymd_opt(2025, 10, 2).unwrap(),
            NaiveDate::from_ymd_opt(2025, 10, 4).unwrap(),
        );
        let flat = |name: &str| home_b.join("archived_sessions").join(name);
        assert!(is_flat_codex_path_in_scan_window(
            &flat("rollout-2025-10-05T10-00-00-x.jsonl"),
            &dirs,
            &range
        ));
        assert!(!is_flat_codex_path_in_scan_window(
            &flat("rollout-2025-10-06T10-00-00-x.jsonl"),
            &dirs,
            &range
        ));
        assert!(is_flat_codex_path_in_scan_window(
            &dirs[0].join("legacy.jsonl"),
            &dirs,
            &range
        ));
        assert!(!is_flat_codex_path_in_scan_window(&dated, &dirs, &range));
        assert!(!is_flat_codex_path_in_scan_window(&nested, &dirs, &range));
    }
}
