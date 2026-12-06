//! Per-home scope of the Codex cost cache (upstream #4773).
//!
//! Each Codex home (`CODEX_HOME`, or the default `~/.codex`) keeps its own cache
//! artifact, so switching homes neither discards nor mixes another home's
//! coverage and catch-up progress. The pre-scoping `codex-v1.json` is only a
//! migration source: it is read, never edited, and each home adopts just the
//! entries whose files sit under its own sessions root. A small sidecar beside
//! each per-home artifact records the home path, a legacy stamp the home declined,
//! and when the home folder was first seen missing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::codex_sessions::codex_sessions_dir_candidates;

/// A per-home artifact is removed once its home folder has been missing this long.
/// This is a local rule for the app's own cache files; upstream #4773 has no such rule.
pub(crate) const MISSING_HOME_GRACE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Identity of one Codex home, derived from its primary sessions directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexHomeScope {
    key: String,
    is_default: bool,
}

impl CodexHomeScope {
    /// Scope for the home whose primary sessions directory is `sessions_dir`.
    /// `default_home_key` is the key of the default home (see `default_home_key`).
    pub fn new(sessions_dir: &Path, default_home_key: &str) -> Self {
        let key = home_key(sessions_dir);
        Self {
            is_default: key == default_home_key,
            key,
        }
    }

    /// Key of the default home, `~/.codex/sessions`.
    pub fn default_home_key() -> String {
        dirs::home_dir()
            .map(|home| home_key(&home.join(".codex").join("sessions")))
            .unwrap_or_default()
    }

    /// Scope of the ambient Codex home: the first sessions directory the scanner walks
    /// (`CODEX_HOME` when set, otherwise `~/.codex`). `None` when no home resolves.
    pub fn current() -> Option<Self> {
        let codex_home = std::env::var("CODEX_HOME").ok();
        let dir = codex_sessions_dir_candidates(dirs::home_dir(), codex_home, &[], &[])
            .into_iter()
            .next()?;
        Some(Self::new(&dir, &Self::default_home_key()))
    }

    /// Comparable key of this home's sessions directory.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Artifact file name for this home inside `cost-usage/`.
    pub(crate) fn cache_file_name(&self) -> String {
        format!("codex-h{:016x}-v1.json", fnv1a64(self.key.as_bytes()))
    }

    /// Sidecar file name beside this home's artifact.
    pub(crate) fn sidecar_file_name(&self) -> String {
        sidecar_name(&self.cache_file_name())
    }

    /// Whether this home owns a cache entry whose sessions root is `owner` (see
    /// `LegacyOwners::owner_of`). Entries with no derivable root belong to the default home only.
    pub(crate) fn owns_entry(&self, owner: Option<&str>) -> bool {
        match owner {
            Some(root) => root == self.key,
            None => self.is_default,
        }
    }
}

/// Resolves the sessions root a legacy cache entry belongs to, normalised like
/// `home_key`. Memoized per raw root, since every file under one sessions
/// directory shares it.
#[derive(Default)]
pub(crate) struct LegacyOwners {
    resolved: HashMap<PathBuf, String>,
}

impl LegacyOwners {
    /// Comparable sessions root above `entry_key`, or `None` when the path has no
    /// `sessions` ancestor.
    pub(crate) fn owner_of(&mut self, entry_key: &str) -> Option<String> {
        let root = Path::new(entry_key).ancestors().find(|ancestor| {
            ancestor
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("sessions"))
        })?;
        if let Some(key) = self.resolved.get(root) {
            return Some(key.clone());
        }
        let key = home_key(root);
        self.resolved.insert(root.to_path_buf(), key.clone());
        Some(key)
    }
}

/// Comparable key of a root recorded in a legacy artifact (pending scan roots).
pub(crate) fn comparable_root(root: &str) -> String {
    home_key(Path::new(root))
}

/// Comparable key of a directory: the canonical form of its longest existing
/// ancestor with the missing tail appended, so a root that is not on disk yet
/// still compares the same way as one that is.
fn home_key(path: &Path) -> String {
    comparable_path(&resolve_path(path).to_string_lossy(), cfg!(windows))
}

fn resolve_path(path: &Path) -> PathBuf {
    let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
    let mut existing = path;
    loop {
        if let Ok(canonical) = std::fs::canonicalize(existing) {
            return missing
                .iter()
                .rev()
                .fold(canonical, |acc, part| acc.join(part));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name);
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Normalizes a path string for comparison: drops the verbatim prefix and uses
/// forward slashes. Case folds only when `windows` (the file system there is
/// case-insensitive), so the rule is testable on every host.
pub(crate) fn comparable_path(path: &str, windows: bool) -> String {
    let trimmed = path.strip_prefix(r"\\?\").unwrap_or(path);
    let normalized: String = trimmed
        .chars()
        .map(|c| if c == '\\' { '/' } else { c })
        .collect();
    let normalized = normalized.trim_end_matches('/');
    if windows {
        normalized.to_ascii_lowercase()
    } else {
        normalized.to_string()
    }
}

/// Ownership stamp of a legacy artifact (its length and modification time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LegacyStamp {
    pub(crate) len: u64,
    pub(crate) mtime_unix_ms: i64,
}

pub(crate) fn legacy_stamp(metadata: &std::fs::Metadata) -> LegacyStamp {
    LegacyStamp {
        len: metadata.len(),
        mtime_unix_ms: metadata.modified().map(unix_ms).unwrap_or(0),
    }
}

/// Small per-home record kept beside the per-home artifact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HomeSidecar {
    /// Comparable sessions key of the home this artifact belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) home_key: Option<String>,
    /// First pass that saw the home folder missing (cleared when it returns).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) missing_since_unix_ms: Option<i64>,
    /// Legacy stamp for which this home found no entries to adopt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) legacy_not_owner: Option<LegacyStamp>,
}

pub(crate) fn read_sidecar(path: &Path) -> Option<HomeSidecar> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Best-effort sidecar write; a failure only costs a repeated check later.
pub(crate) fn write_sidecar(path: &Path, sidecar: &HomeSidecar) {
    match serde_json::to_vec(sidecar) {
        Ok(json) => {
            if let Err(error) = std::fs::write(path, json) {
                tracing::debug!(%error, "Codex home sidecar write failed");
            }
        }
        Err(error) => tracing::debug!(%error, "Codex home sidecar encode failed"),
    }
}

/// Removes per-home artifacts whose home folder has been missing for more than
/// `MISSING_HOME_GRACE_MS`. Only `codex-h<16 hex>-v1.json` artifacts (and their sidecars)
/// are candidates, so the legacy `codex-v1.json` and `keep` are never touched. The grace
/// period starts at the first pass that sees the folder missing; a folder that
/// comes back clears it. A folder that cannot be checked is left alone.
pub(crate) fn prune_stale_home_stores(cost_usage_dir: &Path, keep: &Path, now_unix_ms: i64) {
    let Ok(entries) = std::fs::read_dir(cost_usage_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let artifact = entry.path();
        let Some(name) = artifact.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !is_home_artifact_name(name) || artifact == keep {
            continue;
        }
        let sidecar_path = cost_usage_dir.join(sidecar_name(name));
        let Some(mut sidecar) = read_sidecar(&sidecar_path) else {
            continue;
        };
        let Some(home_folder) = sidecar
            .home_key
            .as_deref()
            .and_then(|key| Path::new(key).parent())
        else {
            continue;
        };
        let changed = match home_folder.try_exists() {
            Ok(true) => sidecar.missing_since_unix_ms.take().is_some(),
            Ok(false) => {
                let newly_missing = sidecar.missing_since_unix_ms.is_none();
                let since = *sidecar.missing_since_unix_ms.get_or_insert(now_unix_ms);
                if now_unix_ms.saturating_sub(since) > MISSING_HOME_GRACE_MS {
                    let _removed_artifact = std::fs::remove_file(&artifact);
                    let _removed_sidecar = std::fs::remove_file(&sidecar_path);
                    continue;
                }
                newly_missing
            }
            Err(_) => continue,
        };
        if changed {
            write_sidecar(&sidecar_path, &sidecar);
        }
    }
}

/// Unix milliseconds of a time, 0 before the epoch.
pub(crate) fn unix_ms(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

fn is_home_artifact_name(name: &str) -> bool {
    name.strip_prefix("codex-h")
        .and_then(|rest| rest.strip_suffix("-v1.json"))
        .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn sidecar_name(artifact_name: &str) -> String {
    let stem = artifact_name.strip_suffix(".json").unwrap_or(artifact_name);
    format!("{stem}.meta.json")
}

/// FNV-1a, so the artifact name stays stable across Rust releases.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
