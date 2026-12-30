#[cfg(test)]
mod tests;

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex as AsyncMutex, watch};

use super::ModelsDevPricingTarget;

const MODELS_DEV_URL: &str = "https://models.dev/api.json";
const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const REFRESH_ATTEMPT_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Per-token pricing decoded from the models.dev catalog.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicModelPricing {
    pub input_cost_per_token: f64,
    pub output_cost_per_token: f64,
    pub cache_read_input_cost_per_token: Option<f64>,
    pub cache_write_input_cost_per_token: Option<f64>,
    pub threshold_tokens: Option<u64>,
    pub input_cost_per_token_above_threshold: Option<f64>,
    pub output_cost_per_token_above_threshold: Option<f64>,
    pub cache_read_input_cost_per_token_above_threshold: Option<f64>,
    pub cache_write_input_cost_per_token_above_threshold: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct ModelsDevCatalog {
    providers: HashMap<String, ModelsDevProvider>,
}

/// How a refresh decides that a model already has a catalog price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelIdMatch {
    /// Dated, `@` and vendor-prefixed aliases may supply the price.
    Fuzzy,
    /// Only the trimmed catalog key or model id (upstream `exactModelID: true`).
    Exact,
}

/// Immutable models.dev view for callers that price many rows in one pass.
/// Loading this once avoids repeating cache metadata checks for every row.
#[derive(Debug, Clone)]
pub struct ModelsDevPricingSnapshot {
    artifact: Option<Arc<ModelsDevCacheArtifact>>,
}

impl ModelsDevPricingSnapshot {
    pub fn lookup(&self, provider_id: &str, model_id: &str) -> Option<DynamicModelPricing> {
        self.artifact
            .as_ref()
            .and_then(|artifact| artifact.catalog.lookup(provider_id, model_id))
    }

    /// Exact-id lookup (upstream `exactModelID: true`): the trimmed id must
    /// equal a catalog key or model id. No dated, `@`, or vendor-prefix alias
    /// of another model can supply the price.
    pub fn lookup_exact(&self, provider_id: &str, model_id: &str) -> Option<DynamicModelPricing> {
        self.artifact
            .as_ref()
            .and_then(|artifact| artifact.catalog.lookup_exact(provider_id, model_id))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn from_catalog_json_for_tests(json: &str) -> Option<Self> {
        let catalog = ModelsDevCatalog::decode(json)?;
        Some(Self {
            artifact: Some(Arc::new(ModelsDevCacheArtifact::new(
                catalog,
                SystemTime::now(),
            ))),
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ModelsDevCatalogWire {
    Envelope {
        providers: HashMap<String, ModelsDevProvider>,
    },
    ProviderMap(HashMap<String, ModelsDevProvider>),
}

impl<'de> Deserialize<'de> for ModelsDevCatalog {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let providers = match ModelsDevCatalogWire::deserialize(deserializer)? {
            ModelsDevCatalogWire::Envelope { providers }
            | ModelsDevCatalogWire::ProviderMap(providers) => providers,
        };
        Ok(Self {
            providers: providers
                .into_iter()
                .map(|(key, provider)| {
                    (
                        normalize_provider_id(provider.id.as_deref().unwrap_or(&key)),
                        provider,
                    )
                })
                .collect(),
        })
    }
}

impl ModelsDevCatalog {
    #[cfg(any(test, feature = "test-support"))]
    fn decode(json: &str) -> Option<Self> {
        serde_json::from_str(json).ok()
    }

    fn lookup(&self, provider_id: &str, model_id: &str) -> Option<DynamicModelPricing> {
        let provider = self.providers.get(&normalize_provider_id(provider_id))?;
        let candidates = model_id_candidates(model_id);
        for candidate in &candidates {
            if let Some(model) = provider.models.get(candidate)
                && let Some(pricing) = DynamicModelPricing::from_model(model)
            {
                return Some(pricing);
            }
        }
        provider.models.values().find_map(|model| {
            let model_candidates = model_id_candidates(&model.id);
            candidates
                .iter()
                .any(|candidate| model_candidates.contains(candidate))
                .then(|| DynamicModelPricing::from_model(model))
                .flatten()
        })
    }

    fn lookup_exact(&self, provider_id: &str, model_id: &str) -> Option<DynamicModelPricing> {
        let provider = self.providers.get(&normalize_provider_id(provider_id))?;
        let model_id = normalize_model_id(model_id);
        provider
            .models
            .get(&model_id)
            .and_then(DynamicModelPricing::from_model)
            .or_else(|| {
                provider.models.values().find_map(|model| {
                    (normalize_model_id(&model.id) == model_id)
                        .then(|| DynamicModelPricing::from_model(model))
                        .flatten()
                })
            })
    }

    fn lookup_matching(
        &self,
        provider_id: &str,
        model_id: &str,
        matching: ModelIdMatch,
    ) -> Option<DynamicModelPricing> {
        match matching {
            ModelIdMatch::Fuzzy => self.lookup(provider_id, model_id),
            ModelIdMatch::Exact => self.lookup_exact(provider_id, model_id),
        }
    }

    fn is_plausible_refresh(&self) -> bool {
        ["openai", "anthropic"].into_iter().all(|provider_id| {
            self.providers
                .get(provider_id)
                .is_some_and(|provider| provider.models.values().any(ModelsDevModel::is_priceable))
        })
    }

    fn merge_priceable_entries_from(&mut self, cached: &Self) {
        for (provider_id, cached_provider) in &cached.providers {
            let provider = self
                .providers
                .entry(provider_id.clone())
                .or_insert_with(|| cached_provider.clone());
            let present_ids: HashSet<String> = provider
                .models
                .values()
                .filter(|model| model.is_priceable())
                .map(|model| stable_model_identity(&model.id))
                .collect();
            for (model_key, cached_model) in &cached_provider.models {
                if !cached_model.is_priceable()
                    || present_ids.contains(&stable_model_identity(&cached_model.id))
                {
                    continue;
                }
                let mut fallback_key = model_key.clone();
                if provider.models.contains_key(&fallback_key) {
                    fallback_key = format!(
                        "codexbar-fallback:{model_key}:{}",
                        normalize_model_id(&cached_model.id)
                    );
                }
                provider.models.insert(fallback_key, cached_model.clone());
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelsDevProvider {
    id: Option<String>,
    #[serde(default)]
    models: HashMap<String, ModelsDevModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelsDevModel {
    id: String,
    cost: Option<ModelsDevCost>,
}

impl ModelsDevModel {
    fn is_priceable(&self) -> bool {
        self.cost.as_ref().is_some_and(|cost| {
            cost.input.is_some_and(|rate| valid_number(&rate))
                && cost.output.is_some_and(|rate| valid_number(&rate))
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelsDevCost {
    input: Option<f64>,
    output: Option<f64>,
    #[serde(rename = "cache_read")]
    cache_read: Option<f64>,
    #[serde(rename = "cache_write")]
    cache_write: Option<f64>,
    #[serde(rename = "context_over_200k")]
    context_over_200k: Option<ModelsDevContextCost>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelsDevContextCost {
    input: Option<f64>,
    output: Option<f64>,
    #[serde(rename = "cache_read")]
    cache_read: Option<f64>,
    #[serde(rename = "cache_write")]
    cache_write: Option<f64>,
}

impl DynamicModelPricing {
    fn from_model(model: &ModelsDevModel) -> Option<Self> {
        let cost = model.cost.as_ref()?;
        let input = cost.input.filter(valid_number)?;
        let output = cost.output.filter(valid_number)?;
        let above = cost.context_over_200k.as_ref();
        Some(Self {
            input_cost_per_token: per_token(input),
            output_cost_per_token: per_token(output),
            cache_read_input_cost_per_token: cost.cache_read.filter(valid_number).map(per_token),
            cache_write_input_cost_per_token: cost.cache_write.filter(valid_number).map(per_token),
            threshold_tokens: above.is_some().then_some(200_000),
            input_cost_per_token_above_threshold: above
                .and_then(|cost| cost.input)
                .filter(valid_number)
                .map(per_token),
            output_cost_per_token_above_threshold: above
                .and_then(|cost| cost.output)
                .filter(valid_number)
                .map(per_token),
            cache_read_input_cost_per_token_above_threshold: above
                .and_then(|cost| cost.cache_read)
                .filter(valid_number)
                .map(per_token),
            cache_write_input_cost_per_token_above_threshold: above
                .and_then(|cost| cost.cache_write)
                .filter(valid_number)
                .map(per_token),
        })
    }
}

fn valid_number(rate: &f64) -> bool {
    rate.is_finite() && *rate >= 0.0
}

fn per_token(rate: f64) -> f64 {
    rate / 1_000_000.0
}

fn normalize_provider_id(provider_id: &str) -> String {
    provider_id.trim().to_ascii_lowercase()
}

fn normalize_model_id(model_id: &str) -> String {
    model_id.trim().to_string()
}

fn stable_model_identity(model_id: &str) -> String {
    let model_id = normalize_model_id(model_id);
    if let Some((base, suffix)) = model_id.split_once('@') {
        if suffix == "default" {
            return base.to_string();
        }
        if suffix.len() == 8 && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            return format!("{base}-{suffix}");
        }
    }
    model_id
}

fn model_id_candidates(model_id: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    append_model_candidate(&mut candidates, model_id.to_string());
    let mut index = 0;
    while index < candidates.len() {
        let candidate = candidates[index].clone();
        if let Some(rest) = candidate.strip_prefix("openai/") {
            append_model_candidate(&mut candidates, rest.to_string());
        }
        if let Some(rest) = candidate.strip_prefix("anthropic.") {
            append_model_candidate(&mut candidates, rest.to_string());
        }
        if candidate.contains("claude-")
            && let Some((_, tail)) = candidate.rsplit_once('.')
            && tail.starts_with("claude-")
        {
            append_model_candidate(&mut candidates, tail.to_string());
        }
        if let Some((base, suffix)) = candidate.split_once('@') {
            if suffix.len() == 8 && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
                append_model_candidate(&mut candidates, format!("{base}-{suffix}"));
            }
            append_model_candidate(&mut candidates, base.to_string());
        } else if candidate.starts_with("claude-") {
            append_model_candidate(&mut candidates, format!("{candidate}@default"));
        }
        if let Some(base) = candidate.strip_suffix("-v1:0") {
            append_model_candidate(&mut candidates, base.to_string());
        }
        if let Some(base) = strip_date_suffix(&candidate) {
            append_model_candidate(&mut candidates, base.to_string());
        }
        index += 1;
    }
    candidates
}

fn append_model_candidate(candidates: &mut Vec<String>, candidate: String) {
    let candidate = normalize_model_id(&candidate);
    if !candidate.is_empty() && !candidates.contains(&candidate) {
        candidates.push(candidate);
    }
}

fn strip_date_suffix(model_id: &str) -> Option<&str> {
    let suffix = model_id.rsplit_once('-')?.1;
    if suffix.len() == 8 && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(&model_id[..model_id.len() - suffix.len() - 1]);
    }
    if suffix.len() != 2 || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let without_day = &model_id[..model_id.len() - 3];
    let month = without_day.rsplit_once('-')?.1;
    if month.len() != 2 || !month.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let without_month = &without_day[..without_day.len() - 3];
    let year = without_month.rsplit_once('-')?.1;
    if year.len() == 4 && year.bytes().all(|byte| byte.is_ascii_digit()) {
        Some(&without_month[..without_month.len() - 5])
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelsDevCacheArtifact {
    version: u32,
    fetched_at_unix_ms: u64,
    catalog: ModelsDevCatalog,
    /// The server's name for the download this catalog came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entity_tag: Option<String>,
}

impl ModelsDevCacheArtifact {
    fn new(catalog: ModelsDevCatalog, fetched_at: SystemTime) -> Self {
        Self {
            version: ModelsDevCache::ARTIFACT_VERSION,
            fetched_at_unix_ms: unix_ms(fetched_at),
            catalog,
            entity_tag: None,
        }
    }

    fn fetched_at(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(self.fetched_at_unix_ms)
    }

    fn is_stale(&self, now: SystemTime) -> bool {
        now.duration_since(self.fetched_at()).unwrap_or_default() > CACHE_TTL
    }
}

struct ModelsDevCacheLoad {
    artifact: Option<Arc<ModelsDevCacheArtifact>>,
    is_stale: bool,
}

/// One file revision's decode slot. Concurrent cold loads of the same revision
/// share the cell, so the file is decoded once; a new revision gets a new entry.
struct ModelsDevCacheMemoEntry {
    modified_at: Option<SystemTime>,
    size: Option<u64>,
    artifact: Arc<OnceLock<Option<Arc<ModelsDevCacheArtifact>>>>,
}

static CACHE_MEMO: LazyLock<Mutex<HashMap<PathBuf, ModelsDevCacheMemoEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct ModelsDevCache;

impl ModelsDevCache {
    const ARTIFACT_VERSION: u32 = 1;

    fn default_cache_root() -> Option<PathBuf> {
        dirs::cache_dir().map(|path| path.join("CodexBar"))
    }

    fn cache_path(cache_root: Option<&Path>) -> PathBuf {
        cache_root
            .map(Path::to_path_buf)
            .or_else(Self::default_cache_root)
            .map(|root| {
                root.join("model-pricing")
                    .join(format!("models-dev-v{}.json", Self::ARTIFACT_VERSION))
            })
            .unwrap_or_default()
    }
}

fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

impl ModelsDevCache {
    fn load(now: SystemTime, cache_root: Option<&Path>) -> ModelsDevCacheLoad {
        let cache_path = Self::cache_path(cache_root);
        if cache_path.as_os_str().is_empty() {
            return ModelsDevCacheLoad {
                artifact: None,
                is_stale: true,
            };
        }
        let cache_path = standardized_cache_path(&cache_path);
        let (modified_at, size) = file_identity(&cache_path);
        let cell = {
            let mut memo = CACHE_MEMO.lock().expect("models.dev cache memo lock");
            match memo.get(&cache_path) {
                Some(entry) if entry.modified_at == modified_at && entry.size == size => {
                    Arc::clone(&entry.artifact)
                }
                _ => {
                    let cell = Arc::new(OnceLock::new());
                    memo.insert(
                        cache_path.clone(),
                        ModelsDevCacheMemoEntry {
                            modified_at,
                            size,
                            artifact: Arc::clone(&cell),
                        },
                    );
                    cell
                }
            }
        };
        // The memo lock is released before decoding; only callers sharing this
        // revision's cell wait on the one decode.
        let artifact = cell
            .get_or_init(|| {
                fs::read(&cache_path)
                    .ok()
                    .and_then(|contents| {
                        serde_json::from_slice::<ModelsDevCacheArtifact>(&contents).ok()
                    })
                    .filter(|artifact| artifact.version == Self::ARTIFACT_VERSION)
                    .map(Arc::new)
            })
            .clone();
        let is_stale = artifact
            .as_ref()
            .is_none_or(|artifact| artifact.is_stale(now));
        ModelsDevCacheLoad { artifact, is_stale }
    }
}

fn file_identity(path: &Path) -> (Option<SystemTime>, Option<u64>) {
    let Ok(metadata) = fs::metadata(path) else {
        return (None, None);
    };
    (metadata.modified().ok(), Some(metadata.len()))
}

fn standardized_cache_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|current_dir| current_dir.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

impl ModelsDevCache {
    #[cfg(any(test, feature = "test-support"))]
    fn save(catalog: ModelsDevCatalog, fetched_at: SystemTime, cache_root: Option<&Path>) -> bool {
        Self::save_artifact(ModelsDevCacheArtifact::new(catalog, fetched_at), cache_root)
    }

    fn save_artifact(artifact: ModelsDevCacheArtifact, cache_root: Option<&Path>) -> bool {
        let cache_path = Self::cache_path(cache_root);
        if cache_path.as_os_str().is_empty() {
            return false;
        }
        let cache_path = standardized_cache_path(&cache_path);
        let Some(parent) = cache_path.parent() else {
            return false;
        };
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
        let artifact = Arc::new(artifact);
        let Ok(contents) = serde_json::to_vec(&*artifact) else {
            return false;
        };
        if crate::atomic_file::write_atomic(&cache_path, &contents).is_err() {
            return false;
        }
        let (modified_at, size) = file_identity(&cache_path);
        CACHE_MEMO
            .lock()
            .expect("models.dev cache memo lock")
            .insert(
                cache_path,
                ModelsDevCacheMemoEntry {
                    modified_at,
                    size,
                    artifact: Arc::new(OnceLock::from(Some(artifact))),
                },
            );
        true
    }

    /// Records that the server still has the catalog with this tag. A catalog
    /// that another process saved meanwhile has a different tag and ignores the record.
    fn confirm(known_tag: Option<String>, now: SystemTime, cache_root: Option<&Path>) -> bool {
        let Some(mut artifact) = Self::load(now, cache_root).artifact.as_deref().cloned() else {
            return false;
        };
        if artifact.entity_tag != known_tag {
            return false;
        }
        artifact.fetched_at_unix_ms = unix_ms(now);
        Self::save_artifact(artifact, cache_root)
    }
}

#[cfg(test)]
mod models_dev_cache_atomic_tests {
    use super::ModelsDevCache;
    use tempfile::tempdir;

    #[test]
    fn failed_staged_replacement_preserves_previous_cache() {
        let root = tempdir().unwrap();
        let cache_path = ModelsDevCache::cache_path(Some(root.path()));
        let parent = cache_path.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();

        crate::atomic_file::write_atomic(&cache_path, b"old-cache").unwrap();

        let staged = parent.join("failed-staged-replacement");
        std::fs::create_dir(&staged).unwrap();

        assert!(crate::atomic_file::replace_staged(&staged, &cache_path).is_err());
        assert_eq!(std::fs::read(cache_path).unwrap(), b"old-cache");
    }

    #[test]
    fn concurrent_cold_loads_share_one_decoded_artifact() {
        use std::sync::{Arc, Barrier};
        use std::time::SystemTime;

        let root = tempdir().unwrap();
        let catalog = r#"{
            "openai": {
                "models": {
                    "gpt-fresh": {
                        "id": "gpt-fresh",
                        "cost": { "input": 2.5, "output": 10 }
                    }
                }
            }
        }"#;
        assert!(super::save_catalog_json_for_tests(
            catalog,
            SystemTime::now(),
            root.path()
        ));
        let cache_path =
            super::standardized_cache_path(&ModelsDevCache::cache_path(Some(root.path())));
        super::CACHE_MEMO
            .lock()
            .expect("models.dev cache memo lock")
            .remove(&cache_path);

        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let barrier = Arc::clone(&barrier);
                let root = root.path().to_path_buf();
                std::thread::spawn(move || {
                    barrier.wait();
                    ModelsDevCache::load(SystemTime::now(), Some(&root)).artifact
                })
            })
            .collect();
        let artifacts: Vec<_> = handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .expect("load thread")
                    .expect("decoded artifact")
            })
            .collect();

        for artifact in &artifacts[1..] {
            assert!(Arc::ptr_eq(&artifacts[0], artifact));
        }
    }
}

#[derive(Default)]
struct ModelsDevRefreshCoordinator {
    state: Arc<AsyncMutex<ModelsDevRefreshState>>,
}

#[derive(Default)]
struct ModelsDevRefreshState {
    in_flight: HashMap<PathBuf, watch::Receiver<Option<bool>>>,
    last_attempt: HashMap<PathBuf, SystemTime>,
}

impl ModelsDevRefreshCoordinator {
    async fn refresh<F>(&self, cache_path: PathBuf, now: SystemTime, operation: F) -> bool
    where
        F: Future<Output = bool> + Send + 'static,
    {
        let cache_path = standardized_cache_path(&cache_path);
        let mut state = self.state.lock().await;
        if let Some(in_flight) = state.in_flight.get(&cache_path) {
            let receiver = in_flight.clone();
            drop(state);
            return wait_for_refresh(receiver).await;
        }
        if state
            .last_attempt
            .get(&cache_path)
            .is_some_and(|last_attempt| {
                now.duration_since(*last_attempt).unwrap_or_default() < REFRESH_ATTEMPT_WINDOW
            })
        {
            return false;
        }

        state.last_attempt.insert(cache_path.clone(), now);
        let (sender, receiver) = watch::channel(None);
        state.in_flight.insert(cache_path.clone(), receiver.clone());
        drop(state);

        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            let result = operation.await;
            // Fire-and-forget result delivery; send fails only if all receivers
            // dropped, and the watch channel keeps the latest value regardless.
            let _delivered = sender.send(Some(result));
            state
                .lock()
                .await
                .in_flight
                .retain(|path, _| path != &cache_path);
        });
        wait_for_refresh(receiver).await
    }
}

async fn wait_for_refresh(mut receiver: watch::Receiver<Option<bool>>) -> bool {
    loop {
        if let Some(result) = *receiver.borrow() {
            return result;
        }
        if receiver.changed().await.is_err() {
            return false;
        }
    }
}

static REFRESH_COORDINATOR: LazyLock<ModelsDevRefreshCoordinator> =
    LazyLock::new(ModelsDevRefreshCoordinator::default);

/// Loads the cached models.dev catalog once for bulk-pricing callers.
pub fn pricing_snapshot() -> ModelsDevPricingSnapshot {
    pricing_snapshot_at(SystemTime::now(), None)
}

/// A stale catalog prices nothing: its rows stay unpriced until a refresh.
fn pricing_snapshot_at(now: SystemTime, cache_root: Option<&Path>) -> ModelsDevPricingSnapshot {
    let load = ModelsDevCache::load(now, cache_root);
    let artifact = (!load.is_stale).then_some(load.artifact).flatten();
    ModelsDevPricingSnapshot { artifact }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static CATALOG_OVERRIDE_FOR_TESTS: std::cell::RefCell<Option<ModelsDevPricingSnapshot>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `run` with `json` standing in for the models.dev cache of the global
/// `lookup` on this thread. The Codex aggregate path reads that global lookup.
#[cfg(any(test, feature = "test-support"))]
pub fn with_catalog_json_for_tests<T>(json: &str, run: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            CATALOG_OVERRIDE_FOR_TESTS.with(|slot| *slot.borrow_mut() = None);
        }
    }
    let snapshot =
        ModelsDevPricingSnapshot::from_catalog_json_for_tests(json).expect("test catalog decodes");
    CATALOG_OVERRIDE_FOR_TESTS.with(|slot| *slot.borrow_mut() = Some(snapshot));
    let _reset = Reset;
    run()
}

/// Looks up a cached models.dev price for a provider/model pair.
pub fn lookup(provider_id: &str, model_id: &str) -> Option<DynamicModelPricing> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(found) = CATALOG_OVERRIDE_FOR_TESTS.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|snapshot| snapshot.lookup(provider_id, model_id))
    }) {
        return found;
    }
    let load = ModelsDevCache::load(SystemTime::now(), None);
    (!load.is_stale)
        .then_some(load.artifact)
        .flatten()
        .and_then(|artifact| artifact.catalog.lookup(provider_id, model_id))
}

/// Why a coordinated refresh runs. A stale-catalog refresh re-checks the
/// cache inside the coordinator, so callers that queued behind a refresh that
/// already landed do not fetch again (upstream `refreshStaleCache`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefreshReason {
    StaleCatalog,
    UnknownModels,
}

/// Refreshes the models.dev cache once when supplied models lack cached pricing.
///
/// Returns true only if at least one supplied model has pricing after the coordinated refresh.
pub async fn refresh_unknown_models_if_needed(
    provider_id: &str,
    model_ids: &HashSet<String>,
) -> bool {
    if model_ids.is_empty() {
        return false;
    }
    refresh_unknown_models_at(
        provider_id,
        model_ids,
        ModelIdMatch::Fuzzy,
        SystemTime::now(),
        None,
        fetch_catalog,
    )
    .await
}

/// Refreshes the models.dev cache for exact pricing identities (upstream
/// OpenCodex `refreshPricingIfNeeded`). A stale catalog refreshes first; then
/// each provider whose exact model ids still lack a price may trigger one
/// coordinated refresh, outside the 15-minute attempt window. Cached pricing
/// reads never start this network work; callers run it before a fresh build.
pub async fn refresh_exact_pricing_targets_if_needed(targets: &[ModelsDevPricingTarget]) {
    refresh_exact_pricing_targets_with(targets, SystemTime::now(), None, fetch_catalog).await;
}

async fn refresh_exact_pricing_targets_with<F, Fut>(
    targets: &[ModelsDevPricingTarget],
    now: SystemTime,
    cache_root: Option<&Path>,
    fetch: F,
) where
    F: FnOnce(Option<String>) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Option<CatalogFetch>> + Send + 'static,
{
    if targets.is_empty() {
        return;
    }
    if ModelsDevCache::load(now, cache_root).is_stale {
        let _refreshed =
            coordinated_refresh(now, cache_root, RefreshReason::StaleCatalog, fetch.clone()).await;
    }
    let mut grouped: BTreeMap<&str, HashSet<String>> = BTreeMap::new();
    for target in targets {
        grouped
            .entry(target.provider_id.as_str())
            .or_default()
            .insert(target.model_id.clone());
    }
    for (provider_id, model_ids) in grouped {
        let _priced = refresh_unknown_models_at(
            provider_id,
            &model_ids,
            ModelIdMatch::Exact,
            now,
            cache_root,
            fetch.clone(),
        )
        .await;
    }
}

async fn refresh_unknown_models_at<F, Fut>(
    provider_id: &str,
    model_ids: &HashSet<String>,
    matching: ModelIdMatch,
    now: SystemTime,
    cache_root: Option<&Path>,
    fetch: F,
) -> bool
where
    F: FnOnce(Option<String>) -> Fut + Send + 'static,
    Fut: Future<Output = Option<CatalogFetch>> + Send + 'static,
{
    // A stale catalog prices nothing (see `pricing_snapshot_at`).
    let is_priced = |load: &ModelsDevCacheLoad, model_id: &str| {
        !load.is_stale
            && load.artifact.as_ref().is_some_and(|artifact| {
                artifact
                    .catalog
                    .lookup_matching(provider_id, model_id, matching)
                    .is_some()
            })
    };
    let load = ModelsDevCache::load(now, cache_root);
    let unknown_models: Vec<&String> = model_ids
        .iter()
        .filter(|model_id| !is_priced(&load, model_id))
        .collect();
    if unknown_models.is_empty() {
        return true;
    }
    if load.artifact.as_ref().is_some_and(|artifact| {
        now.duration_since(artifact.fetched_at())
            .unwrap_or_default()
            < REFRESH_ATTEMPT_WINDOW
    }) {
        return false;
    }
    drop(load);

    let _refreshed =
        coordinated_refresh(now, cache_root, RefreshReason::UnknownModels, fetch).await;

    let refreshed = ModelsDevCache::load(now, cache_root);
    unknown_models
        .iter()
        .any(|model_id| is_priced(&refreshed, model_id))
}

/// Runs one fetch through the per-cache-path coordinator: concurrent callers
/// share it, and a path that attempted a refresh in the last 15 minutes waits.
async fn coordinated_refresh<F, Fut>(
    now: SystemTime,
    cache_root: Option<&Path>,
    reason: RefreshReason,
    fetch: F,
) -> bool
where
    F: FnOnce(Option<String>) -> Fut + Send + 'static,
    Fut: Future<Output = Option<CatalogFetch>> + Send + 'static,
{
    let cache_path = ModelsDevCache::cache_path(cache_root);
    if cache_path.as_os_str().is_empty() {
        return false;
    }
    let cache_root = cache_root.map(Path::to_path_buf);
    REFRESH_COORDINATOR
        .refresh(cache_path, now, async move {
            let cache_root = cache_root.as_deref();
            if reason == RefreshReason::StaleCatalog
                && !ModelsDevCache::load(now, cache_root).is_stale
            {
                return true;
            }
            let known_tag = ModelsDevCache::load(now, cache_root)
                .artifact
                .as_ref()
                .and_then(|artifact| artifact.entity_tag.clone());
            match fetch(known_tag.clone()).await {
                Some(CatalogFetch::Unchanged) => {
                    ModelsDevCache::confirm(known_tag, now, cache_root)
                }
                Some(CatalogFetch::Downloaded {
                    catalog,
                    entity_tag,
                }) => store_refreshed_catalog(catalog, entity_tag, now, cache_root),
                None => false,
            }
        })
        .await
}

/// Result of one conditional models.dev catalog fetch.
enum CatalogFetch {
    /// The server still has the catalog with the tag that was sent.
    Unchanged,
    Downloaded {
        catalog: ModelsDevCatalog,
        entity_tag: Option<String>,
    },
}

/// Saves a plausible fetched catalog, keeping priceable entries that the
/// previous catalog had and the new one dropped.
fn store_refreshed_catalog(
    mut catalog: ModelsDevCatalog,
    entity_tag: Option<String>,
    now: SystemTime,
    cache_root: Option<&Path>,
) -> bool {
    if !catalog.is_plausible_refresh() {
        return false;
    }
    if let Some(cached) = ModelsDevCache::load(now, cache_root).artifact {
        catalog.merge_priceable_entries_from(&cached.catalog);
    }
    let mut artifact = ModelsDevCacheArtifact::new(catalog, now);
    artifact.entity_tag = entity_tag;
    ModelsDevCache::save_artifact(artifact, cache_root)
}

async fn fetch_catalog(known_tag: Option<String>) -> Option<CatalogFetch> {
    fetch_catalog_from(MODELS_DEV_URL, known_tag).await
}

async fn fetch_catalog_from(url: &str, known_tag: Option<String>) -> Option<CatalogFetch> {
    let client = crate::core::apply_app_proxy(reqwest::Client::builder())
        .timeout(Duration::from_secs(20))
        .build()
        .ok()?;
    let mut request = client.get(url);
    if let Some(known_tag) = known_tag.as_deref() {
        request = request.header(reqwest::header::IF_NONE_MATCH, known_tag);
    }
    let response = request.send().await.ok()?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED && known_tag.is_some() {
        return Some(CatalogFetch::Unchanged);
    }
    if !response.status().is_success() {
        return None;
    }
    let entity_tag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned);
    let catalog = response.json::<ModelsDevCatalog>().await.ok()?;
    Some(CatalogFetch::Downloaded {
        catalog,
        entity_tag,
    })
}

/// Saves `json` as the models.dev cache under `cache_root`, as a refresh at
/// `fetched_at` would.
#[cfg(any(test, feature = "test-support"))]
pub fn save_catalog_json_for_tests(json: &str, fetched_at: SystemTime, cache_root: &Path) -> bool {
    ModelsDevCatalog::decode(json)
        .is_some_and(|catalog| ModelsDevCache::save(catalog, fetched_at, Some(cache_root)))
}

#[cfg(any(test, feature = "test-support"))]
pub fn models_dev_cache_path_for_tests(cache_root: &Path) -> PathBuf {
    ModelsDevCache::cache_path(Some(cache_root))
}

#[cfg(any(test, feature = "test-support"))]
pub fn pricing_snapshot_for_tests(now: SystemTime, cache_root: &Path) -> ModelsDevPricingSnapshot {
    pricing_snapshot_at(now, Some(cache_root))
}

/// Runs the exact-target refresh against `cache_root`; each fetch counts one
/// call and answers `response_json` (`None` is a failed download).
#[cfg(any(test, feature = "test-support"))]
pub async fn refresh_exact_pricing_targets_for_tests(
    targets: &[ModelsDevPricingTarget],
    now: SystemTime,
    cache_root: &Path,
    response_json: Option<String>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
) {
    refresh_exact_pricing_targets_with(
        targets,
        now,
        Some(cache_root),
        counting_fetch(response_json, calls),
    )
    .await;
}

#[cfg(any(test, feature = "test-support"))]
fn counting_fetch(
    response_json: Option<String>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
) -> impl FnOnce(Option<String>) -> std::future::Ready<Option<CatalogFetch>> + Clone + Send + 'static
{
    move |_known_tag| {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::future::ready(
            response_json
                .as_deref()
                .and_then(ModelsDevCatalog::decode)
                .map(|catalog| CatalogFetch::Downloaded {
                    catalog,
                    entity_tag: None,
                }),
        )
    }
}

#[cfg(test)]
mod exact_refresh_tests;
