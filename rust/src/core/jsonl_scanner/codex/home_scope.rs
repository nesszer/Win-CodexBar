//! Per-home scope of the Codex cost cache (upstream #4773).
//!
//! The legacy `codex-v1.json` belongs whole to one home, its owner. The owner keeps
//! using that file in place, with every entry it holds. Each other home gets its own
//! hashed artifact, `codex-h<hash>-v1.json`, which starts empty. The owner is recorded
//! once in a small marker beside the legacy file (`codex-v1.owner.json`).

use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::codex_sessions::codex_sessions_dir_candidates;
use crate::core::CostUsageCacheBudget;

/// Marker beside the legacy artifact that records the owning home's key.
pub(crate) const OWNER_MARKER_FILE: &str = "codex-v1.owner.json";

/// Identity of one Codex home, derived from its primary sessions directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexHomeScope {
    key: String,
}

impl CodexHomeScope {
    /// Scope for the home whose primary sessions directory is `sessions_dir`.
    pub fn new(sessions_dir: &Path) -> Self {
        Self {
            key: home_key(sessions_dir),
        }
    }

    /// Scope of the ambient Codex home: the first sessions directory the scanner walks
    /// (`CODEX_HOME` when set, otherwise `~/.codex`). `None` when no home resolves.
    pub fn current() -> Option<Self> {
        let codex_home = std::env::var("CODEX_HOME").ok();
        let dir = codex_sessions_dir_candidates(dirs::home_dir(), codex_home, &[], &[])
            .into_iter()
            .next()?;
        Some(Self::new(&dir))
    }

    /// Comparable key of this home's sessions directory.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Artifact file name for this home inside `cost-usage/`.
    pub(crate) fn cache_file_name(&self) -> String {
        format!("codex-h{:016x}-v1.json", fnv1a64(self.key.as_bytes()))
    }
}

/// Key of the home that owns the legacy artifact at `legacy_path`.
///
/// The marker beside the legacy file is read first. When it is missing or unreadable, the
/// owner is decided once from the legacy file and written back. The recorded roots are the
/// pending scan roots (`codex_pending_scan_root_paths`, set while a catch-up is pending). With
/// nothing recorded, the owner is `scope`, the home in effect at the decision.
pub(crate) fn resolve_owner(legacy_path: &Path, scope: &CodexHomeScope) -> String {
    let marker_path = legacy_path.with_file_name(OWNER_MARKER_FILE);
    if let Some(owner) = read_owner_marker(&marker_path) {
        return owner;
    }
    let owner = owner_from_legacy_roots(&recorded_scan_roots(legacy_path))
        .unwrap_or_else(|| scope.key().to_string());
    write_owner_marker(&marker_path, &owner);
    owner
}

/// Owner key for recorded scan roots, following upstream's rule. Roots are sorted by path.
/// The owner is the first root whose last component is `sessions`, else the first root.
pub(crate) fn owner_from_legacy_roots(roots: &[String]) -> Option<String> {
    let mut sorted: Vec<&String> = roots.iter().collect();
    sorted.sort();
    let chosen = sorted
        .iter()
        .find(|root| last_component(root).eq_ignore_ascii_case("sessions"))
        .or_else(|| sorted.first())?;
    Some(comparable_root(chosen))
}

/// Last path component, split on both separator styles so the rule does not depend on the
/// host platform.
fn last_component(root: &str) -> &str {
    root.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
}

#[derive(Deserialize, Default)]
struct LegacyRootsProjection {
    #[serde(default)]
    codex_pending_scan_root_paths: Vec<String>,
}

/// Recorded pending scan roots of the legacy artifact. Empty when the file is absent,
/// oversized or unreadable.
fn recorded_scan_roots(legacy_path: &Path) -> Vec<String> {
    let Ok(metadata) = fs::metadata(legacy_path) else {
        return Vec::new();
    };
    let max_bytes = u64::try_from(CostUsageCacheBudget::MAX_LOAD_BYTES).unwrap_or(u64::MAX);
    if metadata.len() > max_bytes {
        return Vec::new();
    }
    let Ok(file) = File::open(legacy_path) else {
        return Vec::new();
    };
    serde_json::from_reader::<_, LegacyRootsProjection>(BufReader::new(file))
        .map(|projection| projection.codex_pending_scan_root_paths)
        .unwrap_or_default()
}

#[derive(Debug, Serialize, Deserialize)]
struct OwnerMarker {
    owner: String,
}

fn read_owner_marker(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let marker: OwnerMarker = serde_json::from_slice(&bytes).ok()?;
    (!marker.owner.is_empty()).then_some(marker.owner)
}

/// Best-effort marker write through a temp sibling and rename. A failure only means the
/// owner is decided again on the next call.
fn write_owner_marker(path: &Path, owner: &str) {
    let Ok(json) = serde_json::to_vec(&OwnerMarker {
        owner: owner.to_string(),
    }) else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    let _dir_created = fs::create_dir_all(dir);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let tmp: PathBuf = dir.join(format!(
        ".{OWNER_MARKER_FILE}.{}-{nanos}.tmp",
        std::process::id()
    ));
    let written = fs::write(&tmp, &json).and_then(|()| fs::rename(&tmp, path));
    if let Err(error) = written {
        let _removed_tmp = fs::remove_file(&tmp);
        tracing::debug!(%error, "Codex cache owner marker write failed");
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

/// Normalizes a path string for comparison. A verbatim prefix is mapped to the plain
/// form first: `\\?\UNC\server\share\x` becomes `//server/share/x` and `\\?\C:\x` becomes
/// `C:/x`. Without the UNC mapping the server name would read as a relative path. Forward
/// slashes throughout. Case folds only when `windows` (the file system there is
/// case-insensitive), so the rule is testable on every host.
pub(crate) fn comparable_path(path: &str, windows: bool) -> String {
    let plain = match path.strip_prefix(r"\\?\UNC\") {
        Some(unc) => format!(r"\\{unc}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_string(),
    };
    let normalized: String = plain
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

/// FNV-1a, so the artifact name stays stable across Rust releases.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
