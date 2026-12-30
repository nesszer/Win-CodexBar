use super::*;
use std::sync::{Mutex, PoisonError};

/// Serializes every load -> change -> save of the manual cookies in this process. Two that
/// overlap would both load the same file, and the later save would drop the earlier change.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Manual cookie storage
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ManualCookies {
    /// Provider ID -> cookie header mapping
    pub cookies: HashMap<String, ManualCookieEntry>,
    /// The file exists but couldn't be loaded; saving would wipe it.
    #[serde(skip)]
    unreadable: bool,
}

/// A single manual cookie entry
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualCookieEntry {
    pub cookie_header: String,
    pub saved_at: String,
}

impl ManualCookies {
    /// Get the cookies file path (beside a `CODEXBAR_CONFIG` settings file).
    pub fn cookies_path() -> Option<PathBuf> {
        config_store_dir().map(|dir| dir.join("manual_cookies.json"))
    }

    /// Load manual cookies from disk
    pub fn load() -> Self {
        Self::cookies_path()
            .map(|path| Self::load_from_path(&path))
            .unwrap_or_default()
    }

    /// Load manual cookies from `path`. An unreadable file loads empty and
    /// is never overwritten by a later save.
    pub fn load_from_path(path: &std::path::Path) -> Self {
        let (mut cookies, unreadable): (Self, bool) = super::secret_store::load_store(path);
        cookies.unreadable = unreadable;
        cookies
    }

    /// Save manual cookies to disk
    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::cookies_path()
            .ok_or_else(|| anyhow::anyhow!("Could not determine cookies path"))?;
        self.save_to_path(&path)
    }

    /// Save manual cookies to `path`, creating its folder first.
    pub fn save_to_path(&self, path: &std::path::Path) -> anyhow::Result<()> {
        if self.unreadable {
            return Err(super::secret_store::refuse_overwrite(path));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let json = serde_json::to_string_pretty(self)?;
        crate::secure_file::write_string(path, &json)?;

        Ok(())
    }

    /// Loads, changes and saves the manual cookies under one lock, so changes for two providers
    /// can't drop each other. Returns what `change` returns, once it is saved. `change` must
    /// not load or save manual cookies itself. Other processes (the CLI) don't see the lock.
    pub fn update<T>(change: impl FnOnce(&mut Self) -> T) -> anyhow::Result<T> {
        let path = Self::cookies_path()
            .ok_or_else(|| anyhow::anyhow!("Could not determine cookies path"))?;
        Self::update_at_path(&path, change)
    }

    pub(super) fn update_at_path<T>(
        path: &std::path::Path,
        change: impl FnOnce(&mut Self) -> T,
    ) -> anyhow::Result<T> {
        let _write_guard = WRITE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let mut store = Self::load_from_path(path);
        let result = change(&mut store);
        store.save_to_path(path)?;
        Ok(result)
    }

    /// Get cookie for a provider
    pub fn get(&self, provider_id: &str) -> Option<&str> {
        self.cookies
            .get(provider_id)
            .map(|e| e.cookie_header.as_str())
    }

    /// Set cookie for a provider
    pub fn set(&mut self, provider_id: &str, cookie_header: &str) {
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M").to_string();
        self.cookies.insert(
            provider_id.to_string(),
            ManualCookieEntry {
                cookie_header: cookie_header.to_string(),
                saved_at: now,
            },
        );
    }

    /// Remove cookie for a provider
    pub fn remove(&mut self, provider_id: &str) {
        self.cookies.remove(provider_id);
    }

    /// Get all saved cookies for UI display
    pub fn get_all_for_display(&self) -> Vec<SavedCookieInfo> {
        self.cookies
            .iter()
            .map(|(id, entry)| {
                let provider_name = ProviderId::from_cli_name(id)
                    .map(|p| p.display_name().to_string())
                    .unwrap_or_else(|| id.clone());

                SavedCookieInfo {
                    provider_id: id.clone(),
                    provider: provider_name,
                    saved_at: entry.saved_at.clone(),
                }
            })
            .collect()
    }
}

/// Info about a saved cookie for UI display
#[derive(Debug, Clone, Serialize)]
pub struct SavedCookieInfo {
    pub provider_id: String,
    pub provider: String,
    pub saved_at: String,
}
