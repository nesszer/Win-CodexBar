//! Per-home scope of the Codex cost cache (upstream #4773).
//!
//! The legacy `codex-v1.json` belongs whole to one home, its owner. The owner keeps
//! using that file in place, with every entry it holds. Each other home gets its own
//! hashed artifact, `codex-h<hash>-v1.json`, which starts empty. The owner is recorded
//! in a small marker beside the legacy file (`codex-v1.owner.json`).

#[cfg(test)]
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

use crate::codex_sessions::{ambient_codex_sessions_dirs, codex_sessions_dir_candidates};
use crate::core::CostUsageCacheBudget;

/// Marker beside the legacy artifact that records the owning home's key.
pub(crate) const OWNER_MARKER_FILE: &str = "codex-v1.owner.json";
/// Where an unparsable marker is moved before a new one is published.
pub(crate) const OWNER_MARKER_ASIDE: &str = "codex-v1.owner.corrupt";

#[cfg(test)]
thread_local! {
    /// Counts parses of a legacy artifact on this thread, for tests.
    pub(crate) static LEGACY_READS: Cell<usize> = const { Cell::new(0) };
}

/// Sessions roots a home's scan walks. Resolved only when a claim needs them.
type WalkProvider = Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

#[derive(Clone)]
enum Walked {
    /// Keys known up front, from a scan that already built its list.
    Known(Arc<BTreeSet<String>>),
    /// Keys resolved on first use by a claim. `resolved` may be shared across scopes.
    Lazy {
        provider: WalkProvider,
        resolved: Arc<OnceLock<BTreeSet<String>>>,
    },
}

impl Walked {
    fn contains(&self, root: &str) -> bool {
        match self {
            Self::Known(keys) => keys.contains(root),
            Self::Lazy { provider, resolved } => resolved
                .get_or_init(|| provider().iter().map(|dir| home_key(dir)).collect())
                .contains(root),
        }
    }
}

/// Identity of one Codex home: its primary sessions directory, plus every sessions root its
/// scan walks (custom dirs and WSL roots included). The primary key is eager. The walk is
/// resolved lazily, so a reader never touches Settings or WSL unless a claim needs the walk.
#[derive(Clone)]
pub struct CodexHomeScope {
    key: String,
    walked: Walked,
}

impl PartialEq for CodexHomeScope {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for CodexHomeScope {}

impl std::fmt::Debug for CodexHomeScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodexHomeScope")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl CodexHomeScope {
    /// Scope whose only walked root is `sessions_dir`.
    #[cfg(test)]
    pub(crate) fn new(sessions_dir: &Path) -> Self {
        let key = home_key(sessions_dir);
        Self {
            walked: Walked::Known(Arc::new(BTreeSet::from([key.clone()]))),
            key,
        }
    }

    /// Scope for a scan that walks `sessions_dirs`; the first entry is the primary home. The
    /// scanner builds its scope here from the list it already has.
    pub(crate) fn for_walk(sessions_dirs: &[PathBuf]) -> Option<Self> {
        let primary = sessions_dirs.first()?;
        Some(Self {
            key: home_key(primary),
            walked: Walked::Known(Arc::new(
                sessions_dirs.iter().map(|dir| home_key(dir)).collect(),
            )),
        })
    }

    /// Scope of the ambient Codex home. The primary is the first candidate, found without
    /// Settings or WSL. The walk is resolved once per process, and only if a claim needs it.
    pub fn current() -> Option<Self> {
        let primary = codex_sessions_dir_candidates(
            dirs::home_dir(),
            std::env::var("CODEX_HOME").ok(),
            &[],
            &[],
        )
        .into_iter()
        .next()?;
        Some(Self::ambient(&primary))
    }

    /// Artifact this home reads and writes under `cache_root`. The owning home keeps the
    /// legacy `codex-v1.json`; every other home gets its hashed artifact beside it.
    pub fn artifact_path(&self, cache_root: Option<&Path>) -> PathBuf {
        let legacy =
            crate::core::JsonlScanner::cache_path(crate::core::ProviderId::Codex, cache_root);
        if owns_legacy_artifact(&legacy, self) {
            legacy
        } else {
            legacy.with_file_name(self.cache_file_name())
        }
    }

    /// Ambient scope with `primary` as its primary. Its walk is the process-wide snapshot that
    /// every ambient reader shares, so a scan and the readers agree even after a Settings change.
    pub(crate) fn ambient(primary: &Path) -> Self {
        Self {
            key: home_key(primary),
            walked: Walked::Lazy {
                provider: Arc::new(ambient_codex_sessions_dirs),
                resolved: ambient_walk(),
            },
        }
    }

    /// Whether both scopes resolve their walk from the same snapshot, for tests.
    #[cfg(test)]
    pub(crate) fn shares_walk_with(&self, other: &Self) -> bool {
        match (&self.walked, &other.walked) {
            (Walked::Lazy { resolved: a, .. }, Walked::Lazy { resolved: b, .. }) => {
                Arc::ptr_eq(a, b)
            }
            _ => false,
        }
    }

    /// Scope with a walk provider, for tests. The provider runs only when a claim needs it.
    #[cfg(test)]
    pub(crate) fn with_walk_provider(
        primary: &Path,
        provider: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static,
    ) -> Self {
        Self {
            key: home_key(primary),
            walked: Walked::Lazy {
                provider: Arc::new(provider),
                resolved: Arc::new(OnceLock::new()),
            },
        }
    }

    /// Comparable key of this home's primary sessions directory.
    #[cfg(test)]
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// Artifact file name for this home inside `cost-usage/`.
    pub(crate) fn cache_file_name(&self) -> String {
        format!("codex-h{:016x}-v1.json", fnv1a64(self.key.as_bytes()))
    }
}

/// The process-wide resolution of the ambient walk, shared by every `current()` scope.
fn ambient_walk() -> Arc<OnceLock<BTreeSet<String>>> {
    static AMBIENT: OnceLock<Arc<OnceLock<BTreeSet<String>>>> = OnceLock::new();
    AMBIENT.get_or_init(|| Arc::new(OnceLock::new())).clone()
}

/// Size and mtime of a legacy artifact, used to notice a change in an unreadable file.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(FileStamp {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// What this process knows about who may claim one legacy artifact.
#[derive(Clone)]
enum LegacyClaim {
    /// The owner key, read from the marker or recorded by this process.
    Owner(String),
    /// Comparable roots the legacy file names. Empty means no home has claimed it yet.
    Roots(Vec<String>),
    /// The file is unreadable as of this stamp. It is parsed again only when the stamp changes.
    Pending(FileStamp),
    /// The marker or the file cannot be read right now. Nothing is cached.
    Undecided,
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
/// may claim the file when its primary root is among the roots the legacy file names, or when
/// every named root is one of its walked roots. The roots are the pending scan roots, or else
/// the roots of its entries. A file naming no roots goes to the first home to ask. A home that
/// does not qualify gets its own hashed artifact and writes no marker. A file or marker that
/// cannot be read is undecided: nobody claims it until it reads.
pub(crate) fn owns_legacy_artifact(legacy_path: &Path, scope: &CodexHomeScope) -> bool {
    match cached_or_read_claim(legacy_path) {
        LegacyClaim::Owner(owner) => owner == scope.key,
        LegacyClaim::Pending(_) | LegacyClaim::Undecided => false,
        LegacyClaim::Roots(roots) => {
            let eligible = roots.is_empty()
                || roots.iter().any(|root| root == &scope.key)
                || roots.iter().all(|root| scope.walked.contains(root));
            eligible && record_owner(legacy_path, &scope.key).as_deref() == Some(scope.key.as_str())
        }
    }
}

fn cached_or_read_claim(legacy_path: &Path) -> LegacyClaim {
    let marker = legacy_path.with_file_name(OWNER_MARKER_FILE);
    let stamp = file_stamp(legacy_path);
    // Release the claims lock before `cache_claim` takes it again.
    let cached = lock_claims().get(legacy_path).cloned();
    match cached {
        Some(LegacyClaim::Pending(seen)) if stamp == Some(seen) => {
            // The file is unchanged and still unreadable. Only the marker can change the answer.
            return match read_owner_marker(&marker) {
                MarkerRead::Owner(owner) => cache_claim(legacy_path, LegacyClaim::Owner(owner)),
                MarkerRead::Unavailable => LegacyClaim::Undecided,
                MarkerRead::Absent | MarkerRead::Corrupt => LegacyClaim::Pending(seen),
            };
        }
        Some(LegacyClaim::Roots(roots)) => {
            // A marker published since the roots were cached decides the owner.
            return match read_owner_marker(&marker) {
                MarkerRead::Owner(owner) => cache_claim(legacy_path, LegacyClaim::Owner(owner)),
                MarkerRead::Unavailable => LegacyClaim::Undecided,
                MarkerRead::Absent | MarkerRead::Corrupt => LegacyClaim::Roots(roots),
            };
        }
        Some(LegacyClaim::Owner(owner)) => return LegacyClaim::Owner(owner),
        Some(LegacyClaim::Pending(_)) | Some(LegacyClaim::Undecided) | None => {}
    }
    let claim = match read_owner_marker(&marker) {
        MarkerRead::Owner(owner) => LegacyClaim::Owner(owner),
        MarkerRead::Unavailable => return LegacyClaim::Undecided,
        MarkerRead::Absent | MarkerRead::Corrupt => match read_legacy_roots(legacy_path) {
            LegacyRead::Absent => LegacyClaim::Roots(Vec::new()),
            LegacyRead::Roots(roots) => LegacyClaim::Roots(roots),
            LegacyRead::Unreadable => match stamp {
                Some(seen) => LegacyClaim::Pending(seen),
                None => return LegacyClaim::Undecided,
            },
        },
    };
    cache_claim(legacy_path, claim)
}

fn cache_claim(legacy_path: &Path, claim: LegacyClaim) -> LegacyClaim {
    lock_claims().insert(legacy_path.to_path_buf(), claim.clone());
    claim
}

/// Records `key` as owner and returns the owner on disk, or `None` when the marker cannot be
/// read or published yet. A readable marker is never replaced. A corrupt one is moved aside
/// first. Only one process can move it, and the others find it gone and read the winner.
fn record_owner(legacy_path: &Path, key: &str) -> Option<String> {
    let marker = legacy_path.with_file_name(OWNER_MARKER_FILE);
    match read_owner_marker(&marker) {
        MarkerRead::Owner(_) => {}
        MarkerRead::Absent => publish_owner_marker(&marker, key),
        MarkerRead::Corrupt => {
            let aside = legacy_path.with_file_name(OWNER_MARKER_ASIDE);
            if fs::rename(&marker, &aside).is_ok() {
                publish_owner_marker(&marker, key);
            }
        }
        MarkerRead::Unavailable => return None,
    }
    match read_owner_marker(&marker) {
        MarkerRead::Owner(owner) => {
            cache_claim(legacy_path, LegacyClaim::Owner(owner.clone()));
            Some(owner)
        }
        MarkerRead::Absent | MarkerRead::Corrupt | MarkerRead::Unavailable => None,
    }
}

/// Publishes the marker through a temp sibling with `hard_link`, which never replaces an
/// existing marker. Best effort: a failure only means the owner is decided again later.
fn publish_owner_marker(path: &Path, owner: &str) {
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
    if let Err(error) = fs::write(&tmp, json) {
        let _removed_tmp = fs::remove_file(&tmp);
        tracing::debug!(%error, "Codex cache owner marker write failed");
        return;
    }
    if let Err(error) = fs::hard_link(&tmp, path)
        && error.kind() != ErrorKind::AlreadyExists
    {
        tracing::debug!(%error, "Codex cache owner marker publish failed");
    }
    let _removed_tmp = fs::remove_file(&tmp);
}

#[derive(Deserialize, Default)]
struct LegacyClaimProjection {
    #[serde(default)]
    codex_pending_scan_root_paths: Vec<String>,
    #[serde(default)]
    files: BTreeMap<String, IgnoredAny>,
}

enum LegacyRead {
    Absent,
    Unreadable,
    Roots(Vec<String>),
}

/// Comparable roots the legacy file names: its recorded pending scan roots, or else the sessions
/// roots of its entries. The file is read whole, with `fs::read`.
fn read_legacy_roots(legacy_path: &Path) -> LegacyRead {
    let metadata = match fs::metadata(legacy_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return LegacyRead::Absent,
        Err(_) => return LegacyRead::Unreadable,
    };
    let max_bytes = u64::try_from(CostUsageCacheBudget::MAX_LOAD_BYTES).unwrap_or(u64::MAX);
    if metadata.len() > max_bytes {
        return LegacyRead::Unreadable;
    }
    #[cfg(test)]
    LEGACY_READS.with(|reads| reads.set(reads.get() + 1));
    let Ok(bytes) = fs::read(legacy_path) else {
        return LegacyRead::Unreadable;
    };
    let Ok(projection) = serde_json::from_slice::<LegacyClaimProjection>(&bytes) else {
        return LegacyRead::Unreadable;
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
    LegacyRead::Roots(roots.into_iter().collect())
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

/// What a marker read found. Only `Corrupt` (bytes read, not a marker) may be replaced.
enum MarkerRead {
    Absent,
    Corrupt,
    Owner(String),
    Unavailable,
}

fn read_owner_marker(path: &Path) -> MarkerRead {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<OwnerMarker>(&bytes) {
            Ok(marker) if !marker.owner.is_empty() => MarkerRead::Owner(marker.owner),
            _ => MarkerRead::Corrupt,
        },
        Err(error) if error.kind() == ErrorKind::NotFound => MarkerRead::Absent,
        Err(_) => MarkerRead::Unavailable,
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
    home_key_in(path, &std::env::current_dir().unwrap_or_default())
}

/// Comparable key of `path`. A relative path is resolved against `cwd` first, so it keys the
/// same before and after its directory exists.
pub(crate) fn home_key_in(path: &Path, cwd: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    comparable_path(&resolve_path(&absolute).to_string_lossy(), cfg!(windows))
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
