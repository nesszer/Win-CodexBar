//! Per-home scope of the Codex cost cache (upstream #4773).
//!
//! The legacy `codex-v1.json` belongs whole to one home, its owner. The owner keeps
//! using that file in place, with every entry it holds. Each other home gets its own
//! hashed artifact, `codex-h<hash>-v1.json`, which starts empty. The owner is recorded
//! in a small marker beside the legacy file (`codex-v1.owner.json`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::IgnoredAny;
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
    pub(crate) fn new(sessions_dir: &Path) -> Self {
        Self {
            key: home_key(sessions_dir),
        }
    }

    /// Scope of the ambient Codex home: the first sessions directory the scanner walks
    /// (`CODEX_HOME` when set, otherwise `~/.codex`). `None` when no home resolves.
    pub fn current() -> Option<Self> {
        Self::for_home(dirs::home_dir(), std::env::var("CODEX_HOME").ok())
    }

    /// Scope of the first sessions directory discovered for these home inputs. Pure: it reads
    /// no environment, so `current` is the only caller that does.
    pub(crate) fn for_home(home_dir: Option<PathBuf>, codex_home: Option<String>) -> Option<Self> {
        let dir = codex_sessions_dir_candidates(home_dir, codex_home, &[], &[])
            .into_iter()
            .next()?;
        Some(Self::new(&dir))
    }

    /// Comparable key of this home's sessions directory.
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// Artifact file name for this home inside `cost-usage/`.
    pub(crate) fn cache_file_name(&self) -> String {
        format!("codex-h{:016x}-v1.json", fnv1a64(self.key.as_bytes()))
    }
}

/// What this process knows about who may claim one legacy artifact.
#[derive(Clone)]
enum LegacyClaim {
    /// The owner key, read from the marker or recorded by this process.
    Owner(String),
    /// Comparable roots the legacy file names. Empty means no home has claimed it yet.
    Roots(Vec<String>),
}

fn claims() -> &'static Mutex<HashMap<PathBuf, LegacyClaim>> {
    static CLAIMS: OnceLock<Mutex<HashMap<PathBuf, LegacyClaim>>> = OnceLock::new();
    CLAIMS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_claims() -> MutexGuard<'static, HashMap<PathBuf, LegacyClaim>> {
    claims().lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the home in `scope` owns the legacy artifact at `legacy_path`.
///
/// The owner is recorded once in the marker beside the artifact. Until a marker exists, a home
/// claims the file only when its own sessions root is among the roots the legacy file names. The
/// roots are the pending scan roots, or else the roots of its entries, so a completed legacy file
/// still belongs to the home its entries come from. A file that names no roots goes to the first
/// home to ask. A home that is not named gets its own hashed artifact and writes no marker, so the
/// right home can still claim the file later.
pub(crate) fn owns_legacy_artifact(legacy_path: &Path, scope: &CodexHomeScope) -> bool {
    match cached_or_read_claim(legacy_path) {
        LegacyClaim::Owner(owner) => owner == scope.key(),
        LegacyClaim::Roots(roots) => {
            if !roots.is_empty() && !roots.iter().any(|root| root == scope.key()) {
                return false;
            }
            record_owner(legacy_path, scope.key()) == scope.key()
        }
    }
}

fn cached_or_read_claim(legacy_path: &Path) -> LegacyClaim {
    if let Some(claim) = lock_claims().get(legacy_path).cloned() {
        return claim;
    }
    let marker = legacy_path.with_file_name(OWNER_MARKER_FILE);
    let claim = match read_owner_marker(&marker) {
        Some(owner) => LegacyClaim::Owner(owner),
        None => LegacyClaim::Roots(legacy_roots(legacy_path)),
    };
    lock_claims().insert(legacy_path.to_path_buf(), claim.clone());
    claim
}

/// Writes `key` as the owner unless a marker already names one, and returns the owner that
/// stands. A marker that another process wrote first is never replaced.
fn record_owner(legacy_path: &Path, key: &str) -> String {
    let marker = legacy_path.with_file_name(OWNER_MARKER_FILE);
    let owner = match read_owner_marker(&marker) {
        Some(owner) => owner,
        None => {
            write_owner_marker(&marker, key);
            key.to_string()
        }
    };
    lock_claims().insert(legacy_path.to_path_buf(), LegacyClaim::Owner(owner.clone()));
    owner
}

#[derive(Deserialize, Default)]
struct LegacyClaimProjection {
    #[serde(default)]
    codex_pending_scan_root_paths: Vec<String>,
    #[serde(default)]
    files: BTreeMap<String, IgnoredAny>,
}

/// Comparable roots the legacy file names: its recorded pending scan roots, or else the
/// sessions roots of its entries. Empty when the file is absent, oversized or unreadable.
fn legacy_roots(legacy_path: &Path) -> Vec<String> {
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
    let Ok(projection) = serde_json::from_reader::<_, LegacyClaimProjection>(BufReader::new(file))
    else {
        return Vec::new();
    };
    let roots: BTreeSet<String> = if projection.codex_pending_scan_root_paths.is_empty() {
        entry_roots(projection.files.keys())
    } else {
        projection
            .codex_pending_scan_root_paths
            .iter()
            .map(|root| comparable_root(root))
            .collect()
    };
    roots.into_iter().collect()
}

/// Comparable sessions roots above the given entry keys. Each distinct root is resolved once.
fn entry_roots<'a>(keys: impl Iterator<Item = &'a String>) -> BTreeSet<String> {
    let mut comparable: HashMap<PathBuf, String> = HashMap::new();
    let mut roots = BTreeSet::new();
    for key in keys {
        let Some(root) = Path::new(key).ancestors().find_map(sessions_root_of) else {
            continue;
        };
        let key_root = match comparable.get(&root) {
            Some(existing) => existing.clone(),
            None => {
                let resolved = comparable_root(&root.to_string_lossy());
                comparable.insert(root, resolved.clone());
                resolved
            }
        };
        roots.insert(key_root);
    }
    roots
}

/// The sessions root an ancestor of a legacy entry identifies. A `sessions` folder is its own
/// root. An `archived_sessions` folder belongs to the home above it, so its root is that home's
/// `sessions` folder.
fn sessions_root_of(ancestor: &Path) -> Option<PathBuf> {
    let name = ancestor.file_name()?;
    if name.eq_ignore_ascii_case("sessions") {
        Some(ancestor.to_path_buf())
    } else if name.eq_ignore_ascii_case("archived_sessions") {
        ancestor.parent().map(|home| home.join("sessions"))
    } else {
        None
    }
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
/// owner is decided again on a later call.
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
    let tmp = dir.join(format!(
        ".{OWNER_MARKER_FILE}.{}-{nanos}.tmp",
        std::process::id()
    ));
    let written = fs::write(&tmp, &json).and_then(|()| fs::rename(&tmp, path));
    if let Err(error) = written {
        let _removed_tmp = fs::remove_file(&tmp);
        tracing::debug!(%error, "Codex cache owner marker write failed");
    }
}

/// Forgets this process's claim on one legacy artifact, so the next call reads the marker or
/// the file again. Tests use it to simulate another process changing the owner.
#[cfg(test)]
pub(crate) fn forget_legacy_claim(legacy_path: &Path) {
    lock_claims().remove(legacy_path);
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
