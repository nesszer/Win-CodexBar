//! Loading and saving the per-provider cost cache artifact.

use super::codex::home_scope::{
    CodexHomeScope, HomeSidecar, LegacyOwners, comparable_root, legacy_stamp,
    prune_stale_home_stores, read_sidecar, unix_ms, write_sidecar,
};
use super::*;
use std::time::SystemTime;

#[derive(Deserialize, Default)]
struct CachedCostReadStatusProjection {
    #[serde(default)]
    codex_cache_schema_version: u32,
    #[serde(
        default,
        rename = "days",
        deserialize_with = "deserialize_nonempty_object"
    )]
    has_days: bool,
    #[serde(default)]
    previous_report: Option<CachedCostReport>,
    #[serde(default)]
    codex_scan_pause_reason: Option<CodexScanPauseReason>,
    #[serde(default)]
    bucket_time_zone: Option<String>,
}

fn deserialize_nonempty_object<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{IgnoredAny, MapAccess, Visitor};

    struct NonemptyObjectVisitor;

    impl<'de> Visitor<'de> for NonemptyObjectVisitor {
        type Value = bool;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a JSON object")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut nonempty = false;
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {
                nonempty = true;
            }
            Ok(nonempty)
        }
    }

    deserializer.deserialize_map(NonemptyObjectVisitor)
}

impl JsonlScanner {
    /// Load cache from disk.
    ///
    /// Refuses to decode artifacts larger than the load cap
    /// (`crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES`); an oversized artifact is
    /// cheaper to rebuild bounded than to decode in one shot, so the caller
    /// gets a fresh empty cache instead (upstream 0.48.0 overshoot contract).
    /// Only Codex persistence is bounded; other providers load unbounded.
    pub fn load_cache(provider: ProviderId, cache_root: Option<&Path>) -> CostUsageCache {
        Self::load_cache_for_home(provider, cache_root, None)
    }

    /// Load one Codex home's cache, or the unscoped artifact when `home` is `None`.
    /// Other providers ignore `home`.
    pub fn load_cache_for_home(
        provider: ProviderId,
        cache_root: Option<&Path>,
        home: Option<&CodexHomeScope>,
    ) -> CostUsageCache {
        Self::adopt_legacy_codex_cache(provider, cache_root, home);
        let cache_path = Self::cache_path_for_home(provider, cache_root, home);

        if crate::core::is_bounded_provider(provider) {
            // Artifacts are bounded by MAX_LOAD_BYTES (320 MiB), fitting usize on
            // any supported target even before the budget comparison below.
            #[allow(
                clippy::cast_possible_truncation,
                reason = "bounded artifacts fit usize on any supported target"
            )]
            let file_bytes = crate::core::artifact_file_size(&cache_path) as usize;
            if file_bytes > crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES {
                return CostUsageCache::default();
            }
        }

        if let Ok(contents) = fs::read_to_string(&cache_path)
            && let Ok(mut cache) = serde_json::from_str::<CostUsageCache>(&contents)
        {
            let stamp = CacheStamp::from_bytes(contents.as_bytes());
            cache.loaded_payload_stamp = CacheStamp::from_cache_payload(contents.as_bytes());
            if let Some(scan_unix_ms) = save_skip::recorded_scan_time(&cache_path, &stamp) {
                cache.last_scan_unix_ms = scan_unix_ms;
            }
            if provider == ProviderId::Codex {
                return codex::codex_cache_apply_load_policy(cache, stamp);
            }
            cache.loaded_stamp = Some(Some(stamp));
            return cache;
        }

        // Track a missing or unreadable baseline separately from a manually
        // constructed cache so a concurrent first writer can invalidate it.
        CostUsageCache {
            loaded_stamp: Some(Self::cache_stamp(&cache_path)),
            ..CostUsageCache::default()
        }
    }

    /// Read only the cache metadata needed by presentation surfaces.
    ///
    /// v0.56.0 performance parity: skip raw per-file scanner state and day
    /// payloads when callers only need stale/catch-up status.
    pub fn load_cache_status(
        provider: ProviderId,
        cache_root: Option<&Path>,
    ) -> CachedCostReadStatus {
        Self::load_cache_status_for_home(provider, cache_root, None)
    }

    /// Per-home form of `load_cache_status`; `None` reads the unscoped artifact.
    pub fn load_cache_status_for_home(
        provider: ProviderId,
        cache_root: Option<&Path>,
        home: Option<&CodexHomeScope>,
    ) -> CachedCostReadStatus {
        Self::adopt_legacy_codex_cache(provider, cache_root, home);
        let cache_path = Self::cache_path_for_home(provider, cache_root, home);
        if crate::core::is_bounded_provider(provider) {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "bounded artifacts fit usize on any supported target"
            )]
            let file_bytes = crate::core::artifact_file_size(&cache_path) as usize;
            if file_bytes > crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES {
                return CachedCostReadStatus::default();
            }
        }

        let Ok(file) = File::open(cache_path) else {
            return CachedCostReadStatus::default();
        };
        let Ok(projection) =
            serde_json::from_reader::<_, CachedCostReadStatusProjection>(BufReader::new(file))
        else {
            return CachedCostReadStatus::default();
        };
        if provider == ProviderId::Codex
            && (!codex::codex_cache_schema_is_current(projection.codex_cache_schema_version)
                || !codex::codex_cache_zone_is_current(projection.bucket_time_zone.as_deref()))
        {
            return CachedCostReadStatus::default();
        }
        CachedCostReadStatus {
            has_days: projection.has_days,
            previous_report: projection.previous_report,
            codex_scan_pause_reason: projection.codex_scan_pause_reason,
        }
    }

    /// Save cache to disk (temp sibling + copy into place).
    ///
    /// Before encoding, prunes the cache to the persistence budget so the
    /// artifact stays small enough to decode in one shot (upstream 0.48.0
    /// #2637). Only Codex persistence is bounded; the overshoot contract lets
    /// the encoded size exceed `MAX_FILE_BYTES` up to `MAX_LOAD_BYTES`
    /// when protected (partially parsed) entries cannot be trimmed further.
    pub fn save_cache(provider: ProviderId, cache: &mut CostUsageCache, cache_root: Option<&Path>) {
        Self::save_cache_with_limit(
            provider,
            cache,
            cache_root,
            crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES,
        );
    }

    /// Save with an explicit post-encode refusal limit, injected by tests.
    ///
    /// Identical to `save_cache` except the post-encode oversize check uses
    /// `max_load_bytes` rather than the production `MAX_LOAD_BYTES` const.
    /// Production callers MUST use `save_cache`; this helper exists so the
    /// refusal / stale-destination removal can be exercised without encoding a
    /// ~320 MiB test artifact.
    pub(super) fn save_cache_with_limit(
        provider: ProviderId,
        cache: &mut CostUsageCache,
        cache_root: Option<&Path>,
        max_load_bytes: usize,
    ) {
        Self::save_cache_at(
            provider,
            cache,
            &Self::cache_path(provider, cache_root),
            max_load_bytes,
        );
    }

    /// Save one Codex home's cache, or the unscoped artifact when `home` is `None`.
    /// A home save also records the home's sidecar and prunes per-home artifacts whose
    /// home folder has been missing past the grace period.
    pub fn save_cache_for_home(
        provider: ProviderId,
        cache: &mut CostUsageCache,
        cache_root: Option<&Path>,
        home: Option<&CodexHomeScope>,
    ) {
        let cache_path = Self::cache_path_for_home(provider, cache_root, home);
        Self::save_cache_at(
            provider,
            cache,
            &cache_path,
            crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES,
        );
        if let Some(scope) = home
            && provider == ProviderId::Codex
        {
            record_home_key(&cache_path, scope);
            if let Some(dir) = cache_path.parent() {
                prune_stale_home_stores(dir, &cache_path, unix_ms(SystemTime::now()));
            }
        }
    }

    /// Shared writer for the unscoped and per-home artifacts.
    fn save_cache_at(
        provider: ProviderId,
        cache: &mut CostUsageCache,
        cache_path: &Path,
        max_load_bytes: usize,
    ) {
        // A decoded baseline is only valid for the file contents that produced
        // it. Refuse a stale writer before pruning or creating directories so a
        // concurrent scan remains authoritative.
        if let Some(expected) = cache.loaded_stamp.as_ref()
            && Self::cache_stamp(cache_path).as_ref() != expected.as_ref()
        {
            return;
        }
        if provider == ProviderId::Codex {
            codex::codex_cache_stamp_schema_version(cache);
        }

        let Some(parent) = cache_path.parent() else {
            return;
        };
        // Best-effort cache dir creation; a missing dir surfaces as the write error below.
        let _dir_created = fs::create_dir_all(parent);

        if crate::core::is_bounded_provider(provider) {
            // v0.55.1 #3051: snapshot the fully validated report BEFORE persistence
            // pruning. If budget trimming creates a catch-up cycle, this is the
            // established spend/tokens users should keep seeing until replacement
            // history finishes, not a zero-cost reconstruction of the trimmed cache.
            let established_report = cache
                .previous_report
                .clone()
                .unwrap_or_else(|| Self::cached_cost_report_from_days(cache));
            let pruned = crate::core::prune_out_of_window_for_budget(
                &mut cache.files,
                &mut cache.days,
                cache.scan_since_key.as_deref(),
                cache.scan_until_key.as_deref(),
                false,
            );
            let estimate = crate::core::estimated_cache_bytes(&cache.files, &cache.days);
            let trimmed = if estimate > crate::core::CostUsageCacheBudget::MAX_FILE_BYTES {
                crate::core::trim_in_window_for_budget(
                    &mut cache.files,
                    &mut cache.days,
                    cache.scan_since_key.as_deref(),
                    cache.scan_until_key.as_deref(),
                    crate::core::CostUsageCacheBudget::MAX_FILE_BYTES,
                )
            } else {
                Vec::new()
            };
            // A16 (upstream 0.48.0): when entries were trimmed for budget, the persisted
            // artifact no longer covers the full window — set previous_report so the
            // next refresh can signal catch-up is pending (and spend surfaces can show
            // the last-validated snapshot during the rescan).
            if (!pruned.is_empty() || !trimmed.is_empty()) && cache.previous_report.is_none() {
                cache.previous_report = Some(established_report);
            }
        }

        let Ok(json) = serde_json::to_string(cache) else {
            return;
        };

        // F19 (upstream 0.48.0): after bounded encode, if the artifact still
        // exceeds MAX_LOAD_BYTES, refuse persistence. Also remove any existing
        // destination artifact so a stale/oversized file cannot persist and
        // trip the load-refusal path on the next scan (which would force an
        // unnecessary full rebuild from a poisoned artifact). This is a
        // one-shot refusal (not a persist/refuse/rebuild loop): the budget
        // enforcement above already pruned and trimmed; if the result is still
        // too large (e.g. a single protected entry exceeds the limit), the
        // artifact is dropped and the next scan rebuilds from scratch.
        if crate::core::is_bounded_provider(provider)
            && crate::core::CostUsageCacheBudget::should_refuse_persistence(
                json.len(),
                max_load_bytes,
            )
        {
            // Best-effort removal; ignore errors (file may not exist).
            let _cleared = fs::remove_file(cache_path);
            return;
        }
        if save_skip::skip_unchanged_save(cache_path, cache, &json) {
            return;
        }

        let tmp_name = format!(
            ".{}.{}-{}.tmp",
            provider.cli_name(),
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let tmp_path = parent.join(tmp_name);
        if fs::write(&tmp_path, json.as_bytes()).is_err() {
            return;
        }
        // Recheck after encoding/pruning: another scan may have replaced the
        // destination while this writer was preparing its payload.
        if let Some(expected) = cache.loaded_stamp.as_ref()
            && Self::cache_stamp(cache_path).as_ref() != expected.as_ref()
        {
            let _removed_tmp = fs::remove_file(&tmp_path);
            return;
        }
        // `copy` replaces an existing target on Windows; prefer it over rename.
        let wrote = if fs::copy(&tmp_path, cache_path).is_ok() {
            true
        } else {
            // Fallback direct write when copy fails; the copy error already surfaced.
            fs::write(cache_path, json.as_bytes()).is_ok()
        };
        if wrote {
            cache.loaded_stamp = Some(Some(CacheStamp::from_bytes(json.as_bytes())));
            cache.loaded_payload_stamp = CacheStamp::from_cache_payload(json.as_bytes());
        }
        // Best-effort temp cleanup (ignore errors — unique name avoids clashes).
        let _truncated_tmp = fs::File::create(&tmp_path).and_then(|f| f.set_len(0));
    }

    /// Default on-disk cache root: `%LOCALAPPDATA%\CodexBar` (via `dirs::cache_dir`).
    pub fn default_cache_root() -> Option<PathBuf> {
        dirs::cache_dir().map(|d| d.join("CodexBar"))
    }

    pub(super) fn cache_path(provider: ProviderId, cache_root: Option<&Path>) -> PathBuf {
        let root = cache_root
            .map(|p| p.to_path_buf())
            .or_else(Self::default_cache_root)
            .unwrap_or_else(|| PathBuf::from("."));

        // Mirror upstream layout: {cacheRoot}/cost-usage/{provider}-v1.json
        root.join("cost-usage")
            .join(format!("{}-v1.json", provider.cli_name()))
    }

    /// Artifact path for one Codex home. Codex homes each get their own file; other
    /// providers and unscoped callers keep `cache_path`.
    pub(super) fn cache_path_for_home(
        provider: ProviderId,
        cache_root: Option<&Path>,
        home: Option<&CodexHomeScope>,
    ) -> PathBuf {
        match home {
            Some(scope) if provider == ProviderId::Codex => {
                let root = cache_root
                    .map(|p| p.to_path_buf())
                    .or_else(Self::default_cache_root)
                    .unwrap_or_else(|| PathBuf::from("."));
                root.join("cost-usage").join(scope.cache_file_name())
            }
            _ => Self::cache_path(provider, cache_root),
        }
    }

    /// Adopt the legacy unscoped Codex artifact into one home. Only entries whose
    /// sessions root is this home are copied; the legacy file stays in place. A
    /// failure leaves no target and is retried on the next load. A home that owns
    /// no legacy entry records that decision beside its sidecar, keyed on the legacy
    /// file's length and mtime, so later loads skip the parse.
    fn adopt_legacy_codex_cache(
        provider: ProviderId,
        cache_root: Option<&Path>,
        home: Option<&CodexHomeScope>,
    ) {
        let Some(scope) = home else {
            return;
        };
        if provider != ProviderId::Codex {
            return;
        }
        let target = Self::cache_path_for_home(provider, cache_root, home);
        if target.exists() {
            return;
        }
        let legacy = Self::cache_path(provider, cache_root);
        // Size comes from metadata first, so an oversized or absent legacy file is never read.
        let Ok(metadata) = fs::metadata(&legacy) else {
            return;
        };
        let max_bytes =
            u64::try_from(crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES).unwrap_or(u64::MAX);
        if metadata.len() > max_bytes {
            return;
        }
        let Some(dir) = target.parent() else {
            return;
        };
        let stamp = legacy_stamp(&metadata);
        let sidecar_path = dir.join(scope.sidecar_file_name());
        let mut sidecar = read_sidecar(&sidecar_path).unwrap_or_default();
        if sidecar.legacy_not_owner == Some(stamp) {
            return;
        }
        let Ok(bytes) = fs::read(&legacy) else {
            return;
        };
        let legacy_cache = match serde_json::from_slice::<CostUsageCache>(&bytes) {
            Ok(cache) => cache,
            Err(error) => {
                tracing::debug!(%error, "legacy Codex cache is unreadable; this home starts empty");
                return;
            }
        };
        drop(bytes);
        sidecar.home_key = Some(scope.key().to_string());
        match partition_legacy_cache(legacy_cache, scope) {
            Some(adopted) => match write_cache_atomically(&target, &adopted) {
                Ok(()) => {
                    sidecar.legacy_not_owner = None;
                    write_sidecar(&sidecar_path, &sidecar);
                }
                Err(error) => {
                    tracing::debug!(%error, "legacy Codex cache adoption failed; this home starts empty");
                }
            },
            None => {
                sidecar.legacy_not_owner = Some(stamp);
                write_sidecar(&sidecar_path, &sidecar);
            }
        }
    }

    pub(super) fn cache_stamp(cache_path: &Path) -> Option<CacheStamp> {
        fs::read(cache_path)
            .ok()
            .map(|contents| CacheStamp::from_bytes(&contents))
    }
}

/// The part of a legacy cache that `scope` owns, or `None` when it owns no file.
/// A cache with nothing owned by another home is kept verbatim. Otherwise the
/// cross-home state (coverage, pending cycle, priority cursor, previous report) is
/// dropped so the home rescans, and its day totals are rebuilt from the kept files.
fn partition_legacy_cache(
    mut cache: CostUsageCache,
    scope: &CodexHomeScope,
) -> Option<CostUsageCache> {
    let mut owners = LegacyOwners::default();
    let mut dropped = false;
    let mut keep = |key: &str| {
        let owned = scope.owns_entry(owners.owner_of(key).as_deref());
        dropped |= !owned;
        owned
    };
    cache.files.retain(|key, _| keep(key));
    cache.codex_source_rows.retain(|key, _| keep(key));
    cache.codex_fork_rows.retain(|key, _| keep(key));
    cache.codex_pending_paths.retain(|key| keep(key));
    dropped |= cache
        .codex_pending_scan_root_paths
        .iter()
        .any(|root| comparable_root(root) != scope.key());
    if cache.files.is_empty() {
        return None;
    }
    if dropped {
        cache.scan_since_key = None;
        cache.scan_until_key = None;
        cache.previous_report = None;
        cache.codex_scan_incomplete = false;
        cache.codex_pending_paths.clear();
        cache.codex_pending_scan_since_key = None;
        cache.codex_pending_scan_until_key = None;
        cache.codex_pending_scan_root_paths.clear();
        cache.codex_pending_scan_timezone = None;
        cache.codex_scan_pause_reason = None;
        cache.codex_priority_turns_cursor = None;
        cache.codex_priority_metadata_key = None;
        crate::cost_scanner::codex::cache_days::rebuild_cache_days(&mut cache);
    }
    Some(cache)
}

/// Writes a cache to a temp sibling and renames it into place, so a reader never
/// sees a partial target. The temp file is removed when either step fails.
fn write_cache_atomically(target: &Path, cache: &CostUsageCache) -> std::io::Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| std::io::Error::other("cache target has no folder"))?;
    fs::create_dir_all(dir)?;
    let json = serde_json::to_vec(cache).map_err(std::io::Error::other)?;
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("codex-home.json");
    let nanos = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(".{file_name}.{}-{nanos}.tmp", std::process::id()));
    let written = fs::write(&tmp, &json).and_then(|()| fs::rename(&tmp, target));
    if written.is_err() {
        let _removed_tmp = fs::remove_file(&tmp);
    }
    written
}

/// Records which home an artifact belongs to, so pruning can find its folder.
fn record_home_key(artifact: &Path, scope: &CodexHomeScope) {
    let Some(dir) = artifact.parent() else {
        return;
    };
    let sidecar_path = dir.join(scope.sidecar_file_name());
    let mut sidecar: HomeSidecar = read_sidecar(&sidecar_path).unwrap_or_default();
    if sidecar.home_key.as_deref() == Some(scope.key()) {
        return;
    }
    sidecar.home_key = Some(scope.key().to_string());
    write_sidecar(&sidecar_path, &sidecar);
}
