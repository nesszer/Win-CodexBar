//! Per-home scope of the Codex cost cache (upstream #4773).
//!
//! Each Codex home (`CODEX_HOME`, or the default `~/.codex`) keeps its own cache
//! artifact, so switching homes neither discards nor mixes another home's
//! coverage and catch-up progress. The pre-scoping `codex-v1.json` is only a
//! migration source: it is copied into the home that recorded it and never edited.

use std::path::Path;

use crate::codex_sessions::codex_sessions_dir_candidates;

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

    /// Whether a legacy artifact recording `recorded` roots belongs to this home. An
    /// artifact that records no root belongs to the default home only.
    pub(crate) fn owns_legacy(&self, recorded: &[String]) -> bool {
        if recorded.is_empty() {
            return self.is_default;
        }
        recorded.iter().any(|root| root == &self.key)
    }
}

/// Comparable sessions roots a legacy artifact recorded: its pending-scan root paths when
/// present, otherwise the sessions directory above each cached file.
pub(crate) fn legacy_recorded_roots<'a>(
    pending_roots: &[String],
    file_paths: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut roots: Vec<String> = pending_roots
        .iter()
        .map(|root| comparable_path(root))
        .collect();
    if roots.is_empty() {
        for path in file_paths {
            let sessions = Path::new(path).ancestors().find(|ancestor| {
                ancestor
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("sessions"))
            });
            if let Some(sessions) = sessions {
                roots.push(comparable_path(&sessions.to_string_lossy()));
            }
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

/// Comparable key of a directory: canonical when it exists, as written otherwise.
fn home_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    comparable_path(&resolved.to_string_lossy())
}

/// Normalizes a path string for comparison: drops the verbatim prefix, uses forward
/// slashes, and lowercases on Windows, where the file system is case-insensitive.
fn comparable_path(path: &str) -> String {
    let trimmed = path.strip_prefix(r"\\?\").unwrap_or(path);
    let normalized: String = trimmed
        .chars()
        .map(|c| if c == '\\' { '/' } else { c })
        .collect();
    let normalized = normalized.trim_end_matches('/');
    if cfg!(windows) {
        normalized.to_ascii_lowercase()
    } else {
        normalized.to_string()
    }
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
