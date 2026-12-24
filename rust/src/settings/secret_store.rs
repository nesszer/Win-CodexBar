//! Load guard for the small secret stores (`manual_cookies.json`,
//! `api_keys.json`).
//!
//! Each store is loaded, changed in memory and saved whole. A file that
//! exists but can't be decrypted or parsed must not come back as an empty
//! store, or the next save would wipe every saved entry. `settings.json`
//! has the same guard (`Settings::save_to_path`).

use std::path::Path;

use serde::de::DeserializeOwned;

/// Loads the JSON store at `path`. A missing file is an empty store. A file
/// that exists but can't be read, decrypted or parsed gives an empty store
/// and `true`, so the caller refuses to save over it.
pub(super) fn load_store<T: DeserializeOwned + Default>(path: &Path) -> (T, bool) {
    if !path.exists() {
        return (T::default(), false);
    }
    let content = match crate::secure_file::read_string(path) {
        Ok(content) => content,
        Err(error) => {
            tracing::warn!("{} exists but could not be read: {error}", file_label(path));
            return (T::default(), true);
        }
    };
    match serde_json::from_str(&content) {
        Ok(store) => (store, false),
        Err(error) => {
            // serde_json messages can quote values, so log only the position.
            tracing::warn!(
                "{} exists but is not valid JSON (line {}, column {})",
                file_label(path),
                error.line(),
                error.column()
            );
            (T::default(), true)
        }
    }
}

/// The error a save returns instead of overwriting an unreadable store.
pub(super) fn refuse_overwrite(path: &Path) -> anyhow::Error {
    let name = file_label(path);
    tracing::warn!("Not saving {name}: the file exists but could not be loaded");
    anyhow::anyhow!(
        "{name} could not be read, so CodexBar will not overwrite it. \
         Repair or move the file, then try again."
    )
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "The store file".to_string())
}

#[cfg(test)]
mod tests {
    use crate::settings::{ApiKeys, ManualCookies};

    #[test]
    fn unreadable_manual_cookies_file_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manual_cookies.json");
        std::fs::write(&path, b"{ not json").unwrap();

        let mut cookies = ManualCookies::load_from_path(&path);
        assert!(cookies.get("claude").is_none());
        cookies.set("cursor", "a=b");

        let error = cookies.save_to_path(&path).unwrap_err();
        assert!(error.to_string().contains("will not overwrite"));
        assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
    }

    #[test]
    fn unreadable_api_keys_file_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api_keys.json");
        std::fs::write(&path, b"[1, 2").unwrap();

        let mut keys = ApiKeys::load_from_path(&path);
        keys.set("openrouter", "sk-test", None);

        assert!(keys.save_to_path(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"[1, 2");
    }

    #[test]
    fn overlapping_updates_keep_every_change() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("api_keys.json");
        let cookie_path = dir.path().join("manual_cookies.json");
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for i in 0..8 {
                let (key_path, cookie_path, start) = (&key_path, &cookie_path, &start);
                scope.spawn(move || {
                    let id = format!("provider-{i}");
                    start.wait();
                    ApiKeys::update_at_path(key_path, |keys| keys.set(&id, "sk-test", None))
                        .unwrap();
                    ManualCookies::update_at_path(cookie_path, |cookies| cookies.set(&id, "a=b"))
                        .unwrap();
                });
            }
        });
        assert_eq!(ApiKeys::load_from_path(&key_path).keys.len(), 8);
        assert_eq!(ManualCookies::load_from_path(&cookie_path).cookies.len(), 8);
    }

    #[test]
    fn an_update_never_overwrites_an_unreadable_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api_keys.json");
        std::fs::write(&path, b"[1, 2").unwrap();
        let result = ApiKeys::update_at_path(&path, |keys| keys.set("openrouter", "sk", None));
        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"[1, 2");
    }

    #[test]
    fn missing_store_loads_empty_and_saves() {
        let dir = tempfile::tempdir().unwrap();
        let cookie_path = dir.path().join("manual_cookies.json");
        let key_path = dir.path().join("api_keys.json");

        let mut cookies = ManualCookies::load_from_path(&cookie_path);
        cookies.set("cursor", "a=b");
        cookies.save_to_path(&cookie_path).unwrap();
        assert_eq!(
            ManualCookies::load_from_path(&cookie_path).get("cursor"),
            Some("a=b")
        );

        let mut keys = ApiKeys::load_from_path(&key_path);
        keys.set("openrouter", "sk-test", None);
        keys.save_to_path(&key_path).unwrap();
        assert_eq!(
            ApiKeys::load_from_path(&key_path).get("openrouter"),
            Some("sk-test")
        );
    }
}
